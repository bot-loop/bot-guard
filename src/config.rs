//! `guard.toml`의 `[approval]`과 `[exec]` 절. 설정 오류는 느슨한 기본값으로 바꾸지 않고 거부한다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;

use crate::actions::ActionTypes;
use crate::approval::{ActionDefs, decode_key_bytes, has_control};
use crate::exec::handlers::github::{is_branch, is_login, is_path, is_repo};
use crate::proxy::config::is_base_url;

#[derive(Debug)]
pub struct GuardConfig {
    pub approval: ApprovalConfig,
    /// `[exec]` 절. 없으면 실행기를 띄울 수 없다.
    pub exec: Option<ExecConfig>,
}

#[derive(Debug)]
pub struct ApprovalConfig {
    pub min_approvers: usize,
    pub max_ttl_secs: i64,
    pub clock_skew_secs: i64,
    pub keys: KeyRing,
    /// 카드를 다시 만들 때 쓰는 고정 정의. `guard.toml`이 아니라 `defs/actions.json`에서 채운다.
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

/// 실행을 허용하는 액션과 그 액션이 참조하는 목록.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecConfig {
    pub allow: Vec<AllowEntry>,
    pub lists: Lists,
    /// 없으면 GitHub 핸들러를 만들지 않는다.
    pub github: Option<GithubConfig>,
    pub open_pr: Vec<OpenPrEntry>,
    /// 없으면 음소거 핸들러를 만들지 않는다.
    pub alertmanager: Option<AlertmanagerConfig>,
    /// 이 값이나 `github`가 없으면 승격 핸들러를 만들지 않는다.
    pub promote: Option<PromoteConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GithubConfig {
    pub base_url: String,
    /// 토큰의 계정. 되읽을 때 작성자와 비교한다.
    pub login: String,
    pub token_file: PathBuf,
}

impl GithubConfig {
    fn check(&self) -> Result<(), ConfigError> {
        let field = if !is_base_url(&self.base_url) {
            "exec.github.base_url"
        } else if !is_login(&self.login) {
            "exec.github.login"
        } else if !self.token_file.is_absolute() {
            "exec.github.token_file"
        } else {
            return Ok(());
        };
        Err(ConfigError::BadValue { field })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertmanagerConfig {
    pub base_url: String,
    pub auth: AlertmanagerAuth,
    /// `auth`가 `token_file`일 때만 있다.
    pub token_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertmanagerAuth {
    None,
    TokenFile,
}

impl AlertmanagerConfig {
    fn check(&self) -> Result<(), ConfigError> {
        // `is_base_url`이 받는 http 주소는 127.0.0.1뿐이다
        let loopback = self.base_url.starts_with("http://");
        let token_ok = match (self.auth, &self.token_file) {
            (AlertmanagerAuth::None, None) => true,
            (AlertmanagerAuth::TokenFile, Some(file)) => file.is_absolute(),
            _ => false,
        };
        let field = if !is_base_url(&self.base_url) {
            "exec.alertmanager.base_url"
        } else if self.auth == AlertmanagerAuth::None && !loopback {
            "exec.alertmanager.auth"
        } else if !token_ok {
            "exec.alertmanager.token_file"
        } else {
            return Ok(());
        };
        Err(ConfigError::BadValue { field })
    }
}

/// PR을 열 수 있는 저장소와 기준 브랜치, 그 안에서 바꿀 수 있는 경로.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenPrEntry {
    pub repo: String,
    pub base: String,
    /// `/`로 끝나면 그 아래 전부, 아니면 파일 하나.
    pub paths: Vec<String>,
}

impl OpenPrEntry {
    fn check(&self) -> Result<(), ConfigError> {
        let paths_ok = (1..=64).contains(&self.paths.len())
            && self
                .paths
                .iter()
                .all(|p| p.len() <= 255 && is_path(p.strip_suffix('/').unwrap_or(p)));
        let field = if !is_repo(&self.repo) {
            "exec.open_pr.repo"
        } else if !is_branch(&self.base) {
            "exec.open_pr.base"
        } else if !paths_ok {
            "exec.open_pr.paths"
        } else {
            return Ok(());
        };
        Err(ConfigError::BadValue { field })
    }
}

/// 승격이 커밋하는 설정 저장소와 그 안에서 고칠 수 있는 줄.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteConfig {
    pub repo: String,
    pub branch: String,
    pub files: Vec<PromoteFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteFile {
    pub service: String,
    pub env: String,
    pub path: String,
    /// 고치는 줄에서 소문자 16진 64자 앞의 전부.
    pub line_prefix: String,
}

impl PromoteFile {
    fn check(&self) -> Result<(), ConfigError> {
        // 서비스와 환경은 커밋 메시지의 첫 줄에 들어간다
        let line_ok = |s: &str, max| (1..=max).contains(&s.len()) && !has_control(s);
        let field = if !line_ok(&self.service, 1024) {
            "exec.promote.files.service"
        } else if !line_ok(&self.env, 1024) {
            "exec.promote.files.env"
        } else if !is_path(&self.path) {
            "exec.promote.files.path"
        } else if !line_ok(&self.line_prefix, 200) {
            "exec.promote.files.line_prefix"
        } else {
            return Ok(());
        };
        Err(ConfigError::BadValue { field })
    }
}

impl PromoteConfig {
    fn check(&self) -> Result<(), ConfigError> {
        let field = if !is_repo(&self.repo) {
            Some("exec.promote.repo")
        } else if !is_branch(&self.branch) {
            Some("exec.promote.branch")
        } else if !(1..=256).contains(&self.files.len()) {
            Some("exec.promote.files")
        } else {
            None
        };
        if let Some(field) = field {
            return Err(ConfigError::BadValue { field });
        }
        let mut seen = BTreeSet::new();
        for file in &self.files {
            file.check()?;
            if !seen.insert((&file.service, &file.env)) {
                return Err(ConfigError::BadExec {
                    entry: format!("promote {} {}", file.service, file.env),
                    reason: "duplicate",
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowEntry {
    pub action: String,
    pub version: String,
    /// 전체 일치, 또는 맨 끝의 `*` 하나로 앞부분 일치.
    pub targets: Vec<String>,
    pub approvals: usize,
}

impl AllowEntry {
    /// 오류에 적는 이름.
    pub(crate) fn label(&self) -> String {
        format!("{}@{}", self.action, self.version)
    }
}

/// 정의의 `config.<이름>`이 가리키는 값. 이름이 없는 것과 값이 빈 것은 다르다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lists {
    pub strings: BTreeMap<String, Vec<String>>,
    pub windows: BTreeMap<String, Vec<Window>>,
}

/// `[start, end)`, Unix 초.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Parse(String),
    DuplicateKeyId(String),
    BadKey { id: String, reason: &'static str },
    BadValue { field: &'static str },
    BadExec { entry: String, reason: &'static str },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(why) => write!(f, "설정을 해석하지 못했습니다: {why}"),
            Self::DuplicateKeyId(id) => write!(f, "같은 키 id가 두 번 있습니다({id})"),
            Self::BadKey { id, reason } => write!(f, "공개 키가 올바르지 않습니다({id}: {reason})"),
            Self::BadValue { field } => write!(f, "설정 값이 올바르지 않습니다({field})"),
            Self::BadExec { entry, reason } => {
                write!(f, "실행기 설정이 올바르지 않습니다({entry}: {reason})")
            }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExec {
    #[serde(default)]
    allow: Vec<AllowEntry>,
    #[serde(default)]
    lists: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    windows: BTreeMap<String, Vec<RawWindow>>,
    github: Option<GithubConfig>,
    #[serde(default)]
    open_pr: Vec<OpenPrEntry>,
    alertmanager: Option<AlertmanagerConfig>,
    promote: Option<PromoteConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    start: toml::value::Datetime,
    end: toml::value::Datetime,
}

impl RawWindow {
    /// 시간대가 없거나 순서가 뒤집혔으면 None.
    fn read(&self) -> Option<Window> {
        let time = |t: &toml::value::Datetime| t.to_string().parse::<jiff::Timestamp>().ok();
        let (start, end) = (time(&self.start)?, time(&self.end)?);
        // 초 아래는 금지 시간이 넓어지는 쪽으로 맞춘다.
        let part = i64::from(end.subsec_nanosecond() > 0);
        (start < end).then_some(Window {
            start: start.as_second(),
            end: end.as_second() + part,
        })
    }
}

/// 문자열 목록의 공통 규칙: 요소는 1~1024바이트.
fn lengths_ok(items: &[String]) -> bool {
    items.iter().all(|s| (1..=1024).contains(&s.len()))
}

impl TryFrom<RawExec> for ExecConfig {
    type Error = ConfigError;

    /// 정의가 필요한 검사는 `exec::Allowlist::new`가 한다.
    fn try_from(raw: RawExec) -> Result<Self, ConfigError> {
        let bad = |entry: String, reason| ConfigError::BadExec { entry, reason };
        if raw.allow.len() > 64 {
            return Err(ConfigError::BadValue {
                field: "exec.allow",
            });
        }
        for (i, e) in raw.allow.iter().enumerate() {
            if raw.allow[..i]
                .iter()
                .any(|p| p.action == e.action && p.version == e.version)
            {
                return Err(bad(e.label(), "duplicate"));
            }
            let stars_ok = e
                .targets
                .iter()
                .all(|t| !t.strip_suffix('*').unwrap_or(t).contains('*'));
            if !(1..=64).contains(&e.targets.len()) || !lengths_ok(&e.targets) || !stars_ok {
                return Err(bad(e.label(), "targets"));
            }
            if e.approvals > 16 {
                return Err(ConfigError::BadValue {
                    field: "exec.allow.approvals",
                });
            }
        }
        for (name, items) in &raw.lists {
            let unique = items.iter().collect::<BTreeSet<_>>().len() == items.len();
            if items.len() > 1024 || !lengths_ok(items) || !unique {
                return Err(bad(name.clone(), "list_value"));
            }
        }
        let mut windows = BTreeMap::new();
        for (name, items) in raw.windows {
            let read = items.iter().map(RawWindow::read).collect::<Option<_>>();
            let read = read.ok_or_else(|| bad(name.clone(), "window"))?;
            windows.insert(name, read);
        }
        if let Some(github) = &raw.github {
            github.check()?;
        }
        if raw.open_pr.len() > 64 {
            return Err(ConfigError::BadValue {
                field: "exec.open_pr",
            });
        }
        for (i, e) in raw.open_pr.iter().enumerate() {
            e.check()?;
            if raw.open_pr[..i]
                .iter()
                .any(|p| p.repo == e.repo && p.base == e.base)
            {
                return Err(bad(format!("open_pr {} {}", e.repo, e.base), "duplicate"));
            }
        }
        if let Some(alertmanager) = &raw.alertmanager {
            alertmanager.check()?;
        }
        if let Some(promote) = &raw.promote {
            promote.check()?;
        }
        Ok(ExecConfig {
            allow: raw.allow,
            lists: Lists {
                strings: raw.lists,
                windows,
            },
            github: raw.github,
            open_pr: raw.open_pr,
            alertmanager: raw.alertmanager,
            promote: raw.promote,
        })
    }
}

/// 실행 파일에 넣은 정의에서 카드 대조용 정의를 만든다.
fn pinned_card_defs() -> Result<ActionDefs, ConfigError> {
    let bad = |entry| ConfigError::BadExec {
        entry,
        reason: "definitions",
    };
    ActionTypes::pinned()
        .map_err(|e| bad(e.to_string()))?
        .card_defs()
        .map_err(|e| bad(e.to_string()))
}

impl GuardConfig {
    pub fn from_toml_str(s: &str) -> Result<GuardConfig, ConfigError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawGuard {
            approval: RawApprovalConfig,
            exec: Option<RawExec>,
        }
        let raw: RawGuard = toml::from_str(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let mut approval: ApprovalConfig = raw.approval.try_into()?;
        approval.actions = pinned_card_defs()?;
        Ok(GuardConfig {
            approval,
            exec: raw.exec.map(ExecConfig::try_from).transpose()?,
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

    fn exec(toml: &str) -> Result<ExecConfig, ConfigError> {
        let toml = format!("{}\n{toml}", toml_with(HEAD, &[("a", PK1)]));
        GuardConfig::from_toml_str(&toml).map(|cfg| cfg.exec.expect("[exec] 절이 있음"))
    }

    fn allow(version: &str, targets: &str, approvals: usize) -> String {
        format!(
            "[[exec.allow]]\naction = \"create_issue\"\nversion = \"{version}\"\ntargets = {targets}\napprovals = {approvals}\n"
        )
    }

    fn bad(entry: &str, reason: &'static str) -> ConfigError {
        ConfigError::BadExec {
            entry: entry.into(),
            reason,
        }
    }

    #[test]
    fn exec_section_is_optional_and_definitions_are_pinned() {
        let cfg = GuardConfig::from_toml_str(&toml_with(HEAD, &[("a", PK1)])).unwrap();
        assert_eq!(cfg.exec, None);
        let actions = cfg.approval.actions;
        assert!(actions.get("create_issue", "6aa4853a8d67f1db").is_some());
        assert!(actions.get("create_issue", "0123456789abcdef").is_none());
        // 빈 절은 아무 액션도 허용하지 않는다.
        assert_eq!(exec("[exec]").unwrap().allow, []);
    }

    #[test]
    fn allow_entry_table() {
        let many = |n: usize| {
            let items: Vec<_> = (0..n).map(|i| format!("\"t{i}\"")).collect();
            format!("[{}]", items.join(","))
        };
        let long = |n: usize| format!("[\"{}\"]", "t".repeat(n));
        for targets in ["[\"a/b\"]", "[\"a/*\"]", "[\"*\"]", &many(64), &long(1024)] {
            assert!(exec(&allow("v", targets, 16)).is_ok(), "{targets}");
        }
        for targets in [
            "[]",
            "[\"\"]",
            "[\"a*b\"]",
            "[\"*/b\"]",
            "[\"a/**\"]",
            &many(65),
            &long(1025),
        ] {
            let err = exec(&allow("v", targets, 1)).unwrap_err();
            assert_eq!(err, bad("create_issue@v", "targets"), "{targets}");
        }
        assert_eq!(
            exec(&allow("v", "[\"a\"]", 17)).unwrap_err(),
            ConfigError::BadValue {
                field: "exec.allow.approvals"
            }
        );
        let twice = allow("v", "[\"a\"]", 1) + &allow("v", "[\"b\"]", 2);
        assert_eq!(
            exec(&twice).unwrap_err(),
            bad("create_issue@v", "duplicate")
        );
        let versions = |n: usize| -> String {
            (0..n)
                .map(|i| allow(&format!("v{i}"), "[\"a\"]", 1))
                .collect()
        };
        assert_eq!(exec(&versions(64)).unwrap().allow.len(), 64);
        assert_eq!(
            exec(&versions(65)).unwrap_err(),
            ConfigError::BadValue {
                field: "exec.allow"
            }
        );
    }

    #[test]
    fn exec_unknown_keys_are_refused() {
        for toml in [
            "[exec]\nextra = 1".to_owned(),
            allow("v", "[\"a\"]", 1) + "handler = \"create_issue\"\n",
            "[[exec.windows.w]]\nstart = 2027-01-01T00:00:00Z\nend = 2027-01-02T00:00:00Z\nnote = 1"
                .to_owned(),
        ] {
            let err = exec(&toml).unwrap_err();
            assert!(matches!(err, ConfigError::Parse(_)), "{toml}: {err:?}");
        }
    }

    #[test]
    fn list_table() {
        let many = |n: usize| {
            let items: Vec<_> = (0..n).map(|i| format!("\"t{i}\"")).collect();
            format!("[{}]", items.join(","))
        };
        let long = |n: usize| format!("[\"{}\"]", "t".repeat(n));
        for (list, ok) in [
            ("[]", true),
            ("[\"a\", \"b\"]", true),
            ("[\"a\", \"a\"]", false),
            ("[\"\"]", false),
            (&long(1024), true),
            (&long(1025), false),
            (&many(1024), true),
            (&many(1025), false),
        ] {
            match exec(&format!("[exec.lists]\nx = {list}")) {
                Ok(cfg) => assert!(ok && cfg.lists.strings.contains_key("x"), "{list}"),
                Err(e) => assert!(!ok && e == bad("x", "list_value"), "{list}: {e:?}"),
            }
        }
    }

    #[test]
    fn window_table() {
        let window = |start: &str, end: &str| {
            exec(&format!("[[exec.windows.w]]\nstart = {start}\nend = {end}"))
                .map(|cfg| cfg.lists.windows["w"].clone())
        };
        let utc = window("2027-01-15T08:00:00Z", "2027-01-15T08:00:10Z").unwrap();
        let want = Window {
            start: 1_800_000_000,
            end: 1_800_000_010,
        };
        assert_eq!(utc, [want]);
        let offset = window("2027-01-15T17:00:00+09:00", "2027-01-15T08:00:10Z").unwrap();
        assert_eq!(offset, [want]);
        // 초 아래는 금지 시간을 넓힌다.
        let fraction = window("2027-01-15T08:00:00.9Z", "2027-01-15T08:00:09.1Z").unwrap();
        assert_eq!(fraction, [want]);
        for (start, end) in [
            ("2027-01-15T08:00:00Z", "2027-01-15T08:00:00Z"),
            ("2027-01-15T08:00:01Z", "2027-01-15T08:00:00Z"),
            ("2027-01-15T08:00:00", "2027-01-16T08:00:00Z"),
            ("2027-01-15", "2027-01-16T08:00:00Z"),
            ("2027-01-15T08:00:00Z", "08:00:00"),
        ] {
            assert_eq!(
                window(start, end).unwrap_err(),
                bad("w", "window"),
                "{start}"
            );
        }
        let none = exec("[exec.windows]\nw = []").unwrap();
        assert_eq!(none.lists.windows["w"], []);
    }

    #[test]
    fn github_table() {
        let github = |key: &str, value: &str| {
            let mut toml = String::from("[exec.github]\n");
            for (name, good) in [
                ("base_url", "https://api.github.com"),
                ("login", "example-bot"),
                ("token_file", "/run/token"),
            ] {
                let value = if name == key { value } else { good };
                toml.push_str(&format!("{name} = {value:?}\n"));
            }
            exec(&toml)
        };
        let cfg = github("login", "example-bot[bot]").unwrap().github.unwrap();
        assert_eq!(cfg.login, "example-bot[bot]");
        assert_eq!(cfg.token_file, PathBuf::from("/run/token"));
        assert!(github("base_url", "http://127.0.0.1:20800").is_ok());
        for (key, value, field) in [
            ("base_url", "http://api.example.com", "exec.github.base_url"),
            (
                "base_url",
                "https://api.example.com/x",
                "exec.github.base_url",
            ),
            ("login", "a b", "exec.github.login"),
            ("token_file", "token", "exec.github.token_file"),
        ] {
            let err = github(key, value).unwrap_err();
            assert_eq!(err, ConfigError::BadValue { field }, "{value}");
        }
        for toml in [
            "[exec.github]\nbase_url = \"https://api.github.com\"\nlogin = \"a\"",
            "[exec.github]\nbase_url = \"https://api.github.com\"\nlogin = \"a\"\ntoken_file = \"/t\"\ntoken = \"x\"",
        ] {
            assert!(matches!(exec(toml), Err(ConfigError::Parse(_))), "{toml}");
        }
    }

    fn alertmanager(base_url: &str, rest: &str) -> Result<AlertmanagerConfig, ConfigError> {
        let toml = format!("[exec.alertmanager]\nbase_url = {base_url:?}\n{rest}");
        exec(&toml).map(|cfg| cfg.alertmanager.unwrap())
    }

    #[test]
    fn alertmanager_table() {
        const URL: &str = "https://alerts.example.com";
        const TOKEN: &str = "auth = \"token_file\"\ntoken_file = \"/run/token\"";
        for url in [URL, "http://127.0.0.1:20900"] {
            let cfg = alertmanager(url, TOKEN).unwrap();
            assert_eq!(cfg.token_file, Some(PathBuf::from("/run/token")));
        }
        for (url, rest, field) in [
            (
                "http://alerts.example.com",
                TOKEN,
                "exec.alertmanager.base_url",
            ),
            (
                "https://alerts.example.com/x",
                TOKEN,
                "exec.alertmanager.base_url",
            ),
            (URL, "auth = \"token_file\"", "exec.alertmanager.token_file"),
            (
                URL,
                "auth = \"token_file\"\ntoken_file = \"token\"",
                "exec.alertmanager.token_file",
            ),
        ] {
            let err = alertmanager(url, rest).unwrap_err();
            assert_eq!(err, ConfigError::BadValue { field }, "{url} {rest}");
        }
        for rest in [
            "token_file = \"/run/token\"",
            "auth = \"basic\"",
            "auth = \"token_file\"\ntoken_file = \"/run/token\"\ntoken = \"x\"",
        ] {
            let err = alertmanager(URL, rest).unwrap_err();
            assert!(matches!(err, ConfigError::Parse(_)), "{rest}: {err:?}");
        }
    }

    #[test]
    fn alertmanager_without_auth_is_loopback_only() {
        const NONE: &str = "auth = \"none\"";
        let cfg = alertmanager("http://127.0.0.1:20900", NONE).unwrap();
        assert_eq!(cfg.token_file, None);
        for url in ["https://alerts.example.com", "https://127.0.0.1:20900"] {
            let field = "exec.alertmanager.auth";
            let err = alertmanager(url, NONE).unwrap_err();
            assert_eq!(err, ConfigError::BadValue { field }, "{url}");
        }
        let with_token = format!("{NONE}\ntoken_file = \"/run/token\"");
        let field = "exec.alertmanager.token_file";
        let err = alertmanager("http://127.0.0.1:20900", &with_token).unwrap_err();
        assert_eq!(err, ConfigError::BadValue { field });
    }

    #[test]
    fn open_pr_table() {
        let entry = |repo: &str, base: &str, paths: &[&str]| {
            format!("[[exec.open_pr]]\nrepo = {repo:?}\nbase = {base:?}\npaths = {paths:?}\n")
        };
        let good = entry("example-org/a", "main", &["docs/", "README.md"]);
        assert_eq!(exec(&good).unwrap().open_pr.len(), 1);
        let other_base = entry("example-org/a", "release/1", &["docs/"]);
        assert_eq!(
            exec(&(good.clone() + &other_base)).unwrap().open_pr.len(),
            2
        );
        assert_eq!(
            exec(&(good.clone() + &good)).unwrap_err(),
            bad("open_pr example-org/a main", "duplicate")
        );
        let many = vec!["docs/"; 65];
        for (repo, base, paths, field) in [
            ("example-org", "main", &["docs/"][..], "exec.open_pr.repo"),
            ("example-org/a", "a//b", &["docs/"], "exec.open_pr.base"),
            ("example-org/a", "main", &[], "exec.open_pr.paths"),
            ("example-org/a", "main", &many, "exec.open_pr.paths"),
            ("example-org/a", "main", &["/"], "exec.open_pr.paths"),
            ("example-org/a", "main", &[""], "exec.open_pr.paths"),
            ("example-org/a", "main", &["docs//"], "exec.open_pr.paths"),
            ("example-org/a", "main", &["*"], "exec.open_pr.paths"),
            ("example-org/a", "main", &[".github/"], "exec.open_pr.paths"),
            (
                "example-org/a",
                "main",
                &["docs/CODEOWNERS"],
                "exec.open_pr.paths",
            ),
        ] {
            let err = exec(&entry(repo, base, paths)).unwrap_err();
            assert_eq!(
                err,
                ConfigError::BadValue { field },
                "{repo} {base} {paths:?}"
            );
        }
        let count = |n: usize| -> String {
            (0..n)
                .map(|i| entry("example-org/a", &format!("b{i}"), &["docs/"]))
                .collect()
        };
        assert_eq!(exec(&count(64)).unwrap().open_pr.len(), 64);
        assert_eq!(
            exec(&count(65)).unwrap_err(),
            ConfigError::BadValue {
                field: "exec.open_pr"
            }
        );
    }

    #[test]
    fn promote_table() {
        let file = |key: &str, value: &str| {
            let mut toml = String::from("[[exec.promote.files]]\n");
            for (name, good) in [
                ("service", "service:checkout"),
                ("env", "prod"),
                ("path", "apps/checkout/prod/kustomization.yaml"),
                ("line_prefix", "    digest: sha256:"),
            ] {
                // JSON 문자열은 TOML 문자열로도 읽힌다
                let value = serde_json::json!(if name == key { value } else { good });
                toml.push_str(&format!("{name} = {value}\n"));
            }
            toml
        };
        let promote = |repo: &str, branch: &str, files: &str| {
            let head = format!("[exec.promote]\nrepo = {repo:?}\nbranch = {branch:?}\n");
            exec(&(head + files)).map(|cfg| cfg.promote.unwrap())
        };
        let files = |files: &str| promote("example-org/example-config", "main", files);

        let one = file("", "");
        let staging = file("env", "staging");
        let cfg = files(&(one.clone() + &staging)).unwrap();
        assert_eq!(cfg.files.len(), 2);
        assert_eq!(cfg.files[0].line_prefix, "    digest: sha256:");
        assert_eq!(
            files(&(one.clone() + &staging + &one)).unwrap_err(),
            bad("promote service:checkout prod", "duplicate")
        );
        assert!(files(&file("line_prefix", &"a".repeat(200))).is_ok());

        let long = "a".repeat(201);
        for (key, value, field) in [
            ("service", "", "exec.promote.files.service"),
            ("service", "a\nb", "exec.promote.files.service"),
            ("env", "", "exec.promote.files.env"),
            ("env", "prod\n", "exec.promote.files.env"),
            ("path", "", "exec.promote.files.path"),
            ("path", "/apps/a.yaml", "exec.promote.files.path"),
            ("path", "apps/../a.yaml", "exec.promote.files.path"),
            ("path", ".github/a.yml", "exec.promote.files.path"),
            ("line_prefix", "", "exec.promote.files.line_prefix"),
            ("line_prefix", "a\n", "exec.promote.files.line_prefix"),
            ("line_prefix", &long, "exec.promote.files.line_prefix"),
        ] {
            let err = files(&file(key, value)).unwrap_err();
            assert_eq!(err, ConfigError::BadValue { field }, "{key} {value:?}");
        }
        for (repo, branch, field) in [
            ("example-org", "main", "exec.promote.repo"),
            ("example-org/a", "a//b", "exec.promote.branch"),
        ] {
            let err = promote(repo, branch, &one).unwrap_err();
            assert_eq!(err, ConfigError::BadValue { field });
        }

        let count = |n: usize| -> String {
            (0..n)
                .map(|i| file("service", &format!("service:{i}")))
                .collect()
        };
        assert_eq!(files(&count(256)).unwrap().files.len(), 256);
        for wrong in [count(257), "files = []".into()] {
            let field = "exec.promote.files";
            assert_eq!(files(&wrong).unwrap_err(), ConfigError::BadValue { field });
        }
        for wrong in [String::new(), one + "mode = \"100755\"\n"] {
            let err = files(&wrong).unwrap_err();
            assert!(matches!(err, ConfigError::Parse(_)), "{wrong}: {err:?}");
        }
    }
}
