//! 승인 카드. 승인자가 본 값을 고정한 정의와 서명된 payload로 다시 만들어 `card_sha256`과 대조한다.
//! 바이트 규칙은 `docs/design/tasks/bg-v2x.md` 「카드 정규 표현」.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::error::ApprovalError;
use super::fields::{has_control, is_lower_hex, valid_name};
use super::{Approval, Attachment, ParamValue};

/// 검증기가 아는 카드 템플릿 번호.
pub const CARD_TEMPLATE: i64 = 1;
/// 카드 해시 앞에 붙이는 도메인 분리 접두사.
pub const CARD_DOMAIN: &[u8] = b"bot-loop/approval-card\0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDef {
    pub name: String,
    /// 정의의 `parameters[].type`. 해석하지 않고 카드에 그대로 담는다.
    pub kind: String,
}

/// 카드를 만드는 데 쓰는 액션 유형 정의. `bot-approval`이 아닌 실행기가 따로 고정한 값이어야 한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDef {
    pub action: String,
    pub version: String,
    pub description: String,
    pub risk: String,
    pub revert_kind: String,
    pub revert_action: String,
    pub params: Vec<ParamDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefError {
    pub action: String,
    pub field: &'static str,
}

impl fmt::Display for DefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "액션 정의의 {} 값이 올바르지 않습니다({:?})",
            self.field, self.action
        )
    }
}

impl std::error::Error for DefError {}

/// 검사를 통과한 정의만 담는다. 키는 `(action, version)`.
#[derive(Debug, Default)]
pub struct ActionDefs(BTreeMap<String, BTreeMap<String, ActionDef>>);

impl ActionDefs {
    /// 하나라도 틀리면 전체를 만들지 않는다.
    pub fn new(defs: Vec<ActionDef>) -> Result<ActionDefs, DefError> {
        let mut out: BTreeMap<String, BTreeMap<String, ActionDef>> = BTreeMap::new();
        for def in defs {
            let err = |field| DefError {
                action: def.action.clone(),
                field,
            };
            check_def(&def).map_err(err)?;
            match out
                .entry(def.action.clone())
                .or_default()
                .entry(def.version.clone())
            {
                Entry::Vacant(slot) => slot.insert(def),
                Entry::Occupied(_) => return Err(err("duplicate")),
            };
        }
        Ok(ActionDefs(out))
    }

    pub fn get(&self, action: &str, version: &str) -> Option<&ActionDef> {
        self.0.get(action)?.get(version)
    }
}

/// 어긴 필드 이름을 돌려준다.
fn check_def(d: &ActionDef) -> Result<(), &'static str> {
    if !valid_name(&d.action) {
        return Err("action");
    }
    if d.version.len() != 16 || !is_lower_hex(&d.version) {
        return Err("version");
    }
    if d.description.is_empty() || d.description.len() > 512 || has_control(&d.description) {
        return Err("description");
    }
    if !matches!(d.risk.as_str(), "low" | "medium" | "high") {
        return Err("risk");
    }
    let needs_action = match d.revert_kind.as_str() {
        "action" | "action_and_expiry" => true,
        "none" | "expiry" => false,
        _ => return Err("revert_kind"),
    };
    let revert_action_ok = if needs_action {
        valid_name(&d.revert_action)
    } else {
        d.revert_action.is_empty()
    };
    if !revert_action_ok {
        return Err("revert_action");
    }
    let params_ok = d.params.len() <= 32
        && d.params.iter().enumerate().all(|(i, p)| {
            valid_name(&p.name)
                && valid_name(&p.kind)
                && d.params[..i].iter().all(|prev| prev.name != p.name)
        });
    if !params_ok {
        return Err("params");
    }
    Ok(())
}

// 필드 선언 순서가 정규 표현의 키 순서다.
#[derive(Serialize)]
struct Card<'a> {
    template: i64,
    action: CardAction<'a>,
    untrusted: Untrusted<'a>,
}

#[derive(Serialize)]
struct CardAction<'a> {
    id: &'a str,
    version: &'a str,
    description: &'a str,
    risk: &'a str,
    revert_kind: &'a str,
    revert_action: &'a str,
    target: &'a str,
    bound_sha: &'a str,
    params: Vec<CardParam<'a>>,
    attachments: &'a [Attachment],
}

#[derive(Serialize)]
struct CardParam<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    value: &'a ParamValue,
}

#[derive(Serialize)]
struct Untrusted<'a> {
    reason: &'a str,
}

/// 카드의 정규 표현 바이트. 정의에 없는 파라미터가 있으면 None.
pub fn card_canonical(a: &Approval, def: &ActionDef) -> Option<Vec<u8>> {
    // 승인자가 보지 못한 값을 카드에서 조용히 빼지 않는다.
    if !a
        .params
        .keys()
        .all(|name| def.params.iter().any(|p| p.name == *name))
    {
        return None;
    }
    let params = def
        .params
        .iter()
        .filter_map(|p| {
            a.params.get(&p.name).map(|value| CardParam {
                name: &p.name,
                kind: &p.kind,
                value,
            })
        })
        .collect();
    let card = Card {
        template: a.card_template,
        action: CardAction {
            id: &a.action,
            version: &a.action_type_version,
            description: &def.description,
            risk: &def.risk,
            revert_kind: &def.revert_kind,
            revert_action: &def.revert_action,
            target: &a.target,
            bound_sha: &a.bound_sha,
            params,
            attachments: &a.attachments,
        },
        untrusted: Untrusted { reason: &a.reason },
    };
    Some(serde_json::to_vec(&card).expect("문자열과 정수만 있는 구조체의 직렬화"))
}

fn card_hash(canonical: &[u8]) -> String {
    Sha256::new()
        .chain_update(CARD_DOMAIN)
        .chain_update(canonical)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 다시 만든 카드의 해시가 서명된 `card_sha256`과 같은지 확인한다.
pub(super) fn check(a: &Approval, def: &ActionDef) -> Result<(), ApprovalError> {
    match card_canonical(a, def) {
        Some(bytes) if card_hash(&bytes) == a.card_sha256 => Ok(()),
        _ => Err(ApprovalError::CardMismatch),
    }
}
