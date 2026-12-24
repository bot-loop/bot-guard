//! 허용한 저장소에 이슈를 만들고 목록에서 다시 찾아 승인 내용과 비교한다.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;

use super::github::{GitHub, Post, User, text};
use super::{ExecuteError, Handler, Observation};
use crate::approval::{Approval, ParamValue};
use crate::exec::attachments::Attachments;
use crate::exec::http::{Method, encode};

const PER_PAGE: usize = 50;
const MAX_PAGES: usize = 20;
/// 승인 시각과 GitHub 시계의 차이.
const SINCE_MARGIN_SECS: i64 = 300;

pub(super) struct CreateIssue(pub(super) GitHub);

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    body: Option<String>,
    user: Option<User>,
    labels: Vec<Label>,
    /// 있으면 이슈가 아니라 PR이다.
    pull_request: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

fn read(approval: &Approval) -> Result<Post<'_>, &'static str> {
    if text(approval, "tracker") != "github" {
        return Err("tracker_unsupported");
    }
    Post::read(approval, "container")
}

/// `labels`는 필수 파라미터가 아니다.
fn labels(approval: &Approval) -> &[String] {
    match approval.params.get("labels") {
        Some(ParamValue::List(labels)) => labels,
        _ => &[],
    }
}

impl CreateIssue {
    /// 이 제안의 표식으로 끝나는 이슈. 쪽을 넘기는 사이 밀려 두 번 보인 이슈는 하나로 센다.
    fn find(&self, approval: &Approval, post: &Post) -> Result<BTreeMap<u64, Issue>, String> {
        let GitHub { api, login } = &self.0;
        let since = Timestamp::from_second(approval.approved_at.saturating_sub(SINCE_MARGIN_SECS))
            .map_err(|_| "approved_at_range")?;
        let base = format!(
            "/repos/{}/issues?state=all&creator={}&sort=created&direction=desc&since={}&per_page={PER_PAGE}",
            post.repo,
            encode(login),
            encode(&since.to_string()),
        );
        let marker = post.marker();
        let mut found = BTreeMap::new();
        for page in 1..=MAX_PAGES {
            let issues: Vec<Issue> = api.get(&format!("{base}&page={page}"))?;
            let last = issues.len() < PER_PAGE;
            found.extend(
                issues
                    .into_iter()
                    .filter(|i| i.pull_request.is_none())
                    .filter(|i| i.body.as_ref().is_some_and(|b| b.ends_with(&marker)))
                    .map(|i| (i.number, i)),
            );
            if last {
                return Ok(found);
            }
        }
        Err("too_many_issues".into())
    }

    fn observe(&self, approval: &Approval) -> Result<Observation, String> {
        let post = read(approval)?;
        let found = self.find(approval, &post)?;
        let Some((&number, issue)) = found.first_key_value() else {
            return Ok(Observation::Absent);
        };
        let wanted: BTreeSet<&str> = labels(approval).iter().map(String::as_str).collect();
        let actual: BTreeSet<&str> = issue.labels.iter().map(|l| l.name.as_str()).collect();
        let detail = if found.len() > 1 {
            "duplicate"
        } else if issue.user.as_ref().is_none_or(|u| u.login != self.0.login) {
            "author"
        } else if issue.title != post.title {
            "title"
        } else if actual != wanted {
            "labels"
        } else if !post.body_matches(approval, issue.body.as_deref().unwrap_or_default()) {
            "body"
        } else {
            return Ok(post.applied(number));
        };
        Ok(post.mismatch(number, detail))
    }
}

impl Handler for CreateIssue {
    fn check(&self, approval: &Approval, attachments: &Attachments) -> Result<(), String> {
        read(approval)?.body(approval, attachments)?;
        Ok(())
    }

    fn execute(&self, approval: &Approval, attachments: &Attachments) -> Result<(), ExecuteError> {
        let refuse = |code: &str| ExecuteError::NotApplied(code.into());
        let post = read(approval).map_err(refuse)?;
        let body = post.body(approval, attachments).map_err(refuse)?;
        let IgnoredAny = self.0.api.send(
            Method::POST,
            &format!("/repos/{}/issues", post.repo),
            &json!({ "title": post.title, "body": body, "labels": labels(approval) }),
            201,
        )?;
        Ok(())
    }

