//! 실행기 통합 테스트 도우미. 시험용 핸들러는 호출과 되읽기를 파일에 적어 프로세스가 죽어도 남긴다.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use bot_guard::approval::{ActionDefs, Approval, card_canonical};
use bot_guard::config::{ApprovalConfig, GuardConfig};
use bot_guard::exec::handlers::{ExecuteError, Handler, Observation, Resolver};
use bot_guard::exec::{AttachmentSource, Attachments, Executor, Notifier, Row, create_store};
use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};

use crate::common;

pub const STORE_CREATED: i64 = 1_800_000_000;
pub const APPROVED_AT: i64 = STORE_CREATED + 100;
pub const EXPIRES_AT: i64 = APPROVED_AT + 3600;
pub const NOW: i64 = APPROVED_AT + 10;
pub const SETTLE: i64 = 30;

/// 승인 문서 형식이 바뀌면 여기만 고친다.
fn payload(proposal_id: &str, nonce: char, approved_at: i64) -> String {
    let nonce = nonce.to_string().repeat(32);
    let zero = "0".repeat(64);
    let unsealed = format!(
        r#"{{"proposal_id":"{proposal_id}","action":"create_issue","target":"bot-loop/bot-guard","reason":"test","bound_sha":"","approvers":["alice"],"approved_at":{approved_at},"expires_at":{EXPIRES_AT},"nonce":"{nonce}","traceparent":"","action_type_version":"0123456789abcdef","params":{{}},"attachments":[],"card_template":1,"card_sha256":"{zero}"}}"#
    );
    let approval: Approval = serde_json::from_str(&unsealed).unwrap();
    let defs = common::vector_defs();
    let def = defs
        .get(&approval.action, &approval.action_type_version)
        .unwrap();
    let hash = common::card_sha256(&card_canonical(&approval, def).unwrap());
    unsealed.replace(&zero, &hash)
}

pub fn envelope(proposal_id: &str, nonce: char) -> Vec<u8> {
    envelope_approved_at(proposal_id, nonce, APPROVED_AT)
}

pub fn envelope_approved_at(proposal_id: &str, nonce: char, approved_at: i64) -> Vec<u8> {
    common::sign(payload(proposal_id, nonce, approved_at).as_bytes())
}

/// 정의에 맞는 카드 해시를 채우고 서명한 봉투. `payload`의 `card_sha256`은 덮어쓴다.
pub fn sealed(defs: &ActionDefs, mut payload: serde_json::Value) -> Vec<u8> {
    payload["card_sha256"] = "0".repeat(64).into();
    let approval: Approval = serde_json::from_value(payload.clone()).unwrap();
    let def = defs
        .get(&approval.action, &approval.action_type_version)
        .unwrap();
    payload["card_sha256"] = common::card_sha256(&card_canonical(&approval, def).unwrap()).into();
    common::sign(payload.to_string().as_bytes())
}

/// 승인 문서의 `attachments` 값. 해시와 크기는 내용에서 계산한다.
pub fn declared(files: &[(&str, &[u8])]) -> serde_json::Value {
    files
        .iter()
        .map(|(name, bytes)| {
            let hash: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            serde_json::json!({ "name": name, "sha256": hash, "size": bytes.len() })
        })
        .collect()
}

/// `files`를 첨부로 적은 봉투. 나머지 값은 `envelope("p-1", 'a')`와 같다.
pub fn envelope_with(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut payload: serde_json::Value =
        serde_json::from_str(&payload("p-1", 'a', APPROVED_AT)).unwrap();
    payload["attachments"] = declared(files);
    sealed(&common::vector_defs(), payload)
}

/// 메모리에 있는 첨부. 이름마다 여는 차례대로 다른 내용을 줄 수 있고 마지막 내용은 되풀이한다.
#[derive(Default)]
pub struct Files {
    items: Vec<(&'static str, Vec<&'static [u8]>)>,
    pub opened: Mutex<Vec<String>>,
}

impl Files {
    pub fn new(items: &[(&'static str, &[&'static [u8]])]) -> Files {
        Files {
            items: items.iter().map(|(n, c)| (*n, c.to_vec())).collect(),
            opened: Mutex::default(),
        }
    }
}

impl AttachmentSource for Files {
    fn names(&self) -> Vec<String> {
        self.items.iter().map(|(n, _)| (*n).to_owned()).collect()
    }

    fn open(&self, name: &str) -> std::io::Result<Box<dyn Read + '_>> {
        let mut opened = self.opened.lock().unwrap();
        let turn = opened.iter().filter(|n| *n == name).count();
        opened.push(name.to_owned());
        let (_, contents) = self.items.iter().find(|(n, _)| *n == name).unwrap();
        Ok(Box::new(contents[turn.min(contents.len() - 1)]))
    }
}

pub fn nonce(c: char) -> String {
    c.to_string().repeat(32)
}

/// 시험 키를 지우고 다른 키만 남긴 설정.
pub fn revoked_cfg() -> ApprovalConfig {
    let pk = B64.encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
    let toml = format!(
        "[approval]\nmin_approvers = 1\nmax_ttl_secs = 86400\nclock_skew_secs = 60\n\n\
         [[approval.keys]]\nid = \"other\"\npublic_key = \"{pk}\"\n"
    );
    GuardConfig::from_toml_str(&toml).unwrap().approval
}

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("bot-guard-exec-{}-{n}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        create_store(&dir.join("exec.db"), STORE_CREATED).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn append(path: &Path, line: &str) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

pub fn lines(path: &Path) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(s) => s.lines().map(str::to_owned).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("{path:?}: {e}"),
    }
}

