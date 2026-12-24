//! 서명한 봉투를 허용 목록이 붙은 실행기에 넣는다. 거부하면 핸들러도 저장소도 건드리지 않는다.

mod common;
mod exec_support;

use std::sync::Arc;

use bot_guard::actions::ActionTypes;
use bot_guard::config::{ApprovalConfig, ExecConfig, GuardConfig};
use bot_guard::exec::handlers::{self, Handler};
use bot_guard::exec::{Allowlist, AttachmentError, Executor, Now, Refusal, RunError, State};
use exec_support::*;
use serde_json::{Value, json};

const DEFS: &str = include_str!("../defs/actions.json");
const EXAMPLE: &str = include_str!("../guard.toml.example");
const BLOCK_IP: &str = "ab81c8a3d1eec975";
const TARGET: &str = "198.51.100.7/32";

const EXEC: &str = r#"
[[exec.allow]]
action = "block_ip"
version = "ab81c8a3d1eec975"
targets = ["198.51.100.*", "10.0.0.0/24"]
approvals = 2

[exec.lists]
gateways = ["edge-1"]
never_block = ["203.0.113.0/24"]
"#;

fn config(exec: &str) -> (ApprovalConfig, ExecConfig) {
    let head = EXAMPLE.split("[[exec.allow]]").next().unwrap();
    let cfg = GuardConfig::from_toml_str(&format!("{head}{exec}")).unwrap();
    (cfg.approval, cfg.exec.unwrap())
}

fn allowlist(types: ActionTypes, cfg: &ExecConfig, name: &'static str, fake: &Fake) -> Allowlist {
    let handlers: Vec<(&'static str, Box<dyn Handler>)> = vec![(name, Box::new(fake.clone()))];
    let now: Now = Arc::new(|| NOW);
    Allowlist::new(types, cfg, handlers, now).unwrap()
}

struct Setup {
    _dir: TempDir,
    fake: Fake,
    executor: Executor,
}

/// `defs`는 고정한 정의를 바꾼 JSON. 승인 검증과 허용 목록이 같은 정의를 쓴다.
fn setup_with(defs: &str) -> Setup {
    let dir = TempDir::new();
    let fake = Fake::new(&dir.0);
    let types = ActionTypes::parse(defs).unwrap();
    let (mut approval, exec) = config(EXEC);
    approval.actions = types.card_defs().unwrap();
    let executor = Executor::open(
        &fake.db(),
        approval,
        Box::new(allowlist(types, &exec, "block_ip", &fake)),
        Box::new(fake.clone()),
        Box::new(|| NOW),
    )
    .unwrap();
    Setup {
        _dir: dir,
        fake,
        executor,
    }
}

fn block_ip(cidr: &str) -> Value {
    json!({
        "proposal_id": "p-1", "action": "block_ip", "target": cidr, "reason": "test",
        "bound_sha": "", "approvers": ["alice", "bob"],
        "approved_at": APPROVED_AT, "expires_at": APPROVED_AT + 1800,
        "nonce": nonce('a'), "traceparent": "", "action_type_version": BLOCK_IP,
        "params": {"cidr": cidr, "ttl": 3600, "gateway": "edge-1", "evidence": "alert:1"},
        "attachments": [], "card_template": 1,
    })
}

fn assert_refused(setup: &Setup, defs: &str, payload: Value, code: &str) {
    assert_refused_with(setup, defs, payload, Refusal::NotAllowed(code.into()));
}

fn assert_refused_with(setup: &Setup, defs: &str, payload: Value, why: Refusal) {
    let defs = ActionTypes::parse(defs).unwrap().card_defs().unwrap();
    let result = setup.executor.run(&sealed(&defs, payload));
    assert_eq!(result, Err(RunError::Refused(why)));
    assert_eq!(calls(&setup.fake.dir), 0);
    assert_eq!(readbacks(&setup.fake.dir), 0);
    assert_eq!(setup.executor.find(&nonce('a')).unwrap(), None);
}

#[test]
fn listed_action_runs() {
    let setup = setup_with(DEFS);
    let defs = ActionTypes::pinned().unwrap().card_defs().unwrap();
    let verdict = setup
        .executor
        .run(&sealed(&defs, block_ip(TARGET)))
        .unwrap();
    assert_eq!(
        (verdict.state, verdict.external_ref.as_str()),
        (State::Succeeded, "ref-p-1")
    );
    assert_eq!(calls(&setup.fake.dir), 1);
}

/// 거부는 승인을 소모하지 않는다. 같은 승인을 맞게 고친 설정에서 다시 쓸 수 있다.
#[test]
fn refused_approval_is_not_consumed() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip(TARGET);
    payload["approvers"] = json!(["alice"]);
    assert_refused(&setup, DEFS, payload, "too_few_approvers");
    let defs = ActionTypes::pinned().unwrap().card_defs().unwrap();
    let verdict = setup.executor.run(&sealed(&defs, block_ip(TARGET)));
    assert_eq!(verdict.unwrap().state, State::Succeeded);
}

