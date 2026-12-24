//! 고정한 `ontology` 액션 유형 정의. 파일은 `scripts/pins.sh`가 만들고 손으로 고치지 않는다.

pub mod cidr;
pub mod params;
pub mod rules;

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

use crate::approval::{ActionDef, ActionDefs, DefError, ParamDef};
pub use cidr::Cidr;
pub use params::{ParamKind, ParamSpec};
pub use rules::Rule;

const PINNED: &str = include_str!("../../defs/actions.json");

#[derive(Debug)]
pub struct ActionTypes(Vec<ActionType>);

#[derive(Debug, Clone)]
pub struct ActionType {
    pub id: String,
    pub version: String,
    pub executor: ExecutedBy,
    /// 값이 승인 문서의 `target`과 같아야 하는 파라미터.
    pub target_param: String,
    pub params: Vec<ParamSpec>,
    /// `stages`에 `execute`가 있는 규칙만, 정의에 적은 순서.
    pub execute_checks: Vec<CheckSpec>,
    pub approvals: usize,
    pub bind_sha: BindSha,
    /// 승인의 유효 기간 상한(초).
    pub expires_in: i64,
    pub handler: String,
    description: String,
    risk: String,
    revert: RawRevert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutedBy {
    Guard,
    Publisher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindSha {
    None,
    RepoHead,
    ConfigHead,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckSpec {
    pub id: String,
    pub rule: String,
    pub args: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefsError {
    /// 정의의 `id`. 읽지 못했으면 비어 있다.
    pub action: String,
    pub reason: String,
}

impl std::fmt::Display for DefsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "액션 정의를 읽지 못했습니다({:?}: {})",
            self.action, self.reason
        )
    }
}

impl std::error::Error for DefsError {}

// 실행기가 쓰지 않는 필드도 이름을 적는다. ontology가 필드를 더하면 해석이 실패해 사람이 뜻을 본다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    #[serde(rename = "api_version")]
    _api_version: ApiVersion,
    id: String,
    version: String,
    description: String,
    #[serde(rename = "owner_team")]
    _owner_team: IgnoredAny,
    risk: String,
    executor: ExecutedBy,
    target: RawTarget,
    parameters: Vec<Map<String, Value>>,
    #[serde(rename = "proposers")]
    _proposers: IgnoredAny,
    validation: Vec<RawCheck>,
    submission: RawSubmission,
    effect: RawEffect,
    #[serde(rename = "ontology_edits")]
    _ontology_edits: IgnoredAny,
    revert: RawRevert,
    #[serde(rename = "limits")]
    _limits: IgnoredAny,
    #[serde(rename = "audit")]
    _audit: IgnoredAny,
}

#[derive(Deserialize)]
enum ApiVersion {
    #[serde(rename = "action_type.v1")]
    V1,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTarget {
    param: String,
    #[serde(rename = "object_type")]
    _object_type: IgnoredAny,
    #[serde(rename = "creates")]
    _creates: Option<IgnoredAny>,
}

/// 파라미터에서 타입과 무관한 필드. 나머지는 `ParamKind`가 읽는다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParam {
    name: String,
    required: bool,
    #[serde(rename = "description")]
    _description: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    rule: RawRule,
    stages: Vec<Stage>,
    #[serde(rename = "message")]
    _message: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    name: String,
    args: Map<String, Value>,
}

