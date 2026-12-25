//! 허용 목록. 고정한 정의와 `guard.toml`의 `[exec]`로 승인 하나를 실행해도 되는지 정한다.

use std::collections::BTreeMap;

use super::Now;
use super::handlers::{Handler, Resolver};
use crate::actions::{ActionType, ActionTypes, BindSha, ExecutedBy, Rule, params};
use crate::approval::{Approval, POLICY_PREFIX, ParamValue};
use crate::config::{AllowEntry, ConfigError, ExecConfig, Lists};
use crate::parse_error::nth;

pub struct Allowlist {
    types: ActionTypes,
    entries: Vec<Entry>,
    lists: Lists,
    handlers: BTreeMap<&'static str, Box<dyn Handler>>,
    now: Now,
}

struct Entry {
    allow: AllowEntry,
    /// 규칙 id와 미리 해석한 규칙.
    rules: Vec<(String, Rule)>,
}

impl Allowlist {
    /// 규칙을 미리 해석하고 핸들러가 있는지 확인한다. 하나라도 틀리면 만들지 않는다.
    pub fn new(
        types: ActionTypes,
        cfg: &ExecConfig,
        handlers: Vec<(&'static str, Box<dyn Handler>)>,
        now: Now,
    ) -> Result<Allowlist, ConfigError> {
        let handlers: BTreeMap<_, _> = handlers.into_iter().collect();
        let mut entries = Vec::with_capacity(cfg.allow.len());
        for (i, allow) in cfg.allow.iter().enumerate() {
            // 액션과 버전도 입력이라 자리만 적는다. 파라미터와 규칙 이름은 고정한 정의에서 온다
            let at = nth("exec.allow", i);
            let bad = |entry, reason| Err(ConfigError::BadExec { entry, reason });
            let Some(def) = types.get(&allow.action, &allow.version) else {
                return bad(at, "unknown_action_version");
            };
            if def.executor != ExecutedBy::Guard {
                return bad(at, "not_guard_executor");
            }
            if allow.approvals < def.approvals {
                return bad(at, "approvals_below_definition");
            }
            for spec in &def.params {
                if let Some(list) = spec.kind.list()
                    && !cfg.lists.strings.contains_key(list.name())
                {
                    return bad(format!("{at} {}", spec.name), "list_missing");
                }
            }
            let mut rules = Vec::with_capacity(def.execute_checks.len());
            for check in &def.execute_checks {
                match Rule::compile(check, &cfg.lists) {
                    Ok(rule) => rules.push((check.id.clone(), rule)),
                    Err(reason) => return bad(format!("{at} {}", check.id), reason),
                }
            }
            if !handlers.contains_key(def.handler.as_str()) {
                return bad(at, "handler_missing");
            }
            entries.push(Entry {
                allow: allow.clone(),
                rules,
            });
        }
        Ok(Allowlist {
            types,
            entries,
            lists: cfg.lists.clone(),
            handlers,
            now,
        })
    }

    fn handler(&self, def: &ActionType) -> Option<&dyn Handler> {
        self.handlers.get(def.handler.as_str()).map(Box::as_ref)
    }

    fn find(&self, approval: &Approval) -> Option<(&Entry, &ActionType, &dyn Handler)> {
        let (action, version) = (&approval.action, &approval.action_type_version);
        let entry = self
            .entries
            .iter()
            .find(|e| e.allow.action == *action && e.allow.version == *version)?;
        let def = self.types.get(action, version)?;
        Some((entry, def, self.handler(def)?))
    }
}

impl Resolver for Allowlist {
    /// 검사 순서와 코드는 README 「허용 목록」의 표와 같다.
    fn for_execute(&self, approval: &Approval) -> Result<&dyn Handler, String> {
        let refuse = |code: &str| Err(code.to_owned());
        // 1
        if approval
            .approvers
            .iter()
            .any(|w| w.starts_with(POLICY_PREFIX))
        {
            return refuse("policy_approval");
        }
        // 2
        let Some((entry, def, handler)) = self.find(approval) else {
            return refuse("action_not_listed");
        };
        // 3: 중복 승인자는 approval::verify가 거부했다.
        if approval.approvers.len() < entry.allow.approvals {
            return refuse("too_few_approvers");
        }
        // 4
        if approval.expires_at - approval.approved_at > def.expires_in {
            return refuse("validity_too_long");
        }
        // 5
        match (def.bind_sha, approval.bound_sha.is_empty()) {
            (BindSha::None, false) => return refuse("bound_sha_unexpected"),
            (BindSha::RepoHead | BindSha::ConfigHead, true) => return refuse("bound_sha_missing"),
            _ => {}
        }
        // 6
        match approval.params.get(&def.target_param) {
            Some(ParamValue::Text(value)) if *value == approval.target => {}
            _ => return refuse("target_param_mismatch"),
        }
        // 7
        if !entry
            .allow
            .targets
            .iter()
            .any(|pattern| target_matches(pattern, &approval.target))
        {
            return refuse("target_not_listed");
        }
        // 8
        params::check(&def.params, approval, &self.lists)?;
        // 9
        let now = (self.now)();
        for (id, rule) in &entry.rules {
            if !rule.holds(&approval.params, now) {
                return Err(format!("validation:{id}"));
            }
        }
        Ok(handler)
    }

