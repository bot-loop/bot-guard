//! 승인 문서 해석과 ed25519 검증. 형식은 README 「승인 문서 형식 v2」.
//!
//! 서명은 정규화 JSON이 아니라 payload 바이트 그대로에 한다. 서명을 확인하기 전에는
//! payload를 해석하지 않는다.

mod card;
mod envelope;
mod error;
mod fields;
mod json;
mod params;

use std::collections::BTreeMap;

use ed25519_dalek::Signature;
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::ApprovalConfig;
pub use card::{
    ActionDef, ActionDefs, CARD_DOMAIN, CARD_TEMPLATE, DefError, ParamDef, card_canonical,
};
pub(crate) use envelope::decode_key_bytes;
pub use error::ApprovalError;
pub(crate) use fields::{POLICY_PREFIX, has_control, is_lower_hex};
use json::ObjectOnly;
pub use params::{MAX_SAFE_INT, ParamValue};

/// 서명 대상 앞에 붙이는 도메인 분리 접두사. 다른 용도의 서명을 승인으로 재사용하지 못하게 한다.
pub const DOMAIN: &[u8] = b"bot-loop/approval/v2\0";
pub const MAX_ENVELOPE_BYTES: usize = 16 * 1024;
/// 첨부 하나의 형식 상한. 파라미터별 상한은 액션 유형 정의가 더 좁게 둔다.
pub const MAX_ATTACHMENT_BYTES: i64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub name: String,
    pub sha256: String,
    pub size: i64,
}

fn attachment_objects<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Attachment>, D::Error> {
    let items = Vec::<ObjectOnly<Attachment>>::deserialize(de)?;
    Ok(items.into_iter().map(|ObjectOnly(a)| a).collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub proposal_id: String,
    pub action: String,
    pub target: String,
    pub reason: String,
    pub bound_sha: String,
    pub approvers: Vec<String>,
    pub approved_at: i64,
    pub expires_at: i64,
    pub nonce: String,
    pub traceparent: String,
    pub action_type_version: String,
    #[serde(deserialize_with = "params::deserialize")]
    pub params: BTreeMap<String, ParamValue>,
    #[serde(deserialize_with = "attachment_objects")]
    pub attachments: Vec<Attachment>,
    pub card_template: i64,
    pub card_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub approval: Approval,
    pub key_id: String,
}

/// 검사 순서는 README 「승인 문서 형식 v2」의 검사 순서와 같다. 서명 확인 전에는 payload를 해석하지 않는다.
pub fn verify(
    envelope_bytes: &[u8],
    cfg: &ApprovalConfig,
    now_unix: i64,
) -> Result<Verified, ApprovalError> {
    // 1
    if envelope_bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(ApprovalError::TooLarge {
            len: envelope_bytes.len(),
        });
    }
    // 2
    let env = envelope::parse(envelope_bytes)?;
    // 3
    if env.v != 2 {
        return Err(ApprovalError::UnsupportedVersion(env.v));
    }
    // 4
    let key = cfg
        .keys
        .get(&env.key_id)
        .ok_or_else(|| ApprovalError::UnknownKey(env.key_id.clone()))?;
    // 5
    let sig = envelope::decode_sig(&env.sig)?;
    let payload = envelope::decode_payload(&env.payload)?;
    // 6
    let mut signed = Vec::with_capacity(DOMAIN.len() + payload.len());
    signed.extend_from_slice(DOMAIN);
    signed.extend_from_slice(&payload);
    key.verify_strict(&signed, &Signature::from_bytes(&sig))
        .map_err(|_| ApprovalError::BadSignature)?;
    // 7: 여기서부터 payload는 서명된 바이트다.
    let approval: Approval = json::parse(&payload).map_err(ApprovalError::MalformedPayload)?;
    // 8
    fields::check(&approval, cfg.max_ttl_secs)?;
    // 9
    if approval.approved_at > now_unix.saturating_add(cfg.clock_skew_secs) {
        return Err(ApprovalError::NotYetValid {
            approved_at: approval.approved_at,
            now: now_unix,
        });
    }
    // 10
    if now_unix >= approval.expires_at {
        return Err(ApprovalError::Expired {
            expires_at: approval.expires_at,
            now: now_unix,
        });
    }
    // 11: 중복 승인자는 8에서 이미 거부했으므로 길이가 곧 서로 다른 승인자 수다.
    if approval.approvers.len() < cfg.min_approvers {
        return Err(ApprovalError::TooFewApprovers {
            got: approval.approvers.len(),
            need: cfg.min_approvers,
        });
    }
    // 12
    let def = cfg
        .actions
        .get(&approval.action, &approval.action_type_version)
        .ok_or_else(|| ApprovalError::UnknownActionType {
            action: approval.action.clone(),
            version: approval.action_type_version.clone(),
        })?;
    // 13
    card::check(&approval, def)?;
    Ok(Verified {
        approval,
        key_id: env.key_id,
    })
}

#[cfg(test)]
mod tests;
