//! 실행과 거부를 `bot-record`의 `record.Run` JSON 한 줄로 만든다.
//! 형식은 `docs/design/v0.1-executor.md`의 #6 절.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde_json::{Value, json};

use super::Refusal;
use super::store::Row;
use crate::approval::{Approval, ApprovalError};

type Attrs = BTreeMap<&'static str, String>;

/// 내용은 유출 검사를 거치는 `line`으로만 꺼낸다. 그래서 `Debug`와 `Serialize`를 두지 않는다.
pub struct Record(Value);

#[derive(Debug, PartialEq, Eq)]
pub enum RecordError {
    /// 기록에 비밀값이 있어 내보내지 않음.
    Secret,
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret => write!(f, "기록에 비밀값이 있어 내보내지 않았습니다"),
        }
    }
}

impl std::error::Error for RecordError {}

impl Record {
    /// 줄바꿈 없는 JSON. `leaked`가 줄이나 이스케이프하기 전 값에서 참이면 내용 대신 오류를 돌려준다.
    pub fn line(&self, leaked: &dyn Fn(&[u8]) -> bool) -> Result<String, RecordError> {
        let line = self.0.to_string();
        if leaked(line.as_bytes()) || any_text(&self.0, leaked) {
            return Err(RecordError::Secret);
        }
        Ok(line)
    }

    /// `approval`은 저장한 봉투를 검증하지 못하면 None. `started` 행은 기록이 없다.
    /// `detail`은 핸들러와 사람이 적은 글이라 넣지 않는다.
    pub(super) fn executed(row: &Row, approval: Option<&Approval>, now: i64) -> Option<Record> {
        let mut attrs = common(row.state.record_status()?, &row.proposal_id, "approved");
        attrs.insert("bot.category", row.reason.clone());
        attrs.insert("bot.proposal_id", row.proposal_id.clone());
        let reason = approval.map_or("", |a| a.reason.as_str());
        attrs.insert(
            "bot.proposed_action",
            proposed_action(&row.action, &row.target, reason),
        );
        if let Some(approval) = approval {
            add_approval(&mut attrs, approval);
        }
        if !row.external_ref.is_empty() {
            attrs.insert("bot.external_ref", row.external_ref.clone());
        }

        // bot-record는 끝이 시작보다 이르거나 단계가 실행 밖에 있는 기록을 거부한다. 시계가 뒤로 가도 순서를 맞춘다.
        let start = row.claimed_at;
        let called = row.calling_at.map(|at| at.max(start));
        let end = row.finished_at.unwrap_or(now).max(called.unwrap_or(start));
        let mut run = run(&attrs, start, end);
        if let (Some(called), Some(status)) = (called, readback_status(&row.reason)) {
            run["steps"] = json!([{
                "name": "readback",
                "start": rfc3339(called),
                "end": rfc3339(end),
                "attrs": {
                    "bot.tool.name": "readback",
                    "bot.tool.readonly": true,
                    "bot.tool.result_status": status,
                },
            }]);
        }
        Some(Record(run))
    }

    /// 승인을 검증하지 못했으면 승인 문서의 값을 하나도 넣지 않는다.
    pub(super) fn refused(
        why: &Refusal,
        approval: Result<&Approval, &ApprovalError>,
        at: i64,
    ) -> Record {
        let (task_key, status) = match approval {
            Ok(approval) => (approval.proposal_id.as_str(), "approved"),
            Err(ApprovalError::Expired { .. }) => ("unverified", "expired"),
            Err(_) => ("unverified", "none"),
        };
        let mut attrs = common("failure", task_key, status);
        let code = match why {
            Refusal::NotAllowed(code) => code,
            _ => why.code(),
        };
        attrs.insert("bot.refusal", code.to_owned());
        if let Ok(approval) = approval {
            attrs.insert("bot.proposal_id", approval.proposal_id.clone());
            attrs.insert(
                "bot.proposed_action",
                proposed_action(&approval.action, &approval.target, &approval.reason),
            );
            add_approval(&mut attrs, approval);
        }
        Record(run(&attrs, at, at))
    }