    fn for_readback(&self, approval: &Approval) -> Option<&dyn Handler> {
        let def = self
            .types
            .get(&approval.action, &approval.action_type_version)?;
        self.handler(def)
    }
}

/// `*`는 맨 끝에만 있다. 다른 자리는 설정을 읽을 때 거부한다.
fn target_matches(pattern: &str, target: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => target.starts_with(prefix),
        None => target == pattern,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::super::Attachments;
    use super::super::handlers::{ExecuteError, Observation};
    use super::*;
    use crate::config::GuardConfig;

    const APPROVED_AT: i64 = 1_800_000_000;
    const DEFS: &str = include_str!("../../defs/actions.json");
    const CREATE_ISSUE: &str = "6aa4853a8d67f1db";
    const BLOCK_IP: &str = "ab81c8a3d1eec975";
    const PROMOTE: &str = "8656ea2b88206f7f";

    /// 호출되지 않는 핸들러. `settle_secs`로 어느 것인지 구별한다.
    struct Stub(i64);

    impl Handler for Stub {
        fn check(&self, _: &Approval, _: &Attachments) -> Result<(), String> {
            unreachable!()
        }
        fn execute(&self, _: &Approval, _: &Attachments) -> Result<(), ExecuteError> {
            unreachable!()
        }
        fn readback(&self, _: &Approval) -> Observation {
            unreachable!()
        }
        fn settle_secs(&self) -> i64 {
            self.0
        }
    }

    fn exec_config(exec: &str) -> ExecConfig {
        // RFC 8032 7.1 TEST 1 공개 키(시험용)
        let toml = format!(
            "[approval]\nmin_approvers = 1\nmax_ttl_secs = 86400\nclock_skew_secs = 60\n\
             [[approval.keys]]\nid = \"a\"\npublic_key = \"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo\"\n\
             {exec}"
        );
        GuardConfig::from_toml_str(&toml).unwrap().exec.unwrap()
    }

    fn allow(action: &str, version: &str, targets: &[&str], approvals: usize) -> String {
        format!(
            "[[exec.allow]]\naction = \"{action}\"\nversion = \"{version}\"\ntargets = {targets:?}\napprovals = {approvals}\n"
        )
    }

    const LISTS: &str = r#"
[exec.lists]
issue_containers = ["example-org/a"]
issue_labels = ["bug"]
gateways = ["edge-1"]
deploy_envs = ["staging", "prod"]
never_block = ["203.0.113.0/24"]
[exec.windows]
deploy_freeze = []
"#;

    fn build_with(types: ActionTypes, exec: &str) -> Result<Allowlist, ConfigError> {
        let handlers: Vec<(&'static str, Box<dyn Handler>)> = vec![
            ("create_issue", Box::new(Stub(1))),
            ("block_ip", Box::new(Stub(2))),
            ("promote_deploy", Box::new(Stub(3))),
            ("post_review_comment", Box::new(Stub(4))),
        ];
        let now: Now = Arc::new(|| APPROVED_AT + 10);
        Allowlist::new(types, &exec_config(exec), handlers, now)
    }

    fn build(exec: &str) -> Result<Allowlist, ConfigError> {
        build_with(ActionTypes::pinned().unwrap(), exec)
    }

    fn reason(result: Result<Allowlist, ConfigError>) -> &'static str {
        match result {
            Err(ConfigError::BadExec { reason, .. }) => reason,
            Err(other) => panic!("다른 오류: {other:?}"),
            Ok(_) => "ok",
        }
    }