/// `block_ip` 정의의 한 필드만 바꾼 정의를 더한다. 승인 검증은 통과하고 허용 목록에만 없다.
fn defs_with_variant(field: &str, value: &str) -> String {
    let mut defs: Value = serde_json::from_str(DEFS).unwrap();
    let mut variant = defs[0].clone();
    assert_eq!(variant["id"], "block_ip");
    variant[field] = json!(value);
    defs.as_array_mut().unwrap().push(variant);
    defs.to_string()
}

#[test]
fn unlisted_version_is_refused() {
    let defs = defs_with_variant("version", "0123456789abcdef");
    let setup = setup_with(&defs);
    let mut payload = block_ip(TARGET);
    payload["action_type_version"] = json!("0123456789abcdef");
    assert_refused(&setup, &defs, payload, "action_not_listed");
}

#[test]
fn unlisted_action_is_refused() {
    let defs = defs_with_variant("id", "block_ip_again");
    let setup = setup_with(&defs);
    let mut payload = block_ip(TARGET);
    payload["action"] = json!("block_ip_again");
    assert_refused(&setup, &defs, payload, "action_not_listed");
}

#[test]
fn one_approver_for_block_ip_is_refused() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip(TARGET);
    payload["approvers"] = json!(["alice"]);
    // [approval]의 min_approvers = 1은 통과한다
    assert_refused(&setup, DEFS, payload, "too_few_approvers");
}

#[test]
fn signed_policy_approval_is_refused() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip("pr:1");
    payload["action"] = json!("post_review_comment");
    payload["action_type_version"] = json!("a664643c393e7804");
    payload["approvers"] = json!(["policy:post_review_comment@a664643c393e7804"]);
    payload["bound_sha"] = json!("b".repeat(40));
    payload["params"] =
        json!({"pr": "pr:1", "head_sha": "b".repeat(40), "comments": "c.json", "summary": "요약"});
    payload["attachments"] = json!([{"name": "c.json", "sha256": "0".repeat(64), "size": 2}]);
    assert_refused(&setup, DEFS, payload, "policy_approval");
}

#[test]
fn validity_longer_than_definition_is_refused() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip(TARGET);
    // 정의는 1800초, [approval]의 max_ttl_secs는 86400초. 1800초는 listed_action_runs가 통과시킨다
    payload["expires_at"] = json!(APPROVED_AT + 1801);
    assert_refused(&setup, DEFS, payload, "validity_too_long");
}

#[test]
fn target_differs_from_param() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip(TARGET);
    payload["params"]["cidr"] = json!("198.51.100.8/32");
    assert_refused(&setup, DEFS, payload, "target_param_mismatch");
}

#[test]
fn target_outside_pattern_is_refused() {
    let setup = setup_with(DEFS);
    let payload = block_ip("192.0.2.1/32");
    assert_refused(&setup, DEFS, payload, "target_not_listed");
}

#[test]
fn param_outside_definition_is_refused() {
    let setup = setup_with(DEFS);
    let mut payload = block_ip(TARGET);
    payload["params"]["ttl"] = json!(86401);
    assert_refused(&setup, DEFS, payload, "param_range");
}

#[test]
fn failed_rule_reports_validation_id() {
    let setup = setup_with(DEFS);
    let payload = block_ip("10.0.0.0/24");
    assert_refused(&setup, DEFS, payload, "validation:public_only");
}

fn create_issue(container: &str) -> Value {
    json!({
        "proposal_id": "p-1", "action": "create_issue", "target": container, "reason": "test",
        "bound_sha": "", "approvers": ["alice"],
        "approved_at": APPROVED_AT, "expires_at": APPROVED_AT + 1800,
        "nonce": nonce('a'), "traceparent": "", "action_type_version": "6aa4853a8d67f1db",
        "params": {
            "tracker": "github", "container": container, "title": "제목",
            "body": "body.md", "dedupe_key": "k", "evidence": "alert:1",
        },
        "attachments": [{"name": "body.md", "sha256": "0".repeat(64), "size": 1}],
        "card_template": 1,
    })
}

