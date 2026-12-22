//! `guard.toml`의 `[approval]` 절. 설정 오류는 느슨한 기본값으로 바꾸지 않고 거부한다.

use std::collections::BTreeMap;

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;

use crate::approval::{ActionDefs, decode_key_bytes};

#[derive(Debug)]
pub struct GuardConfig {
    pub approval: ApprovalConfig,
}

#[derive(Debug)]
pub struct ApprovalConfig {
    pub min_approvers: usize,
    pub max_ttl_secs: i64,
    pub clock_skew_secs: i64,
    pub keys: KeyRing,
    /// 카드를 다시 만들 때 쓰는 고정 정의. `guard.toml`에는 없어 비어 있고, 비어 있으면 모든 승인이 거부된다.
    pub actions: ActionDefs,
}

#[derive(Debug)]
pub struct KeyRing(BTreeMap<String, VerifyingKey>);

impl KeyRing {
    pub fn get(&self, id: &str) -> Option<&VerifyingKey> {
        self.0.get(id)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Parse(String),
    DuplicateKeyId(String),
    BadKey { id: String, reason: &'static str },
    BadValue { field: &'static str },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(why) => write!(f, "설정을 해석하지 못했습니다: {why}"),
            Self::DuplicateKeyId(id) => write!(f, "같은 키 id가 두 번 있습니다({id})"),
            Self::BadKey { id, reason } => write!(f, "공개 키가 올바르지 않습니다({id}: {reason})"),
            Self::BadValue { field } => write!(f, "설정 값이 올바르지 않습니다({field})"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApprovalConfig {
    min_approvers: usize,
    max_ttl_secs: i64,
    clock_skew_secs: i64,
    keys: Vec<RawKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKey {
    id: String,
    public_key: String,
}

impl TryFrom<RawApprovalConfig> for ApprovalConfig {
    type Error = ConfigError;

    fn try_from(raw: RawApprovalConfig) -> Result<Self, ConfigError> {
        if raw.min_approvers == 0 {
            return Err(ConfigError::BadValue {
                field: "min_approvers",
            });
        }
        if raw.max_ttl_secs <= 0 {
            return Err(ConfigError::BadValue {
                field: "max_ttl_secs",
            });
        }
        if raw.clock_skew_secs < 0 {
            return Err(ConfigError::BadValue {
                field: "clock_skew_secs",
            });
        }
        let mut ring = BTreeMap::new();
        for k in raw.keys {
            let bytes = decode_key_bytes(&k.public_key).ok_or_else(|| ConfigError::BadKey {
                id: k.id.clone(),
                reason: "base64",
            })?;
            let bytes: [u8; 32] = bytes.try_into().map_err(|_| ConfigError::BadKey {
                id: k.id.clone(),
                reason: "length",
            })?;
            let key = VerifyingKey::from_bytes(&bytes).map_err(|_| ConfigError::BadKey {
                id: k.id.clone(),
                reason: "not_a_point",
            })?;
            if key.is_weak() {
                return Err(ConfigError::BadKey {
                    id: k.id,
                    reason: "weak",
                });
            }
            if ring.insert(k.id.clone(), key).is_some() {
                return Err(ConfigError::DuplicateKeyId(k.id));
            }
        }
        if ring.is_empty() {
            return Err(ConfigError::BadValue { field: "keys" });
        }
        Ok(ApprovalConfig {
            min_approvers: raw.min_approvers,
            max_ttl_secs: raw.max_ttl_secs,
            clock_skew_secs: raw.clock_skew_secs,
            keys: KeyRing(ring),
            actions: ActionDefs::default(),
        })
    }
}

impl GuardConfig {
    pub fn from_toml_str(s: &str) -> Result<GuardConfig, ConfigError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawGuard {
            approval: RawApprovalConfig,
        }
        let raw: RawGuard = toml::from_str(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
        Ok(GuardConfig {
            approval: raw.approval.try_into()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8032 7.1 TEST 1, TEST 2 공개 키(시험용)
    const PK1: &str = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";
    // TEST 1 공개 키에서 마지막 바이트를 뺀 31바이트
    const PK31: &str = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHUQ";
    const PK2: &str = "PUAXw-hDiVqStwqnTRt-vJyYLM8uxJaMwM1V8Sr0Zgw";

    fn toml_with(head: &str, keys: &[(&str, &str)]) -> String {
        let mut s = format!("[approval]\n{head}\n");
        for (id, pk) in keys {
            s.push_str(&format!(
                "[[approval.keys]]\nid = \"{id}\"\npublic_key = \"{pk}\"\n"
            ));
        }
        s
    }

    const HEAD: &str = "min_approvers = 1\nmax_ttl_secs = 86400\nclock_skew_secs = 60";

    #[test]
    fn 정상_키_2개() {
        let cfg = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", PK1), ("b", PK2)])).unwrap();
        assert_eq!(cfg.approval.keys.len(), 2);
        assert!(cfg.approval.keys.get("a").is_some());
        assert!(cfg.approval.keys.get("c").is_none());
        assert_eq!(cfg.approval.min_approvers, 1);
    }

    #[test]
    fn 같은_id_두_번() {
        let r = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", PK1), ("a", PK2)]));
        assert_eq!(r.unwrap_err(), ConfigError::DuplicateKeyId("a".into()));
    }

    #[test]
    fn 키_31바이트() {
        let r = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", PK31)]));
        assert_eq!(
            r.unwrap_err(),
            ConfigError::BadKey {
                id: "a".into(),
                reason: "length"
            }
        );
    }

    #[test]
    fn 약한_키() {
        // 항등원 점(0100…00)
        let identity = "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let r = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", identity)]));
        assert_eq!(
            r.unwrap_err(),
            ConfigError::BadKey {
                id: "a".into(),
                reason: "weak"
            }
        );
    }

    #[test]
    fn 키_base64_깨짐() {
        let r = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", "!!")]));
        assert_eq!(
            r.unwrap_err(),
            ConfigError::BadKey {
                id: "a".into(),
                reason: "base64"
            }
        );
    }

    #[test]
    fn 모르는_필드() {
        let head = format!("{HEAD}\nextra = 1");
        let r = GuardConfig::from_toml_str(&toml_with(&head, &[("a", PK1)]));
        assert!(matches!(r.unwrap_err(), ConfigError::Parse(_)));
    }

    #[test]
    fn min_approvers_0() {
        let head = "min_approvers = 0\nmax_ttl_secs = 86400\nclock_skew_secs = 60";
        let r = GuardConfig::from_toml_str(&toml_with(head, &[("a", PK1)]));
        assert_eq!(
            r.unwrap_err(),
            ConfigError::BadValue {
                field: "min_approvers"
            }
        );
    }

    #[test]
    fn max_ttl_secs_0() {
        let head = "min_approvers = 1\nmax_ttl_secs = 0\nclock_skew_secs = 60";
        let r = GuardConfig::from_toml_str(&toml_with(head, &[("a", PK1)]));
        assert_eq!(
            r.unwrap_err(),
            ConfigError::BadValue {
                field: "max_ttl_secs"
            }
        );
    }

    #[test]
    fn 키_없음() {
        let r = GuardConfig::from_toml_str(&toml_with(HEAD, &[]));
        assert!(matches!(r.unwrap_err(), ConfigError::Parse(_)));
    }

    #[test]
    fn approval_절_없음() {
        assert!(matches!(
            GuardConfig::from_toml_str("").unwrap_err(),
            ConfigError::Parse(_)
        ));
    }
}