    fn approval(action: &str, version: &str, target: &str, params: Value) -> Approval {
        let mut a: Approval = serde_json::from_value(json!({
            "proposal_id": "p-1", "action": action, "target": target, "reason": "",
            "bound_sha": "", "approvers": ["alice", "bob"], "approved_at": APPROVED_AT,
            "expires_at": APPROVED_AT + 60, "nonce": "a".repeat(32), "traceparent": "",
            "action_type_version": version, "params": params, "attachments": [],
            "card_template": 1, "card_sha256": "0".repeat(64),
        }))
        .unwrap();
        if a.params.contains_key("body") || a.params.contains_key("notes") {
            a.attachments = vec![crate::approval::Attachment {
                name: "x.md".into(),
                sha256: "0".repeat(64),
                size: 1,
            }];
        }
        a
    }

    fn create_issue(container: &str) -> Approval {
        let params = json!({
            "tracker": "github", "container": container, "title": "제목",
            "body": "x.md", "dedupe_key": "k", "evidence": "alert:1",
        });
        approval("create_issue", CREATE_ISSUE, container, params)
    }

    fn promote() -> Approval {
        let params = json!({
            "service": "service:checkout", "from_env": "staging", "to_env": "prod",
            "image_digest": "a".repeat(64), "check_run": "check:1", "notes": "x.md",
        });
        let mut a = approval("promote_deploy", PROMOTE, "service:checkout", params);
        a.bound_sha = "b".repeat(40);
        a
    }

    fn code(list: &Allowlist, approval: &Approval) -> String {
        match list.for_execute(approval) {
            Ok(_) => "ok".into(),
            Err(code) => code,
        }
    }

    #[test]
    fn approvals_below_definition_is_config_error() {
        let with = |n| build(&(allow("block_ip", BLOCK_IP, &["*"], n) + LISTS));
        assert_eq!(reason(with(1)), "approvals_below_definition");
        assert_eq!(reason(with(0)), "approvals_below_definition");
        assert_eq!(reason(with(2)), "ok");

        // 정의보다 높인 값도 지킨다.
        let list = with(3).unwrap();
        let params = json!({"cidr": "198.51.100.7/32", "ttl": 60, "gateway": "edge-1", "evidence": "alert:1"});
        let mut a = approval("block_ip", BLOCK_IP, "198.51.100.7/32", params);
        assert_eq!(code(&list, &a), "too_few_approvers");
        a.approvers.push("carol".into());
        assert_eq!(code(&list, &a), "ok");
    }

    #[test]
    fn publisher_action_is_config_error() {
        let exec = allow("post_review_comment", "a664643c393e7804", &["*"], 1) + LISTS;
        assert_eq!(reason(build(&exec)), "not_guard_executor");
    }

    #[test]
    fn unregistered_rule_is_config_error() {
        let exec = allow("create_issue", CREATE_ISSUE, &["*"], 1) + LISTS;
        for rule in ["no_such_rule", "attachment_items_max", "no_open_duplicate"] {
            let mut defs: Value = serde_json::from_str(DEFS).unwrap();
            assert_eq!(defs[2]["id"], "create_issue");
            defs[2]["validation"][0]["rule"]["name"] = json!(rule);
            let types = ActionTypes::parse(&defs.to_string()).unwrap();
            let err = build_with(types, &exec).err().unwrap();
            let want = ConfigError::BadExec {
                entry: "exec.allow 1번째 container_allowed".into(),
                reason: "unknown_rule",
            };
            assert_eq!(err, want, "{rule}");
        }
    }

    #[test]
    fn config_error_omits_action_and_version() {
        const TOKEN: &str = "ghs_FAKEVALUE0123";
        let good = allow("create_issue", CREATE_ISSUE, &["*"], 1);
        for (action, version) in [(TOKEN, CREATE_ISSUE), ("create_issue", TOKEN)] {
            let exec = good.clone() + &allow(action, version, &["*"], 1) + LISTS;
            let err = build(&exec).err().unwrap();
            let want = ConfigError::BadExec {
                entry: "exec.allow 2번째".into(),
                reason: "unknown_action_version",
            };
            assert_eq!(err, want);
        }
    }