/// 저장소는 `targets`와 `config.issue_containers`에 모두 있어야 한다.
#[test]
fn issue_container_outside_list_is_refused() {
    let types = || ActionTypes::pinned().unwrap();
    let not_allowed = |code: &str| Refusal::NotAllowed(code.into());
    for (container, why) in [
        ("example-org/other", not_allowed("target_not_listed")),
        ("example-org/listed-only", not_allowed("target_not_listed")),
        (
            "example-org/target-only",
            not_allowed("validation:container_allowed"),
        ),
        // 목록을 모두 지난 승인은 첨부 확인에서 멈춘다
        (
            "example-org/both",
            Refusal::Attachment(AttachmentError::Missing),
        ),
    ] {
        let (approval, exec) = config(
            r#"
[[exec.allow]]
action = "create_issue"
version = "6aa4853a8d67f1db"
targets = ["example-org/both", "example-org/target-only"]
approvals = 1

[exec.lists]
issue_containers = ["example-org/both", "example-org/listed-only"]
issue_labels = []
"#,
        );
        let dir = TempDir::new();
        let fake = Fake::new(&dir.0);
        let executor = Executor::open(
            &fake.db(),
            approval,
            Box::new(allowlist(types(), &exec, "create_issue", &fake)),
            Box::new(fake.clone()),
            Box::new(|| NOW),
        )
        .unwrap();
        let setup = Setup {
            _dir: dir,
            fake,
            executor,
        };
        assert_refused_with(&setup, DEFS, create_issue(container), why);
    }
}

fn open_pr(repo: &str) -> Value {
    json!({
        "proposal_id": "p-1", "action": "open_pr", "target": repo, "reason": "test",
        "bound_sha": "b".repeat(40), "approvers": ["alice"],
        "approved_at": APPROVED_AT, "expires_at": APPROVED_AT + 1800,
        "nonce": nonce('a'), "traceparent": "", "action_type_version": "a1650f9d1a11a2b2",
        "params": {
            "repo": repo, "base": "main", "title": "제목",
            "body": "body.md", "changes": "changes.json",
        },
        "attachments": [
            {"name": "body.md", "sha256": "0".repeat(64), "size": 1},
            {"name": "changes.json", "sha256": "0".repeat(64), "size": 1},
        ],
        "card_template": 1,
    })
}

/// 저장소는 `targets`와 `config.pr_repos`에 모두 있어야 한다.
#[test]
fn pr_repo_outside_list_is_refused() {
    let not_allowed = |code: &str| Refusal::NotAllowed(code.into());
    let mut unbound = open_pr("example-org/both");
    unbound["bound_sha"] = json!("");
    for (payload, why) in [
        (
            open_pr("example-org/listed-only"),
            not_allowed("target_not_listed"),
        ),
        (
            open_pr("example-org/target-only"),
            not_allowed("validation:repo_allowed"),
        ),
        (unbound, not_allowed("bound_sha_missing")),
        // 목록을 모두 지난 승인은 첨부 확인에서 멈춘다
        (
            open_pr("example-org/both"),
            Refusal::Attachment(AttachmentError::Missing),
        ),
    ] {
        let (approval, exec) = config(
            r#"
[[exec.allow]]
action = "open_pr"
version = "a1650f9d1a11a2b2"
targets = ["example-org/both", "example-org/target-only"]
approvals = 1

[exec.lists]
pr_repos = ["example-org/both", "example-org/listed-only"]
"#,
        );
        let dir = TempDir::new();
        let fake = Fake::new(&dir.0);
        let types = ActionTypes::pinned().unwrap();
        let executor = Executor::open(
            &fake.db(),
            approval,
            Box::new(allowlist(types, &exec, "open_pr", &fake)),
            Box::new(fake.clone()),
            Box::new(|| NOW),
        )
        .unwrap();
        let setup = Setup {
            _dir: dir,
            fake,
            executor,
        };
        assert_refused_with(&setup, DEFS, payload, why);
    }
}

#[test]
fn example_config_loads() {
    let cfg = GuardConfig::from_toml_str(EXAMPLE).unwrap();
    let exec = cfg.exec.unwrap();
    let written = EXAMPLE.matches("\n[[exec.allow]]\n").count();
    assert!(written > 0);
    assert_eq!(exec.allow.len(), written);
    let listed: Vec<_> = exec
        .allow
        .iter()
        .map(|a| (a.action.as_str(), a.version.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("create_issue", "6aa4853a8d67f1db"),
            ("open_pr", "a1650f9d1a11a2b2"),
            ("mute_alert", "d0fba6d3dcb440c4"),
            ("promote_deploy", "8656ea2b88206f7f"),
        ]
    );
    // 예시의 두 목록이 어긋나면 핸들러나 허용 목록 한쪽에서 모두 거부된다
    let handled: Vec<_> = exec.open_pr.iter().map(|e| e.repo.as_str()).collect();
    assert_eq!(exec.lists.strings["pr_repos"], handled);
    let now: Now = Arc::new(|| NOW);
    let built = handlers::build(&exec, &now);
    Allowlist::new(ActionTypes::pinned().unwrap(), &exec, built, now).unwrap();
}