/// 바깥 시스템에 호출이 적용된 횟수.
pub fn calls(dir: &Path) -> usize {
    lines(&dir.join("calls")).len()
}

pub fn readbacks(dir: &Path) -> usize {
    lines(&dir.join("readbacks")).len()
}

pub fn notices(dir: &Path) -> usize {
    lines(&dir.join("notices")).len()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Crash {
    InCheck,
    BeforeEffect,
    AfterEffect,
}

type Hook = Box<dyn Fn() + Send>;

/// 시험 하나가 핸들러의 동작을 바꾸는 손잡이.
#[derive(Default)]
pub struct Script {
    pub crash: Option<Crash>,
    pub check_error: Option<String>,
    pub execute_error: Option<ExecuteError>,
    pub panic_in_execute: bool,
    /// 없으면 `calls` 파일에 적힌 적용 여부로 답한다.
    pub observation: Option<Observation>,
    pub in_check: Option<Hook>,
    pub in_execute: Option<Hook>,
}

#[derive(Clone)]
pub struct Fake {
    pub dir: PathBuf,
    pub script: Arc<Mutex<Script>>,
    pub now: Arc<AtomicI64>,
    pub allow: Arc<AtomicBool>,
    pub has_reader: Arc<AtomicBool>,
    pub notify_fails: Arc<AtomicBool>,
    /// `check`와 `execute`가 받은 `body.md`.
    pub bodies: Arc<Mutex<Vec<Option<Vec<u8>>>>>,
}

impl Fake {
    pub fn new(dir: &Path) -> Fake {
        Fake {
            dir: dir.to_owned(),
            script: Arc::default(),
            now: Arc::new(AtomicI64::new(NOW)),
            allow: Arc::new(AtomicBool::new(true)),
            has_reader: Arc::new(AtomicBool::new(true)),
            notify_fails: Arc::default(),
            bodies: Arc::default(),
        }
    }

    pub fn db(&self) -> PathBuf {
        self.dir.join("exec.db")
    }

    pub fn open(&self) -> Executor {
        self.open_with(common::cfg(1))
    }

    pub fn open_with(&self, cfg: ApprovalConfig) -> Executor {
        let now = self.now.clone();
        Executor::open(
            &self.db(),
            cfg,
            Box::new(self.clone()),
            Box::new(self.clone()),
            Box::new(move || now.load(Ordering::SeqCst)),
        )
        .unwrap()
    }

    pub fn set(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().unwrap());
    }

    fn keep_body(&self, attachments: &Attachments) {
        let body = attachments.get("body.md").map(<[u8]>::to_vec);
        self.bodies.lock().unwrap().push(body);
    }

    fn crash_at(&self, point: Crash) {
        if self.script.lock().unwrap().crash == Some(point) {
            std::process::abort();
        }
    }
}

impl Handler for Fake {
    fn check(&self, _: &Approval, attachments: &Attachments) -> Result<(), String> {
        self.keep_body(attachments);
        self.crash_at(Crash::InCheck);
        let script = self.script.lock().unwrap();
        if let Some(hook) = &script.in_check {
            hook();
        }
        match &script.check_error {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    fn execute(&self, approval: &Approval, attachments: &Attachments) -> Result<(), ExecuteError> {
        self.keep_body(attachments);
        self.crash_at(Crash::BeforeEffect);
        let (error, panics) = {
            let script = self.script.lock().unwrap();
            if let Some(hook) = &script.in_execute {
                hook();
            }
            (script.execute_error.clone(), script.panic_in_execute)
        };
        if !matches!(error, Some(ExecuteError::NotApplied(_))) {
            append(&self.dir.join("calls"), &approval.proposal_id);
        }
        self.crash_at(Crash::AfterEffect);
        assert!(!panics, "시험용 패닉");
        match error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn readback(&self, approval: &Approval) -> Observation {
        append(&self.dir.join("readbacks"), &approval.proposal_id);
        if let Some(obs) = &self.script.lock().unwrap().observation {
            return obs.clone();
        }
        if lines(&self.dir.join("calls")).contains(&approval.proposal_id) {
            Observation::Applied {
                external_ref: format!("ref-{}", approval.proposal_id),
            }
        } else {
            Observation::Absent
        }
    }

    fn settle_secs(&self) -> i64 {
        SETTLE
    }
}

impl Resolver for Fake {
    fn for_execute(&self, _: &Approval) -> Result<&dyn Handler, String> {
        if self.allow.load(Ordering::SeqCst) {
            Ok(self)
        } else {
            Err("not_listed".into())
        }
    }

    fn for_readback(&self, _: &Approval) -> Option<&dyn Handler> {
        self.has_reader
            .load(Ordering::SeqCst)
            .then_some(self as &dyn Handler)
    }
}

impl Notifier for Fake {
    fn unresolved(&self, row: &Row) -> Result<(), String> {
        if self.notify_fails.load(Ordering::SeqCst) {
            return Err("알림 서버에 연결하지 못함".into());
        }
        append(&self.dir.join("notices"), &row.nonce);
        Ok(())
    }
}