#[derive(PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Propose,
    Sign,
    Execute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubmission {
    approvals: usize,
    bind_sha: BindSha,
    expires_in: i64,
    // 승인자의 역할과 자기 승인은 승인 문서에 없어 bot-approval이 본다.
    #[serde(rename = "approver_roles")]
    _approver_roles: IgnoredAny,
    #[serde(rename = "role_scope")]
    _role_scope: IgnoredAny,
    #[serde(rename = "distinct")]
    _distinct: IgnoredAny,
    #[serde(rename = "self_approval")]
    _self_approval: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEffect {
    handler: String,
    #[serde(rename = "idempotency_key")]
    _idempotency_key: IdempotencyKey,
    #[serde(rename = "readback")]
    _readback: Readback,
}

// 실행기는 아래 두 값만 구현한다. 다른 값은 해석에 실패한다.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdempotencyKey {
    ProposalId,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Readback {
    Required,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRevert {
    kind: String,
    #[serde(default)]
    action: String,
}

impl ActionTypes {
    /// 하나라도 틀리면 전체를 만들지 않는다.
    pub fn parse(json: &str) -> Result<ActionTypes, DefsError> {
        let raw: Vec<Value> = serde_json::from_str(json).map_err(|e| DefsError {
            action: String::new(),
            reason: e.to_string(),
        })?;
        let mut types: Vec<ActionType> = Vec::with_capacity(raw.len());
        for value in raw {
            let action = value["id"].as_str().unwrap_or_default().to_owned();
            let err = |reason| DefsError { action, reason };
            match read_action(value) {
                Err(reason) => return Err(err(reason)),
                Ok(t) if find(&types, &t.id, &t.version).is_some() => {
                    return Err(err(format!("같은 버전이 두 번 있음: {}", t.version)));
                }
                Ok(t) => types.push(t),
            }
        }
        Ok(ActionTypes(types))
    }

    /// 저장소에 고정한 `defs/actions.json`.
    pub fn pinned() -> Result<ActionTypes, DefsError> {
        ActionTypes::parse(PINNED)
    }

    pub fn get(&self, action: &str, version: &str) -> Option<&ActionType> {
        find(&self.0, action, version)
    }

    /// 승인 카드 대조용 정의. `approval::verify`가 쓴다.
    pub fn card_defs(&self) -> Result<ActionDefs, DefError> {
        ActionDefs::new(self.0.iter().map(ActionType::card_def).collect())
    }
}

impl ActionType {
    fn card_def(&self) -> ActionDef {
        ActionDef {
            action: self.id.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            risk: self.risk.clone(),
            revert_kind: self.revert.kind.clone(),
            revert_action: self.revert.action.clone(),
            params: self
                .params
                .iter()
                .map(|p| ParamDef {
                    name: p.name.clone(),
                    kind: p.kind.type_name().into(),
                })
                .collect(),
        }
    }
}

fn find<'a>(types: &'a [ActionType], action: &str, version: &str) -> Option<&'a ActionType> {
    types
        .iter()
        .find(|t| t.id == action && t.version == version)
}

fn read_action(value: Value) -> Result<ActionType, String> {
    let raw: RawAction = serde_json::from_value(value).map_err(|e| e.to_string())?;
    let params = raw
        .parameters
        .into_iter()
        .map(read_param)
        .collect::<Result<_, _>>()?;
    Ok(ActionType {
        id: raw.id,
        version: raw.version,
        executor: raw.executor,
        target_param: raw.target.param,
        params,
        execute_checks: raw
            .validation
            .into_iter()
            .filter(|c| c.stages.contains(&Stage::Execute))
            .map(|c| CheckSpec {
                id: c.id,
                rule: c.rule.name,
                args: c.rule.args,
            })
            .collect(),
        approvals: raw.submission.approvals,
        bind_sha: raw.submission.bind_sha,
        expires_in: raw.submission.expires_in,
        handler: raw.effect.handler,
        description: raw.description,
        risk: raw.risk,
        revert: raw.revert,
    })
}

