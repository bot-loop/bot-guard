//! Alertmanager에 만료가 있는 음소거를 넣고 목록에서 다시 찾아 승인 내용과 비교한다.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};

use super::github::text;
use super::{ExecuteError, Handler, Observation};
use crate::approval::{Approval, ParamValue};
use crate::config::AlertmanagerConfig;
use crate::exec::Now;
use crate::exec::attachments::Attachments;
use crate::exec::http::{Api, Method};

const SILENCES: &str = "/api/v2/silences";
const CREATED_BY: &str = "bot-guard";
/// 7일. 정의의 상한이 늘어도 이보다 길게 음소거하지 않는다.
const MAX_DURATION_SECS: i64 = 604_800;
/// 남은 시간이 이보다 짧으면 넣지 않는다.
const MIN_LEFT_SECS: i64 = 60;
/// Alertmanager는 지난 `startsAt`을 자기 시각으로 바꾼다. 그 시계가 앞선 만큼은 이 값까지 받는다.
const START_SKEW_SECS: i64 = 60;

pub(super) struct MuteAlert {
    api: Api,
    now: Now,
}

/// 승인 문서만으로 정해지는 음소거. 재시작 뒤에도 같은 값이 나온다.
struct Mute<'a> {
    /// 라벨과 값. 모두 등호 매처다.
    matchers: BTreeMap<&'a str, &'a str>,
    ends_at: Timestamp,
    reason: &'a str,
    marker: String,
}

/// `<라벨>=<값>`. 값은 첫 `=` 뒤의 전부이고 따옴표를 해석하지 않는다.
fn matcher(s: &str) -> Result<(&str, &str), &'static str> {
    let end = s
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(s.len());
    let (label, rest) = s.split_at(end);
    if ["=~", "!=", "!~"].iter().any(|op| rest.starts_with(op)) {
        return Err("matcher_operator");
    }
    let label_ok =
        (1..=128).contains(&label.len()) && !label.starts_with(|c: char| c.is_ascii_digit());
    // 값이 빈 매처는 그 라벨이 없는 알림에도 맞는다
    match rest.strip_prefix('=') {
        Some(value) if label_ok && !value.is_empty() => Ok((label, value)),
        _ => Err("matcher_format"),
    }
}