    #[test]
    fn config_error_table() {
        let create = allow("create_issue", CREATE_ISSUE, &["*"], 1);
        let promote = allow("promote_deploy", PROMOTE, &["*"], 2);
        let block = allow("block_ip", BLOCK_IP, &["*"], 2);
        let cases = [
            (create.clone() + LISTS, "ok"),
            (LISTS.into(), "ok"),
            (
                allow("create_issue", BLOCK_IP, &["*"], 1) + LISTS,
                "unknown_action_version",
            ),
            (
                allow("ghost", CREATE_ISSUE, &["*"], 1) + LISTS,
                "unknown_action_version",
            ),
            // 정의는 있지만 핸들러가 없음
            (
                allow("close_issue", "4f39ec8b744ccb03", &["*"], 1) + LISTS,
                "handler_missing",
            ),
            // 규칙이 쓰는 목록, 파라미터가 쓰는 목록, 시간대
            (
                create.clone() + "[exec.lists]\nissue_labels = []\n",
                "list_missing",
            ),
            (
                create + "[exec.lists]\nissue_containers = []\n",
                "list_missing",
            ),
            (
                promote + "[exec.lists]\ndeploy_envs = [\"prod\"]\n",
                "list_missing",
            ),
            (
                block.clone() + "[exec.lists]\ngateways = [\"g\"]\nnever_block = []\n",
                "list_value",
            ),
            (
                block + "[exec.lists]\ngateways = [\"g\"]\nnever_block = [\"203.0.113.1/24\"]\n",
                "list_value",
            ),
        ];
        for (exec, want) in cases {
            assert_eq!(reason(build(&exec)), want, "{exec}");
        }
    }

    #[test]
    fn bound_sha_follows_definition() {
        let exec = allow("create_issue", CREATE_ISSUE, &["*"], 1)
            + &allow("promote_deploy", PROMOTE, &["*"], 2)
            + LISTS;
        let list = build(&exec).unwrap();
        let mut unbound = create_issue("example-org/a");
        assert_eq!(code(&list, &unbound), "ok");
        unbound.bound_sha = "b".repeat(40);
        assert_eq!(code(&list, &unbound), "bound_sha_unexpected");
        let mut bound = promote();
        assert_eq!(code(&list, &bound), "ok");
        bound.bound_sha.clear();
        assert_eq!(code(&list, &bound), "bound_sha_missing");
    }

    #[test]
    fn target_pattern_table() {
        let cases: [(&[&str], &str, bool); 10] = [
            (&["example-org/a"], "example-org/a", true),
            (&["example-org/a"], "example-org/ab", false),
            (&["example-org/ab"], "example-org/a", false),
            (&["example-org/a"], "example-org/A", false),
            (&["example-org/*"], "example-org/a", true),
            (&["example-org/*"], "example-org", false),
            (&["example-org/*"], "other/example-org/a", false),
            (&["x", "example-org/*"], "example-org/a", true),
            (&["*"], "example-org/a", true),
            (&["x", "y"], "example-org/a", false),
        ];
        for (targets, target, want) in cases {
            // 뒤 순서의 목록 검사에 걸리지 않게 대상을 목록에 넣는다.
            let lists =
                format!("[exec.lists]\nissue_containers = [{target:?}]\nissue_labels = []\n");
            let exec = allow("create_issue", CREATE_ISSUE, targets, 1) + &lists;
            let list = build(&exec).unwrap();
            let want = if want { "ok" } else { "target_not_listed" };
            assert_eq!(
                code(&list, &create_issue(target)),
                want,
                "{targets:?} {target}"
            );
        }
    }

    #[test]
    fn readback_ignores_allowlist() {
        let list = build(LISTS).unwrap();
        let mut a = create_issue("example-org/a");
        assert_eq!(code(&list, &a), "action_not_listed");
        assert_eq!(list.for_readback(&a).unwrap().settle_secs(), 1);
        assert_eq!(list.for_readback(&promote()).unwrap().settle_secs(), 3);
        // 고정하지 않은 버전과 핸들러가 없는 액션
        a.action_type_version = "0123456789abcdef".into();
        assert!(list.for_readback(&a).is_none());
        let params = json!({"issue": "issue:1"});
        let close = approval("close_issue", "4f39ec8b744ccb03", "issue:1", params);
        assert!(list.for_readback(&close).is_none());
    }
}