fn read_param(mut fields: Map<String, Value>) -> Result<ParamSpec, String> {
    let common: Map<String, Value> = ["name", "required", "description"]
        .into_iter()
        .filter_map(|key| fields.remove_entry(key))
        .collect();
    let RawParam { name, required, .. } =
        serde_json::from_value(Value::Object(common)).map_err(|e| format!("파라미터: {e}"))?;
    let kind: ParamKind = serde_json::from_value(Value::Object(fields))
        .map_err(|e| format!("파라미터 {name}: {e}"))?;
    if let ParamKind::Enum {
        values,
        values_from,
    } = &kind
        && values.is_some() == values_from.is_some()
    {
        return Err(format!("파라미터 {name}: values와 values_from 중 하나만"));
    }
    Ok(ParamSpec {
        name,
        required,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn pinned_json() -> Vec<Value> {
        serde_json::from_str(PINNED).unwrap()
    }

    fn parse_one(def: Value) -> Result<ActionTypes, DefsError> {
        ActionTypes::parse(&json!([def]).to_string())
    }

    /// `block_ip` 정의의 한 자리를 바꾼다.
    fn block_ip(pointer: &str, value: Value) -> Value {
        let mut def = pinned_json().remove(0);
        assert_eq!(def["id"], "block_ip");
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let parent = def.pointer_mut(parent).unwrap();
        match parent {
            Value::Array(items) => items[key.parse::<usize>().unwrap()] = value,
            _ => parent[key] = value,
        }
        def
    }

    #[test]
    fn pinned_versions() {
        let types = ActionTypes::pinned().unwrap();
        let versions: Vec<_> = types
            .0
            .iter()
            .map(|t| (t.id.as_str(), t.version.as_str()))
            .collect();
        assert_eq!(
            versions,
            [
                ("block_ip", "ab81c8a3d1eec975"),
                ("close_issue", "4f39ec8b744ccb03"),
                ("create_issue", "6aa4853a8d67f1db"),
                ("dismiss_review_comment", "1eaf00b1826a0550"),
                ("dismiss_review_comment", "e2dcb7b972a77f8c"),
                ("mute_alert", "41ebe215fcd35f36"),
                ("mute_alert", "d0fba6d3dcb440c4"),
                ("open_pr", "a1650f9d1a11a2b2"),
                ("post_review_comment", "a664643c393e7804"),
                ("promote_deploy", "8656ea2b88206f7f"),
                ("rollback_deploy", "253a0d6b2ac8e359"),
                ("unblock_ip", "a85fe978a9feedc4"),
                ("unmute_alert", "096bbde2c5bc3eec"),
                ("unmute_alert", "561771edf39ae4f2"),
            ]
        );
        assert!(types.get("block_ip", "ab81c8a3d1eec975").is_some());
        assert!(types.get("block_ip", "4f39ec8b744ccb03").is_none());
    }

    #[test]
    fn block_ip_is_read_as_written() {
        let types = ActionTypes::pinned().unwrap();
        let t = types.get("block_ip", "ab81c8a3d1eec975").unwrap();
        assert_eq!(t.executor, ExecutedBy::Guard);
        assert_eq!(t.target_param, "cidr");
        assert_eq!((t.approvals, t.expires_in), (2, 1800));
        assert_eq!(t.bind_sha, BindSha::None);
        assert_eq!(t.handler, "block_ip");
        let ids: Vec<_> = t.execute_checks.iter().map(|c| c.id.as_str()).collect();
        // 제안·서명 단계뿐인 no_active_overlap은 빠진다.
        assert_eq!(ids, ["public_only", "max_width", "not_allowlisted"]);
        assert_eq!(t.params[1].kind, ParamKind::Duration { max: 86400 });
        assert!(t.params.iter().all(|p| p.required));

        let defs = types.card_defs().unwrap();
        let card = defs.get("block_ip", "ab81c8a3d1eec975").unwrap();
        assert_eq!(card.risk, "high");
        assert_eq!(card.revert_kind, "action_and_expiry");
        assert_eq!(card.revert_action, "unblock_ip");
        let kinds: Vec<_> = card.params.iter().map(|p| p.kind.as_str()).collect();
        assert_eq!(kinds, ["cidr", "duration", "enum", "object_ref"]);
    }

    /// 카드에 담는 타입 이름은 정의 파일의 글자와 같다.
    #[test]
    fn card_kinds_match_definition_text() {
        let defs = ActionTypes::pinned().unwrap().card_defs().unwrap();
        for def in pinned_json() {
            let id = def["id"].as_str().unwrap();
            let card = defs.get(id, def["version"].as_str().unwrap()).unwrap();
            let want: Vec<_> = def["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["type"].as_str().unwrap())
                .collect();
            let got: Vec<_> = card.params.iter().map(|p| p.kind.as_str()).collect();
            assert_eq!(got, want, "{id}");
        }
    }

    #[test]
    fn unknown_field_is_refused() {
        assert!(parse_one(block_ip("/risk", json!("high"))).is_ok());
        for pointer in [
            "/extra",
            "/target/extra",
            "/parameters/0/extra",
            "/parameters/1/extra",
            "/parameters/2/extra",
            "/parameters/3/extra",
            "/validation/0/extra",
            "/validation/0/rule/extra",
            "/submission/extra",
            "/effect/extra",
            "/revert/extra",
        ] {
            let err = parse_one(block_ip(pointer, json!(1))).unwrap_err();
            assert_eq!(err.action, "block_ip", "{pointer}");
            assert!(err.reason.contains("unknown field"), "{pointer}: {err}");
        }
    }

    #[test]
    fn unsupported_values_are_refused() {
        for (pointer, value) in [
            ("/api_version", json!("action_type.v2")),
            ("/executor", json!("anyone")),
            ("/parameters/0/type", json!("ip")),
            ("/parameters/1", json!({"name": "ttl", "type": "duration"})),
            ("/parameters/2/values_from", json!("gateways")),
            ("/parameters/2/values", json!(["edge-1"])),
            ("/validation/0/stages/0", json!("after")),
            ("/submission/bind_sha", json!("any")),
            ("/submission/approvals", json!(-1)),
            ("/effect/readback", json!("optional")),
            ("/effect/idempotency_key", json!("cidr")),
        ] {
            let err = parse_one(block_ip(pointer, value)).unwrap_err();
            assert_eq!(err.action, "block_ip", "{pointer}");
        }
        let mut twice = pinned_json();
        twice.push(twice[0].clone());
        let err = ActionTypes::parse(&json!(twice).to_string()).unwrap_err();
        assert_eq!(err.action, "block_ip");
        assert!(ActionTypes::parse("{}").is_err());
    }
}
