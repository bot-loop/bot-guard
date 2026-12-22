//! 통합 테스트 공용 도우미. 키는 RFC 8032 7.1 TEST 1 공개 시험 키이며 실제 키가 아니다.
#![allow(dead_code)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::{ActionDef, ActionDefs, CARD_DOMAIN, DOMAIN, ParamDef};
use bot_guard::config::{ApprovalConfig, GuardConfig};
use ed25519_dalek::{Signer, SigningKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// 공유 벡터. 정의(`defs`)는 모든 벡터가 함께 쓴다.
pub const VECTORS: &str = include_str!("../../testdata/approval/v2/vectors.json");

#[derive(Deserialize)]
struct DefsFile {
    defs: Vec<FileDef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDef {
    action: String,
    version: String,
    description: String,
    risk: String,
    revert_kind: String,
    revert_action: String,
    params: Vec<FileParam>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileParam {
    name: String,
    #[serde(rename = "type")]
    kind: String,
}

pub fn vector_defs() -> ActionDefs {
    let file: DefsFile = serde_json::from_str(VECTORS).unwrap();
    let defs = file
        .defs
        .into_iter()
        .map(|d| ActionDef {
            action: d.action,
            version: d.version,
            description: d.description,
            risk: d.risk,
            revert_kind: d.revert_kind,
            revert_action: d.revert_action,
            params: d
                .params
                .into_iter()
                .map(|p| ParamDef {
                    name: p.name,
                    kind: p.kind,
                })
                .collect(),
        })
        .collect();
    ActionDefs::new(defs).unwrap()
}

pub fn card_sha256(canonical: &[u8]) -> String {
    Sha256::new()
        .chain_update(CARD_DOMAIN)
        .chain_update(canonical)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub const KEY_ID: &str = "bot-approval-test";
const SK1: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";

pub fn signing_key() -> SigningKey {
    let mut b = [0u8; 32];
    for (i, x) in b.iter_mut().enumerate() {
        *x = u8::from_str_radix(&SK1[2 * i..2 * i + 2], 16).unwrap();
    }
    SigningKey::from_bytes(&b)
}

pub fn cfg(min_approvers: usize) -> ApprovalConfig {
    let pk = B64.encode(signing_key().verifying_key().to_bytes());
    let toml = format!(
        "[approval]\nmin_approvers = {min_approvers}\nmax_ttl_secs = 86400\nclock_skew_secs = 60\n\n\
         [[approval.keys]]\nid = \"{KEY_ID}\"\npublic_key = \"{pk}\"\n"
    );
    let mut cfg = GuardConfig::from_toml_str(&toml).unwrap().approval;
    cfg.actions = vector_defs();
    cfg
}

pub fn sign_bytes(payload: &[u8]) -> Vec<u8> {
    let mut m = DOMAIN.to_vec();
    m.extend_from_slice(payload);
    signing_key().sign(&m).to_bytes().to_vec()
}

/// payload 바이트에 서명한 봉투 바이트.
pub fn sign(payload: &[u8]) -> Vec<u8> {
    format!(
        r#"{{"v":2,"key_id":"{KEY_ID}","payload":"{}","sig":"{}"}}"#,
        B64.encode(payload),
        B64.encode(sign_bytes(payload))
    )
    .into_bytes()
}