    fn readback(&self, approval: &Approval) -> Observation {
        self.observe(approval)
            .unwrap_or_else(Observation::Undetermined)
    }

    fn settle_secs(&self) -> i64 {
        120
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::testing::{LOGIN, Mock, REPO, TOKEN, issue_approval};
    use super::*;
    use crate::exec::handlers::github::sha256_hex;

    const BODY: &str = "p95가 두 배로 늘었습니다.\n\n- 근거: alert:1";
    const POST: &str = "POST /repos/example-org/example-repo/issues";

    /// 승인 시각에서 300초 앞. 1800000000은 2027-01-15T08:00:00Z.
    fn list(page: usize) -> String {
        format!(
            "GET /repos/example-org/example-repo/issues?state=all&creator=example-bot&sort=created&direction=desc&since=2027-01-15T07%3A55%3A00Z&per_page=50&page={page}"
        )
    }

    fn setup(name: &str) -> (Mock, Box<dyn Handler>, Approval, Attachments) {
        let mock = Mock::new(name);
        let handler = mock.handler("create_issue");
        let files = Attachments::for_test(&[("body.md", BODY.as_bytes())]);
        (mock, handler, issue_approval(BODY.as_bytes()), files)
    }

    fn sent_body() -> String {
        format!("{BODY}\n\n<!-- bot-guard proposal_id=prop-0001 -->")
    }

    fn issue() -> Value {
        json!({
            "number": 12, "title": "응답 지연 증가", "body": sent_body(),
            "user": { "login": LOGIN }, "labels": [{ "name": "ops" }, { "name": "bug" }],
            "html_url": "https://example.com/x", "state": "closed",
        })
    }

    fn mismatch(detail: &str) -> Observation {
        Observation::Mismatch {
            external_ref: format!("{REPO}#12"),
            detail: detail.into(),
        }
    }

    #[test]
    fn creates_and_reads_back() {
        let (mock, handler, approval, files) = setup("issue-ok");
        mock.on(POST, 201, &issue());
        // 되읽기는 PR, 다른 제안, 본문 없는 이슈를 건너뛴다
        let mut pull = issue();
        pull["number"] = json!(14);
        pull["pull_request"] = json!({ "url": "x" });
        let mut other = issue();
        other["number"] = json!(13);
        other["body"] = json!("x\n\n<!-- bot-guard proposal_id=prop-00011 -->");
        let mut empty = issue();
        empty["number"] = json!(11);
        empty["body"] = Value::Null;
        mock.on(&list(1), 200, &json!([pull, other, issue(), empty]));

        handler.check(&approval, &files).unwrap();
        assert!(mock.log().is_empty());
        handler.execute(&approval, &files).unwrap();
        let applied = Observation::Applied {
            external_ref: "example-org/example-repo#12".into(),
        };
        assert_eq!(handler.readback(&approval), applied);

        assert_eq!(mock.log(), [POST, &list(1)]);
        let want =
            json!({ "title": "응답 지연 증가", "body": sent_body(), "labels": ["bug", "ops"] });
        assert_eq!(mock.sent(POST), want);
    }

    #[test]
    fn labels_are_optional() {
        let (mock, handler, mut approval, files) = setup("issue-no-labels");
        approval.params.remove("labels");
        let mut unlabeled = issue();
        unlabeled["labels"] = json!([]);
        mock.on(POST, 201, &unlabeled);
        mock.on(&list(1), 200, &json!([unlabeled]));
        handler.execute(&approval, &files).unwrap();
        assert_eq!(mock.sent(POST)["labels"], json!([]));
        assert!(matches!(
            handler.readback(&approval),
            Observation::Applied { .. }
        ));
    }

    #[test]
    fn check_table() {
        let (mock, handler, approval, files) = setup("issue-check");
        for (param, value, want) in [
            ("tracker", "jira", "tracker_unsupported"),
            ("container", "example-org", "repo_format"),
            ("container", "example-org/../x", "repo_format"),
            ("title", "", "title_format"),
            ("title", " 제목", "title_format"),
            ("title", "제목\u{3000}", "title_format"),
            ("body", "other.md", "attachment_missing"),
        ] {
            let mut approval = approval.clone();
            let value = ParamValue::Text(value.into());
            approval.params.insert(param.into(), value);
            let code = handler.check(&approval, &files).unwrap_err();
            assert_eq!(code, want, "{param}");
            let refused = ExecuteError::NotApplied(want.into());
            assert_eq!(handler.execute(&approval, &files), Err(refused), "{param}");
        }
        for (body, want) in [
            (&b"\xff"[..], "body_not_text"),
            (b"a\0b", "body_not_text"),
            (b"<!-- bot-guard proposal_id=x -->\nmore", "body_has_marker"),
        ] {
            let files = Attachments::for_test(&[("body.md", body)]);
            assert_eq!(handler.check(&approval, &files).unwrap_err(), want);
        }
        let mut spaced = approval;
        spaced.proposal_id = "a b".into();
        let code = handler.check(&spaced, &files).unwrap_err();
        assert_eq!(code, "proposal_id_unsupported");
        assert!(mock.log().is_empty());
    }

    #[test]
    fn long_body_is_refused() {
        let (_mock, handler, approval, _) = setup("issue-long");
        let marker = "\n\n<!-- bot-guard proposal_id=prop-0001 -->".len();
        // 글자 수로 센다. `가`는 3바이트다.
        for letter in ["a", "가"] {
            let body = |n: usize| {
                let text = letter.repeat(n);
                handler.check(
                    &approval,
                    &Attachments::for_test(&[("body.md", text.as_bytes())]),
                )
            };
            assert_eq!(body(65_536 - marker), Ok(()));
            assert_eq!(body(65_536 - marker + 1), Err("body_too_long".into()));
        }
    }

    #[test]
    fn forbidden_is_not_applied() {
        let (mock, handler, approval, files) = setup("issue-403");
        mock.on(POST, 403, &json!({ "message": "Resource not accessible" }));
        assert_eq!(
            handler.execute(&approval, &files),
            Err(ExecuteError::NotApplied("http_403".into()))
        );
        assert_eq!(mock.log(), [POST]);
    }

    #[test]
    fn readback_mismatch_table() {
        let (mock, handler, approval, _) = setup("issue-mismatch");
        let changed_body = sent_body().replace("두 배", "세 배");
        let no_gap = sent_body().replace("\n\n<!--", "\n<!--");
        for (field, value, want) in [
            ("user", json!({ "login": "mallory" }), "author"),
            // GitHub가 저장한 표기와 설정·승인의 표기가 다르면 성공으로 적지 않는다
            ("user", json!({ "login": "Example-Bot" }), "author"),
            ("user", Value::Null, "author"),
            ("title", json!("응답 지연"), "title"),
            ("labels", json!([{ "name": "bug" }]), "labels"),
            (
                "labels",
                json!([{ "name": "Bug" }, { "name": "ops" }]),
                "labels",
            ),
            (
                "labels",
                json!([{ "name": "bug" }, { "name": "ops" }, { "name": "x" }]),
                "labels",
            ),
            ("body", json!(changed_body), "body"),
            ("body", json!(no_gap), "body"),
        ] {
            let mut wrong = issue();
            wrong[field] = value;
            mock.on(&list(1), 200, &json!([wrong]));
            assert_eq!(handler.readback(&approval), mismatch(want), "{field}");
        }
        let mut twin = issue();
        twin["number"] = json!(15);
        mock.on(&list(1), 200, &json!([twin, issue()]));
        assert_eq!(handler.readback(&approval), mismatch("duplicate"));
    }

    #[test]
    fn missing_issue_is_absent() {
        let (mock, handler, approval, _) = setup("issue-absent");
        // 표식이 본문 끝이 아니면 이 제안의 이슈가 아니다
        let mut quoted = issue();
        quoted["body"] = json!(sent_body() + "\n인용");
        mock.on(&list(1), 200, &json!([quoted]));
        assert_eq!(handler.readback(&approval), Observation::Absent);
    }

    #[test]
    fn readback_error_is_undetermined() {
        let (mock, handler, approval, _) = setup("issue-unread");
        let undetermined = |code: &str| Observation::Undetermined(code.into());
        for status in [401, 403, 404, 500, 503] {
            mock.on(&list(1), status, &json!([]));
            let want = undetermined(&format!("http_{status}"));
            assert_eq!(handler.readback(&approval), want);
        }
        mock.on(&list(1), 200, &json!({ "message": "x" }));
        let malformed = undetermined("response_malformed");
        assert_eq!(handler.readback(&approval), malformed);
        std::fs::remove_file(mock.token_file()).unwrap();
        let no_token = undetermined("token_unavailable");
        assert_eq!(handler.readback(&approval), no_token);
    }

    #[test]
    fn approved_at_out_of_range_is_undetermined() {
        let (mock, handler, mut approval, _) = setup("issue-approved-at");
        let last = Timestamp::MAX.as_second() + 300;
        for approved_at in [last + 1, i64::MAX, i64::MIN] {
            approval.approved_at = approved_at;
            let want = Observation::Undetermined("approved_at_range".into());
            assert_eq!(handler.readback(&approval), want, "{approved_at}");
        }
        assert!(mock.log().is_empty());
        // 표현할 수 있는 마지막 시각은 요청까지 간다
        approval.approved_at = last;
        let unknown_route = Observation::Undetermined("http_404".into());
        assert_eq!(handler.readback(&approval), unknown_route);
        assert_eq!(mock.log().len(), 1);
    }

    #[test]
    fn readback_follows_pages() {
        let (mock, handler, approval, _) = setup("issue-pages");
        let mut other = issue();
        other["body"] = json!("관계없는 이슈");
        let full = json!(vec![other; 50]);
        for page in 1..=20 {
            mock.on(&list(page), 200, &full);
        }
        let too_many = Observation::Undetermined("too_many_issues".into());
        assert_eq!(handler.readback(&approval), too_many);
        let pages: Vec<String> = (1..=20).map(list).collect();
        assert_eq!(mock.log(), pages);

        // 쪽 경계에서 밀려 같은 이슈가 두 쪽에 보여도 하나다
        let mut first = full;
        first[49] = issue();
        mock.on(&list(1), 200, &first);
        mock.on(&list(2), 200, &json!([issue()]));
        assert!(matches!(
            handler.readback(&approval),
            Observation::Applied { .. }
        ));
    }

    #[test]
    fn upstream_text_is_not_kept() {
        let (mock, handler, approval, files) = setup("issue-leak");
        let leak = json!({ "message": TOKEN });
        let mut kept = Vec::new();
        for status in [200, 201, 302, 403, 500] {
            mock.on(POST, status, &leak);
            mock.on(&list(1), status, &leak);
            kept.push(format!("{:?}", handler.execute(&approval, &files)));
            kept.push(format!("{:?}", handler.readback(&approval)));
        }
        mock.respond(
            POST,
            wiremock::ResponseTemplate::new(201).set_body_string(TOKEN),
        );
        kept.push(format!("{:?}", handler.execute(&approval, &files)));
        for (field, value) in [
            ("title", json!(TOKEN)),
            ("user", json!({ "login": TOKEN })),
            ("html_url", json!(TOKEN)),
        ] {
            let mut leaking = issue();
            leaking[field] = value;
            mock.on(&list(1), 200, &json!([leaking]));
            kept.push(format!("{:?}", handler.readback(&approval)));
        }
        for text in kept {
            assert!(!text.contains(TOKEN), "{text}");
        }
    }

    #[test]
    fn body_hash_comes_from_approval() {
        let (mock, handler, mut approval, _) = setup("issue-hash");
        mock.on(&list(1), 200, &json!([issue()]));
        approval.attachments[0].sha256 = sha256_hex(b"other");
        assert_eq!(handler.readback(&approval), mismatch("body"));
    }
}
