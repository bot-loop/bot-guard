//! 통합 테스트 공용 도우미. 키는 RFC 8032 7.1 TEST 1 공개 시험 키이며 실제 키가 아니다.
#![allow(dead_code)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::DOMAIN;
use bot_guard::config::{ApprovalConfig, GuardConfig};
use ed25519_dalek::{Signer, SigningKey};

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
    GuardConfig::from_toml_str(&toml).unwrap().approval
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