    /// 만료된 차단을 정리한 결과. 승인을 거친 액션이 아니라 `bot.proposed_action`이 없다.
    pub fn cleanup(gateway: &str, ok: bool, start: i64, end: i64) -> Record {
        let status = if ok { "success" } else { "failure" };
        let mut attrs = common(status, &format!("cleanup:{gateway}"), "none");
        attrs.insert("bot.trigger", "schedule".to_owned());
        attrs.insert("bot.category", "cleanup".to_owned());
        Record(run(&attrs, start, end.max(start)))
    }
}

/// 따옴표, 역슬래시, 제어 문자는 직렬화하면 모양이 바뀌므로 원래 글자로 검사한다.
/// `bot.proposed_action`처럼 글자가 다시 JSON이면 그 안의 값도 푼다.
fn any_text(value: &Value, leaked: &dyn Fn(&[u8]) -> bool) -> bool {
    match value {
        Value::String(text) => {
            leaked(text.as_bytes())
                || serde_json::from_str(text).is_ok_and(|inner| any_text(&inner, leaked))
        }
        Value::Array(items) => items.iter().any(|item| any_text(item, leaked)),
        Value::Object(fields) => fields.values().any(|field| any_text(field, leaked)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

fn common(execution_status: &str, task_key: &str, approval_status: &str) -> Attrs {
    BTreeMap::from([
        ("bot.id", "bot-guard".to_owned()),
        ("bot.version", env!("CARGO_PKG_VERSION").to_owned()),
        ("bot.trigger", "human".to_owned()),
        ("bot.task_key", task_key.to_owned()),
        ("bot.execution_status", execution_status.to_owned()),
        ("bot.data_scope", "internal".to_owned()),
        ("bot.approval_status", approval_status.to_owned()),
    ])
}

fn add_approval(attrs: &mut Attrs, approval: &Approval) {
    attrs.insert("bot.approved_by", approval.approvers.join(","));
    attrs.insert("bot.approval_expires_at", rfc3339(approval.expires_at));
    attrs.insert(
        "bot.action_type_version",
        approval.action_type_version.clone(),
    );
    if !approval.bound_sha.is_empty() {
        attrs.insert("bot.approval_bound_sha", approval.bound_sha.clone());
    }
}

/// bot-record는 `reason`이 빈 값을 거부하고, 승인 문서는 빈 `reason`을 받는다.
fn proposed_action(action: &str, target: &str, reason: &str) -> String {
    let reason = if reason.is_empty() {
        "(이유 없음)"
    } else {
        reason
    };
    json!({"action": action, "target": target, "reason": reason}).to_string()
}

fn run(attrs: &Attrs, start: i64, end: i64) -> Value {
    json!({"attrs": attrs, "start": rfc3339(start), "end": rfc3339(end)})
}

/// 되읽기를 거친 결과가 아니면 None.
fn readback_status(reason: &str) -> Option<&'static str> {
    match reason {
        "readback_ok" => Some("ok"),
        "readback_absent" | "settling" => Some("empty"),
        "readback_mismatch"
        | "readback_undetermined"
        | "no_reader"
        | "no_handler"
        | "envelope_unverifiable" => Some("error"),
        _ => None,
    }
}

/// 네 자리 연도로 적을 수 있는 범위로 맞춘다. `max_ttl_secs`에 상한이 없어 만료가 이 범위를 넘을 수 있다.
fn rfc3339(unix: i64) -> String {
    Timestamp::from_second(unix.clamp(0, Timestamp::MAX.as_second()))
        .expect("범위 안의 초")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::super::verdict::State;
    use super::*;

    const SECRET: &str = "ghs_FAKETOKENFAKETOKEN123";

    fn leaked(bytes: &[u8]) -> bool {
        bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes())
    }

    fn row(state: State, reason: &str) -> Row {
        Row {
            nonce: "a".repeat(32),
            proposal_id: "p-1".into(),
            action: "create_issue".into(),
            target: "example-org/example-repo".into(),
            state,
            reason: reason.into(),
            detail: String::new(),
            external_ref: String::new(),
            claimed_at: 1_800_000_000,
            calling_at: Some(1_800_000_001),
            finished_at: Some(1_800_000_005),
            notified_at: None,
            resolved_by: "executor".into(),
        }
    }

    fn approval() -> Approval {
        Approval {
            proposal_id: "p-1".into(),
            action: "create_issue".into(),
            target: "example-org/example-repo".into(),
            reason: "p95 증가".into(),
            bound_sha: String::new(),
            approvers: vec!["alice".into(), "bob".into()],
            approved_at: 1_799_999_000,
            expires_at: 1_800_003_600,
            nonce: "a".repeat(32),
            traceparent: String::new(),
            action_type_version: "0123456789abcdef".into(),
            params: BTreeMap::new(),
            attachments: Vec::new(),
            card_template: 1,
            card_sha256: "0".repeat(64),
        }
    }

    #[test]
    fn started_row_has_no_record() {
        let started = row(State::Started, "");
        assert!(Record::executed(&started, Some(&approval()), 0).is_none());
        let done = row(State::Succeeded, "readback_ok");
        assert!(Record::executed(&done, Some(&approval()), 0).is_some());
    }

    #[test]
    fn secret_in_any_field_is_withheld() {
        let done = || row(State::Succeeded, "readback_ok");
        let executed = |row: Row, approval: Approval| {
            Record::executed(&row, Some(&approval), 1_800_000_005).unwrap()
        };
        let allowed = Refusal::NotAllowed("action_not_listed".into());
        let secret = || SECRET.to_owned();
        let edited_row = |edit: fn(&mut Row, String)| {
            let mut row = done();
            edit(&mut row, secret());
            executed(row, approval())
        };
        let edited = |edit: fn(&mut Approval, String)| {
            let mut approval = approval();
            edit(&mut approval, secret());
            approval
        };
        let cases = [
            ("row.proposal_id", edited_row(|r, s| r.proposal_id = s)),
            ("row.action", edited_row(|r, s| r.action = s)),
            ("row.target", edited_row(|r, s| r.target = s)),
            ("row.reason", edited_row(|r, s| r.reason = s)),
            ("row.external_ref", edited_row(|r, s| r.external_ref = s)),
            ("reason", executed(done(), edited(|a, s| a.reason = s))),
            (
                "approvers",
                executed(done(), edited(|a, s| a.approvers.push(s))),
            ),
            (
                "bound_sha",
                executed(done(), edited(|a, s| a.bound_sha = s)),
            ),
            (
                "action_type_version",
                executed(done(), edited(|a, s| a.action_type_version = s)),
            ),
            (
                "refusal",
                Record::refused(&Refusal::NotAllowed(secret()), Ok(&approval()), 1),
            ),
            (
                "refused target",
                Record::refused(&allowed, Ok(&edited(|a, s| a.target = s)), 1),
            ),
        ];
        for (field, record) in cases {
            // 값이 기록에 실려야 아래 거부가 유출 검사의 증거가 된다
            assert!(record.line(&|_| false).unwrap().contains(SECRET), "{field}");
            assert_eq!(record.line(&leaked), Err(RecordError::Secret), "{field}");
        }
        assert!(executed(done(), approval()).line(&leaked).is_ok());
    }

    fn finds(secret: &str) -> impl Fn(&[u8]) -> bool {
        move |bytes| bytes.windows(secret.len()).any(|w| w == secret.as_bytes())
    }

    /// 이스케이프하면 모양이 바뀌는 비밀값. `reason`과 `target`은 `bot.proposed_action` 안에서 두 번 이스케이프된다.
    #[test]
    fn secret_changed_by_escaping_is_withheld() {
        let done = || row(State::Succeeded, "readback_ok");
        for secret in [
            r#"FAKE"SECRET"#,
            r"FAKE\SECRET",
            "FAKE\nSECRET",
            "\"\\\u{1}",
        ] {
            let mut in_attr = done();
            in_attr.external_ref = format!("ref {secret}");
            let mut in_reason = approval();
            in_reason.reason = format!("값은 {secret} 이다");
            let mut in_target = approval();
            in_target.target = secret.to_owned();
            let refusal = Refusal::NotAllowed("action_not_listed".into());
            let cases = [
                (
                    "external_ref",
                    Record::executed(&in_attr, Some(&approval()), 0).unwrap(),
                ),
                (
                    "reason",
                    Record::executed(&done(), Some(&in_reason), 0).unwrap(),
                ),
                (
                    "refused target",
                    Record::refused(&refusal, Ok(&in_target), 1),
                ),
                // 지금 단계의 값은 모두 고정이라 생성자로는 비밀값을 넣을 수 없다
                (
                    "steps",
                    Record(json!({"steps": [{"attrs": {"bot.tool.name": secret}}]})),
                ),
            ];
            for (field, record) in cases {
                let line = record.line(&|_| false).unwrap();
                // 줄의 바이트만 보면 놓치는 비밀값이어야 아래 거부가 값을 검사한 증거가 된다
                assert!(!finds(secret)(line.as_bytes()), "{field}: {secret:?}");
                assert_eq!(
                    record.line(&finds(secret)),
                    Err(RecordError::Secret),
                    "{field}: {secret:?}"
                );
            }
            let clean = Record::executed(&done(), Some(&approval()), 0).unwrap();
            assert!(clean.line(&finds(secret)).is_ok(), "{secret:?}");
        }
    }

    /// 값 하나에 들지 않고 줄의 구조에 걸친 바이트도 찾는다.
    #[test]
    fn whole_line_is_checked() {
        let record = Record::cleanup("edge-1", true, 0, 1);
        let across = r#""bot.trigger":"schedule""#;
        assert_eq!(record.line(&finds(across)), Err(RecordError::Secret));
    }

    #[test]
    fn readback_step_follows_reason() {
        let cases = [
            ("readback_ok", Some("ok")),
            ("readback_absent", Some("empty")),
            ("settling", Some("empty")),
            ("readback_mismatch", Some("error")),
            ("readback_undetermined", Some("error")),
            ("no_reader", Some("error")),
            ("no_handler", Some("error")),
            ("envelope_unverifiable", Some("error")),
            ("not_applied", None),
            ("check_failed", None),
            ("expired_before_call", None),
            ("interrupted", None),
            ("interrupted_before_call", None),
            ("human", None),
        ];
        for (reason, want) in cases {
            let Record(run) = Record::executed(&row(State::Failed, reason), None, 0).unwrap();
            let got = run["steps"][0]["attrs"]["bot.tool.result_status"].as_str();
            assert_eq!(got, want, "{reason}");
            assert_eq!(run.get("steps").is_some(), want.is_some(), "{reason}");
        }
        let mut not_called = row(State::Failed, "readback_ok");
        not_called.calling_at = None;
        let Record(run) = Record::executed(&not_called, None, 0).unwrap();
        assert_eq!(run.get("steps"), None);
    }

    #[test]
    fn times_stay_ordered_when_clock_goes_back() {
        // (calling_at, finished_at, now) -> (단계 시작, 끝). claimed_at은 1_800_000_000
        let t = 1_800_000_000;
        let cases = [
            ((t + 1, Some(t + 5), 0), (t + 1, t + 5)),
            ((t + 1, None, t + 9), (t + 1, t + 9)),
            ((t + 7, Some(t + 5), 0), (t + 7, t + 7)),
            ((t - 7, Some(t - 5), 0), (t, t)),
            ((t + 1, None, t - 9), (t + 1, t + 1)),
        ];
        for (input, (step_start, end)) in cases {
            let mut row = row(State::Unknown, "settling");
            (row.calling_at, row.finished_at) = (Some(input.0), input.1);
            let Record(run) = Record::executed(&row, None, input.2).unwrap();
            assert_eq!(run["start"], rfc3339(t), "{input:?}");
            assert_eq!(run["end"], rfc3339(end), "{input:?}");
            assert_eq!(run["steps"][0]["start"], rfc3339(step_start), "{input:?}");
            assert_eq!(run["steps"][0]["end"], rfc3339(end), "{input:?}");
        }
    }

    #[test]
    fn time_is_rfc3339_with_four_digit_year() {
        let cases = [
            (1_800_000_000, "2027-01-15T08:00:00Z"),
            (-1, "1970-01-01T00:00:00Z"),
            (i64::MAX, "9999-12-30T22:00:00Z"),
        ];
        for (unix, want) in cases {
            assert_eq!(rfc3339(unix), want);
        }
    }
}