impl<'a> Mute<'a> {
    fn read(approval: &'a Approval) -> Result<Mute<'a>, &'static str> {
        let id = &approval.proposal_id;
        // 표식을 줄 하나로 비교하므로 줄바꿈이 들어가면 안 된다
        if !(1..=128).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            return Err("proposal_id_unsupported");
        }
        let Some(&ParamValue::Int(duration)) = approval.params.get("duration") else {
            return Err("duration_missing");
        };
        if !(1..=MAX_DURATION_SECS).contains(&duration) {
            return Err("duration_range");
        }
        let ends_at = Timestamp::from_second(approval.approved_at.saturating_add(duration))
            .map_err(|_| "approved_at_range")?;
        let items = match approval.params.get("matchers") {
            Some(ParamValue::List(items)) => items.as_slice(),
            _ => &[],
        };
        let mut matchers = BTreeMap::new();
        for item in items {
            let (label, value) = matcher(item)?;
            if matchers.insert(label, value).is_some() {
                return Err("matcher_duplicate");
            }
        }
        if !matchers.contains_key("alertname") {
            return Err("matcher_too_wide");
        }
        Ok(Mute {
            matchers,
            ends_at,
            reason: text(approval, "reason"),
            marker: format!("bot-guard proposal_id={id}"),
        })
    }

    fn body(&self, starts_at: Timestamp) -> Value {
        let matchers: Vec<Value> = self
            .matchers
            .iter()
            .map(|(name, value)| {
                json!({ "name": name, "value": value, "isRegex": false, "isEqual": true })
            })
            .collect();
        json!({
            "matchers": matchers,
            "startsAt": starts_at.to_string(),
            "endsAt": self.ends_at.to_string(),
            "createdBy": CREATED_BY,
            "comment": format!("{}\n\n{}", self.reason, self.marker),
        })
    }

    fn matchers_match(&self, actual: &[Matcher]) -> bool {
        let mut actual: Vec<_> = actual
            .iter()
            .map(|m| (m.name.as_str(), m.value.as_str(), m.is_regex, m.is_equal))
            .collect();
        actual.sort_unstable();
        let wanted = self.matchers.iter().map(|(&n, &v)| (n, v, false, true));
        wanted.eq(actual)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Silence {
    id: String,
    status: Status,
    matchers: Vec<Matcher>,
    starts_at: String,
    ends_at: String,
    created_by: String,
    comment: String,
}

#[derive(Deserialize)]
struct Status {
    state: State,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Pending,
    Active,
    Expired,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Matcher {
    name: String,
    value: String,
    is_regex: bool,
    /// 규격의 기본값이 true다.
    #[serde(default = "equal")]
    is_equal: bool,
}

fn equal() -> bool {
    true
}

/// `8-4-4-4-12` 자리의 16진.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

impl MuteAlert {
    pub(super) fn new(cfg: &AlertmanagerConfig, now: &Now) -> MuteAlert {
        MuteAlert {
            api: Api::new(&cfg.base_url, cfg.token_file.clone(), "application/json"),
            now: now.clone(),
        }
    }

    /// 지금 넣어도 되는 음소거.
    fn ready<'a>(&self, approval: &'a Approval) -> Result<Mute<'a>, &'static str> {
        let mute = Mute::read(approval)?;
        if mute.ends_at.as_second() < (self.now)().saturating_add(MIN_LEFT_SECS) {
            return Err("duration_elapsed");
        }
        Ok(mute)
    }

    fn observe(&self, approval: &Approval) -> Result<Observation, String> {
        let mute = Mute::read(approval)?;
        let silences: Vec<Silence> = self.api.get(SILENCES)?;
        let now = (self.now)();
        let ended = now >= mute.ends_at.as_second();
        let found: Vec<&Silence> = silences
            .iter()
            .filter(|s| s.created_by == CREATED_BY)
            .filter(|s| s.comment.rsplit('\n').next() == Some(&mute.marker))
            .collect();
        let Some(silence) = found.iter().min_by_key(|s| &s.id) else {
            // 만료된 음소거는 보관 기간이 지나면 지워진다
            return if ended {
                Err("ended_before_readback".into())
            } else {
                Ok(Observation::Absent)
            };
        };
        let starts_at = silence.starts_at.parse::<Timestamp>();
        let ends_at = silence.ends_at.parse::<Timestamp>();
        let (true, Ok(starts_at), Ok(ends_at)) = (is_uuid(&silence.id), starts_at, ends_at) else {
            return Err("response_malformed".into());
        };
        let external_ref = format!("silence:{}", silence.id);
        let detail = if found.len() > 1 {
            "duplicate"
        } else if !mute.matchers_match(&silence.matchers) {
            "matchers"
        } else if ends_at != mute.ends_at {
            "ends_at"
        } else if silence.status.state == State::Expired && !ended {
            "expired_early"
        } else if silence.status.state == State::Pending
            || starts_at.as_second() > now.saturating_add(START_SKEW_SECS)
        {
            // 시작하면 걸릴 음소거라 실패로도 정하지 않는다. 다음 되읽기가 확정한다
            return Err("not_started".into());
        } else {
            return Ok(Observation::Applied { external_ref });
        };
        Ok(Observation::Mismatch {
            external_ref,
            detail: detail.into(),
        })
    }
}

impl Handler for MuteAlert {
    fn check(&self, approval: &Approval, _: &Attachments) -> Result<(), String> {
        self.ready(approval)?;
        Ok(())
    }

    fn execute(&self, approval: &Approval, _: &Attachments) -> Result<(), ExecuteError> {
        let refuse = |code: &str| ExecuteError::NotApplied(code.into());
        let mute = self.ready(approval).map_err(refuse)?;
        let starts_at = Timestamp::from_second((self.now)()).map_err(|_| refuse("clock_range"))?;
        let IgnoredAny = self
            .api
            .send(Method::POST, SILENCES, &mute.body(starts_at), 200)?;
        Ok(())
    }

    fn readback(&self, approval: &Approval) -> Observation {
        self.observe(approval)
            .unwrap_or_else(Observation::Undetermined)
    }

    fn settle_secs(&self) -> i64 {
        60
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::testing::{APPROVED_AT, Mock, TOKEN, approval};
    use super::*;
    use crate::config::AlertmanagerAuth;

    const POST: &str = "POST /api/v2/silences";
    const GET: &str = "GET /api/v2/silences";
    const ID: &str = "0f5e8a1c-1b2d-4c3e-9f40-a1b2c3d4e5f6";
    const DURATION: i64 = 7200;
    const END: i64 = APPROVED_AT + DURATION;

    fn handler(mock: &Mock, now: i64) -> MuteAlert {
        let cfg = AlertmanagerConfig {
            base_url: mock.base_url(),
            auth: AlertmanagerAuth::TokenFile,
            token_file: Some(mock.token_file()),
        };
        let now: Now = Arc::new(move || now);
        MuteAlert::new(&cfg, &now)
    }

    fn mute() -> Approval {
        let params = json!({
            "alert": "alert:1", "matchers": ["service=api=v2", "alertname=HighLatency"],
            "duration": DURATION, "reason": "배포 중 지연 알림",
        });
        approval("mute_alert", params, &[])
    }

    fn with(param: &str, value: ParamValue) -> Approval {
        let mut approval = mute();
        approval.params.insert(param.into(), value);
        approval
    }

    fn with_matchers(items: &[&str]) -> Approval {
        let items = items.iter().map(|s| (*s).to_owned()).collect();
        with("matchers", ParamValue::List(items))
    }

    /// 1800000000은 2027-01-15T08:00:00Z.
    fn silence() -> Value {
        json!({
            "id": ID, "status": { "state": "active" }, "updatedAt": "2027-01-15T08:00:10.123Z",
            "matchers": [
                { "name": "alertname", "value": "HighLatency", "isRegex": false, "isEqual": true },
                { "name": "service", "value": "api=v2", "isRegex": false, "isEqual": true },
            ],
            "startsAt": "2027-01-15T08:00:10.123Z", "endsAt": "2027-01-15T10:00:00.000Z",
            "createdBy": "bot-guard",
            "comment": "배포 중 지연 알림\n\nbot-guard proposal_id=prop-0001",
        })
    }

    fn applied() -> Observation {
        Observation::Applied {
            external_ref: format!("silence:{ID}"),
        }
    }

    fn mismatch(detail: &str) -> Observation {
        Observation::Mismatch {
            external_ref: format!("silence:{ID}"),
            detail: detail.into(),
        }
    }

    fn undetermined(code: &str) -> Observation {
        Observation::Undetermined(code.into())
    }

    /// `check`와 `execute`가 같은 코드로 거부하고 요청을 보내지 않는다.
    fn assert_refused(mock: &Mock, now: i64, approval: &Approval, want: &str) {
        let handler = handler(mock, now);
        let files = Attachments::none();
        assert_eq!(handler.check(approval, &files), Err(want.into()));
        let refused = ExecuteError::NotApplied(want.into());
        assert_eq!(handler.execute(approval, &files), Err(refused), "{want}");
        assert!(mock.log().is_empty(), "{want}");
    }

    #[test]
    fn mutes_and_reads_back() {
        let mock = Mock::new("mute-ok");
        mock.on(POST, 200, &json!({ "silenceID": ID }));
        // 다른 제안, 사람이 만든 음소거, 표식이 마지막 줄이 아닌 음소거는 건너뛴다
        let mut other = silence();
        other["comment"] = json!("x\n\nbot-guard proposal_id=prop-00011");
        let mut human = silence();
        human["createdBy"] = json!("alice");
        let mut quoted = silence();
        quoted["comment"] = json!("bot-guard proposal_id=prop-0001\n인용");
        let mut listed = silence();
        // 매처 순서는 뜻이 없고 isEqual은 빠질 수 있다
        listed["matchers"].as_array_mut().unwrap().reverse();
        listed["matchers"][0]
            .as_object_mut()
            .unwrap()
            .remove("isEqual");
        mock.on(GET, 200, &json!([other, human, quoted, listed]));

        let handler = handler(&mock, APPROVED_AT + 10);
        let (approval, files) = (mute(), Attachments::none());
        handler.check(&approval, &files).unwrap();
        assert!(mock.log().is_empty());
        handler.execute(&approval, &files).unwrap();
        assert_eq!(handler.readback(&approval), applied());

        assert_eq!(mock.log(), [POST, GET]);
        let want = json!({
            "matchers": [
                { "name": "alertname", "value": "HighLatency", "isRegex": false, "isEqual": true },
                { "name": "service", "value": "api=v2", "isRegex": false, "isEqual": true },
            ],
            "startsAt": "2027-01-15T08:00:10Z", "endsAt": "2027-01-15T10:00:00Z",
            "createdBy": "bot-guard",
            "comment": "배포 중 지연 알림\n\nbot-guard proposal_id=prop-0001",
        });
        assert_eq!(mock.sent(POST), want);
        let bearer = format!("Bearer {TOKEN}");
        for request in mock.raw_requests() {
            assert_eq!(request.headers["authorization"], bearer.as_str());
        }
    }

    #[test]
    fn missing_duration_is_refused() {
        let mock = Mock::new("mute-no-duration");
        let mut missing = mute();
        missing.params.remove("duration");
        for approval in [missing, with("duration", ParamValue::Text("7200".into()))] {
            assert_refused(&mock, APPROVED_AT, &approval, "duration_missing");
            let want = undetermined("duration_missing");
            assert_eq!(handler(&mock, APPROVED_AT).readback(&approval), want);
        }
        assert!(mock.log().is_empty());
    }

    #[test]
    fn duration_over_seven_days_is_refused() {
        let mock = Mock::new("mute-duration");
        let week = with("duration", ParamValue::Int(604_800));
        let handler = handler(&mock, APPROVED_AT);
        assert_eq!(handler.check(&week, &Attachments::none()), Ok(()));
        for bad in [604_801, i64::MAX, 0, -1] {
            let approval = with("duration", ParamValue::Int(bad));
            assert_refused(&mock, APPROVED_AT, &approval, "duration_range");
        }
    }

    #[test]
    fn elapsed_duration_is_refused() {
        let mock = Mock::new("mute-elapsed");
        let last = handler(&mock, END - 60);
        assert_eq!(last.check(&mute(), &Attachments::none()), Ok(()));
        for now in [END - 59, END, END + 1] {
            assert_refused(&mock, now, &mute(), "duration_elapsed");
        }
    }

    #[test]
    fn approved_at_out_of_range_is_refused() {
        let mock = Mock::new("mute-approved-at");
        let last = Timestamp::MAX.as_second() - DURATION;
        let mut approval = mute();
        for approved_at in [last + 1, i64::MAX, i64::MIN] {
            approval.approved_at = approved_at;
            assert_refused(&mock, APPROVED_AT, &approval, "approved_at_range");
            let got = handler(&mock, APPROVED_AT).readback(&approval);
            assert_eq!(got, undetermined("approved_at_range"), "{approved_at}");
        }
        assert!(mock.log().is_empty());
        // 끝 시각이 표현할 수 있는 마지막 시각이면 요청까지 간다
        approval.approved_at = last;
        let handler = handler(&mock, APPROVED_AT);
        assert_eq!(handler.check(&approval, &Attachments::none()), Ok(()));
        assert_eq!(handler.readback(&approval), undetermined("http_404"));
        assert_eq!(mock.log(), [GET]);
    }

    /// 시계가 `Timestamp`의 하한 아래면 만료 검사는 통과하므로 `startsAt`을 만들 때 거부한다.
    #[test]
    fn clock_below_timestamp_range_is_refused() {
        let mock = Mock::new("mute-clock");
        mock.on(POST, 200, &json!({ "silenceID": ID }));
        let min = Timestamp::MIN.as_second();
        for now in [min - 1, i64::MIN] {
            let got = handler(&mock, now).execute(&mute(), &Attachments::none());
            let refused = ExecuteError::NotApplied("clock_range".into());
            assert_eq!(got, Err(refused), "{now}");
        }
        assert!(mock.log().is_empty());
        let got = handler(&mock, min).execute(&mute(), &Attachments::none());
        assert_eq!(got, Ok(()));
        assert_eq!(mock.log(), [POST]);
    }

    #[test]
    fn matcher_table() {
        let mock = Mock::new("mute-matchers");
        let handler = handler(&mock, APPROVED_AT);
        let long = "a".repeat(128);
        for good in [
            &["alertname=A"][..],
            &["alertname=A", "_a1=b"],
            &["alertname=\"A\""],
            &["alertname=A", "path=/x?a=b&c!=d"],
            &["alertname=A", &format!("{long}=x")],
        ] {
            let approval = with_matchers(good);
            let got = handler.check(&approval, &Attachments::none());
            assert_eq!(got, Ok(()), "{good:?}");
        }
        for (bad, want) in [
            (&["alertname=~.*"][..], "matcher_operator"),
            (&["alertname!=A"], "matcher_operator"),
            (&["alertname!~A"], "matcher_operator"),
            (&["alertname=A", "a!~b=c"], "matcher_operator"),
            (&["alertname="], "matcher_format"),
            (&["alertname=A", "service="], "matcher_format"),
            (&["alertname"], "matcher_format"),
            (&["alertname=A", ""], "matcher_format"),
            (&["alertname=A", "=x"], "matcher_format"),
            (&["alertname=A", "1a=x"], "matcher_format"),
            (&["alertname=A", "a b=x"], "matcher_format"),
            (&["alertname =A"], "matcher_format"),
            (&["alertname=A", "라벨=x"], "matcher_format"),
            (&["alertname=A", &format!("{long}a=x")], "matcher_format"),
            (&["alertname=A", "alertname=B"], "matcher_duplicate"),
            (&["alertname=A", "alertname=A"], "matcher_duplicate"),
            (&[], "matcher_too_wide"),
            (&["service=api"], "matcher_too_wide"),
            (&["Alertname=A"], "matcher_too_wide"),
        ] {
            assert_refused(&mock, APPROVED_AT, &with_matchers(bad), want);
        }
    }

    #[test]
    fn proposal_id_table() {
        let mock = Mock::new("mute-proposal");
        let mut approval = mute();
        let long = "a".repeat(128);
        for good in ["prop-0001", "a.b_c:d", &long] {
            approval.proposal_id = good.into();
            let got = handler(&mock, APPROVED_AT).check(&approval, &Attachments::none());
            assert_eq!(got, Ok(()), "{good}");
        }
        for bad in ["", "a b", "a\nb", "한글", &format!("{long}a")] {
            approval.proposal_id = bad.into();
            assert_refused(&mock, APPROVED_AT, &approval, "proposal_id_unsupported");
        }
    }

    #[test]
    fn bad_request_is_not_applied() {
        let mock = Mock::new("mute-400");
        mock.on(POST, 400, &json!("end time must not be in the past"));
        assert_eq!(
            handler(&mock, APPROVED_AT).execute(&mute(), &Attachments::none()),
            Err(ExecuteError::NotApplied("http_400".into()))
        );
        assert_eq!(mock.log(), [POST]);
    }

    #[test]
    fn readback_mismatch_table() {
        let mock = Mock::new("mute-mismatch");
        let handler = handler(&mock, APPROVED_AT + 10);
        let name = json!({
            "name": "alertname", "value": "HighLatency", "isRegex": false, "isEqual": true,
        });
        let service = |key: &str, value: Value| {
            let mut matcher =
                json!({ "name": "service", "value": "api=v2", "isRegex": false, "isEqual": true });
            matcher[key] = value;
            matcher
        };
        for (field, value, want) in [
            ("matchers", json!([name]), "matchers"),
            (
                "matchers",
                json!([name, service("name", json!("job"))]),
                "matchers",
            ),
            (
                "matchers",
                json!([name, service("value", json!("api"))]),
                "matchers",
            ),
            (
                "matchers",
                json!([name, service("isRegex", json!(true))]),
                "matchers",
            ),
            (
                "matchers",
                json!([name, service("isEqual", json!(false))]),
                "matchers",
            ),
            (
                "matchers",
                json!([name, service("name", json!("service")), { "name": "x", "value": "y", "isRegex": false, "isEqual": true }]),
                "matchers",
            ),
            ("endsAt", json!("2027-01-15T10:00:01Z"), "ends_at"),
            ("endsAt", json!("2027-01-15T10:00:00.001Z"), "ends_at"),
            ("endsAt", json!("2027-01-15T09:00:00Z"), "ends_at"),
            ("status", json!({ "state": "expired" }), "expired_early"),
        ] {
            let mut wrong = silence();
            wrong[field] = value.clone();
            mock.on(GET, 200, &json!([wrong]));
            assert_eq!(handler.readback(&mute()), mismatch(want), "{value}");
        }
        let mut twin = silence();
        twin["id"] = json!(ID.replace("0f5e", "ffff"));
        mock.on(GET, 200, &json!([twin, silence()]));
        assert_eq!(handler.readback(&mute()), mismatch("duplicate"));
    }

    #[test]
    fn expired_after_end_is_applied() {
        let mock = Mock::new("mute-expired");
        let mut expired = silence();
        expired["status"]["state"] = json!("expired");
        mock.on(GET, 200, &json!([expired]));
        let early = handler(&mock, END - 1).readback(&mute());
        assert_eq!(early, mismatch("expired_early"));
        assert_eq!(handler(&mock, END).readback(&mute()), applied());
    }

    #[test]
    fn pending_is_undetermined_until_active() {
        let mock = Mock::new("mute-pending");
        let mut pending = silence();
        pending["status"]["state"] = json!("pending");
        mock.on(GET, 200, &json!([pending]));
        // startsAt이 지났거나 끝 시각이 지나도 Alertmanager가 시작했다고 답할 때까지 기다린다
        for now in [APPROVED_AT + 10, APPROVED_AT + 3600, END] {
            let got = handler(&mock, now).readback(&mute());
            assert_eq!(got, undetermined("not_started"), "{now}");
        }
        // 내용이 다르면 시작 전이라도 실패다
        let mut wrong = pending;
        wrong["endsAt"] = json!("2027-01-15T10:00:01Z");
        mock.on(GET, 200, &json!([wrong]));
        let handler = handler(&mock, APPROVED_AT + 10);
        assert_eq!(handler.readback(&mute()), mismatch("ends_at"));
        mock.on(GET, 200, &json!([silence()]));
        assert_eq!(handler.readback(&mute()), applied());
    }

    #[test]
    fn future_start_is_undetermined() {
        let mock = Mock::new("mute-future");
        // Alertmanager 시계가 60초까지 앞선 것은 받는다
        let handler = handler(&mock, APPROVED_AT + 10);
        for (starts_at, want) in [
            ("2027-01-15T08:01:10.999Z", applied()),
            ("2027-01-15T08:01:11Z", undetermined("not_started")),
            ("2027-01-15T09:00:00Z", undetermined("not_started")),
        ] {
            let mut listed = silence();
            listed["startsAt"] = json!(starts_at);
            mock.on(GET, 200, &json!([listed]));
            assert_eq!(handler.readback(&mute()), want, "{starts_at}");
        }
    }

    #[test]
    fn missing_after_end_is_undetermined() {
        let mock = Mock::new("mute-missing");
        mock.on(GET, 200, &json!([]));
        let read = |now| handler(&mock, now).readback(&mute());
        assert_eq!(read(END - 1), Observation::Absent);
        for now in [END, END + 432_000] {
            assert_eq!(read(now), undetermined("ended_before_readback"));
        }
    }

    #[test]
    fn unreadable_response_is_undetermined() {
        let mock = Mock::new("mute-unread");
        let handler = handler(&mock, APPROVED_AT + 10);
        for status in [401, 403, 404, 500, 503] {
            mock.on(GET, status, &json!([]));
            let want = undetermined(&format!("http_{status}"));
            assert_eq!(handler.readback(&mute()), want);
        }
        let malformed = undetermined("response_malformed");
        mock.on(GET, 200, &json!({ "message": "x" }));
        assert_eq!(handler.readback(&mute()), malformed);
        for (field, value) in [
            ("id", json!("")),
            ("id", json!(TOKEN)),
            ("id", json!(ID.replace('-', "0"))),
            ("id", json!(ID.replace('f', "g"))),
            ("id", json!(format!("{ID}0"))),
            ("endsAt", json!("내일")),
            ("startsAt", json!("내일")),
            ("startsAt", json!(null)),
            ("status", json!({ "state": "unknown" })),
        ] {
            let mut wrong = silence();
            wrong[field] = value.clone();
            mock.on(GET, 200, &json!([wrong]));
            assert_eq!(handler.readback(&mute()), malformed, "{value}");
        }
    }
}
