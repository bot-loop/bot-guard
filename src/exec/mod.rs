//! 승인 1회 실행. 저장소에 선점한 뒤에만 바깥 시스템을 부르고, 결과는 되읽기로만 확정한다.
//! 실행 순서와 재시작 복구 계약은 `docs/design/tasks/bg-5.md`.

mod allow;
mod attachments;
mod blocklist;
pub mod cli;
pub mod handlers;
mod http;
mod record;
mod store;
mod verdict;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::approval::{self, Approval, ApprovalError};
use crate::config::ApprovalConfig;
pub use allow::Allowlist;
pub use attachments::{AttachmentError, AttachmentSource, Attachments};
use handlers::{ExecuteError, Resolver};
pub use record::{Record, RecordError};
use store::Store;
pub use store::{Row, StoreError, create_store};
pub use verdict::{State, Verdict};

pub trait Notifier: Send + Sync {
    /// 사람에게 알린다. 실패하면 다음 `reconcile`이 다시 부른다.
    fn unresolved(&self, row: &Row) -> Result<(), String>;
}

/// Unix 초(UTC).
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// `Clock`과 같은 시계. 허용 목록과 핸들러가 나눠 갖는다.
pub type Now = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Approval(ApprovalError),
    PredatesStore,
    AlreadyUsed(State),
    Unresolved { nonce: String },
    NotAllowed(String),
    Attachment(AttachmentError),
}

impl Refusal {
    /// 기록에 쓰는 고정 코드.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Approval(e) => e.code(),
            Self::PredatesStore => "predates_store",
            Self::AlreadyUsed(_) => "already_used",
            Self::Unresolved { .. } => "unresolved_target",
            Self::NotAllowed(_) => "not_allowed",
            Self::Attachment(e) => e.code(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Approval(e) => e.fmt(f),
            Self::PredatesStore => write!(f, "저장소를 만들기 전의 승인입니다"),
            Self::AlreadyUsed(state) => {
                write!(f, "이미 사용한 승인입니다(상태 {})", state.as_str())
            }
            Self::Unresolved { nonce } => {
                write!(f, "같은 대상에 끝나지 않은 실행이 있습니다(nonce {nonce})")
            }
            Self::NotAllowed(code) => write!(f, "허용되지 않은 동작입니다({code})"),
            Self::Attachment(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Refusal {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    Refused(Refusal),
    /// `called`가 참이면 바깥 호출이 이미 나갔을 수 있다. 호출자는 실패로 적지 않는다.
    Store {
        error: StoreError,
        called: bool,
    },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "실행을 거부했습니다: {why}"),
            Self::Store {
                error,
                called: false,
            } => write!(f, "바깥 호출 없이 중단했습니다: {error}"),
            Self::Store {
                error,
                called: true,
            } => write!(f, "바깥 호출 뒤 결과를 저장하지 못했습니다: {error}"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<Refusal> for RunError {
    fn from(why: Refusal) -> Self {
        Self::Refused(why)
    }
}

fn before_call(error: StoreError) -> RunError {
    RunError::Store {
        error,
        called: false,
    }
}

fn after_call(error: StoreError) -> RunError {
    RunError::Store {
        error,
        called: true,
    }
}

/// 첨부가 없는 실행의 입력.
struct NoAttachments;

impl AttachmentSource for NoAttachments {
    fn names(&self) -> Vec<String> {
        Vec::new()
    }

    fn open(&self, _: &str) -> std::io::Result<Box<dyn std::io::Read + '_>> {
        Err(std::io::ErrorKind::NotFound.into())
    }
}

pub struct Executor {
    store: Mutex<Store>,
    cfg: ApprovalConfig,
    resolver: Box<dyn Resolver>,
    notifier: Box<dyn Notifier>,
    clock: Clock,
}

impl Executor {
    /// 만들어 둔 저장소를 열고 죽은 프로세스가 남긴 `started` 행을 정리한다.
    pub fn open(
        path: &Path,
        cfg: ApprovalConfig,
        resolver: Box<dyn Resolver>,
        notifier: Box<dyn Notifier>,
        clock: Clock,
    ) -> Result<Executor, StoreError> {
        let mut store = Store::open(path)?;
        store.recover(clock())?;
        Ok(Executor {
            store: Mutex::new(store),
            cfg,
            resolver,
            notifier,
            clock,
        })
    }

    /// 핸들러가 패닉하면 오염된 채로 둔다. 다시 띄워 복구를 거쳐야 한다.
    fn lock(&self) -> Result<MutexGuard<'_, Store>, StoreError> {
        self.store.lock().map_err(|_| StoreError::Poisoned)
    }

    /// 첨부가 없는 실행. `run_with`에 빈 목록을 넘긴 것과 같다.
    pub fn run(&self, envelope: &[u8]) -> Result<Verdict, RunError> {
        self.run_with(envelope, &NoAttachments)
    }

    /// 봉투를 검증하고 승인된 동작을 많아야 한 번 실행한다. 한 건씩 처리한다.
    /// 첨부는 선점하기 전에 확인하므로 틀린 첨부로 부른 승인은 다시 쓸 수 있다.
    pub fn run_with(
        &self,
        envelope: &[u8],
        source: &dyn AttachmentSource,
    ) -> Result<Verdict, RunError> {
        let store = self.lock().map_err(before_call)?;
        // 기다리는 동안 만료될 수 있으므로 잠금을 잡은 뒤의 시각으로 검증한다.
        let now = (self.clock)();
        let approval = approval::verify(envelope, &self.cfg, now)
            .map_err(Refusal::Approval)?
            .approval;

        let created_at = store.created_at().map_err(before_call)?;
        if approval.approved_at <= created_at.saturating_add(self.cfg.clock_skew_secs) {
            return Err(Refusal::PredatesStore.into());
        }
        if let Some(row) = used(&store, &approval)? {
            return Err(Refusal::AlreadyUsed(row.state).into());
        }
        if let Some(row) = store
            .find_open(&approval.action, &approval.target)
            .map_err(before_call)?
        {
            return Err(Refusal::Unresolved { nonce: row.nonce }.into());
        }
        let handler = self
            .resolver
            .for_execute(&approval)
            .map_err(Refusal::NotAllowed)?;
        let attachments =
            Attachments::read(&approval.attachments, source).map_err(Refusal::Attachment)?;

        if !store.claim(&approval, envelope, now).map_err(before_call)? {
            let row = used(&store, &approval)?.ok_or_else(|| {
                before_call(StoreError::Corrupt("선점에 실패했지만 행이 없음".into()))
            })?;
            return Err(Refusal::AlreadyUsed(row.state).into());
        }
        let nonce = approval.nonce.as_str();
        let fail_before_call = |reason, detail| {
            let verdict = Verdict::new(State::Failed, reason, detail);
            store
                .finish_started(nonce, &verdict, (self.clock)())
                .map_err(before_call)?;
            Ok(verdict)
        };
        if let Err(why) = handler.check(&approval, &attachments) {
            return fail_before_call("check_failed", why);
        }
        let calling_at = (self.clock)();
        if calling_at >= approval.expires_at {
            return fail_before_call("expired_before_call", String::new());
        }
        store.mark_calling(nonce, calling_at).map_err(before_call)?;

        let verdict = match handler.execute(&approval, &attachments) {
            Err(ExecuteError::NotApplied(why)) => Verdict::new(State::Failed, "not_applied", why),
            outcome => {
                // 되읽기 전 시각을 쓴다. 되읽는 데 걸린 시간을 정착 시간으로 치지 않는다.
                let observed_at = (self.clock)();
                let mut verdict = verdict::judge(
                    handler.readback(&approval),
                    calling_at,
                    observed_at,
                    handler.settle_secs(),
                );
                if let Err(ExecuteError::Unclear(why)) = outcome
                    && verdict.detail.is_empty()
                {
                    verdict.detail = why;
                }
                verdict
            }
        };
        store
            .finish_started(nonce, &verdict, (self.clock)())
            .map_err(after_call)?;
        Ok(verdict)
    }

    /// 미확인 건을 되읽어 확정하고, 남은 건을 알린다. 남은 `unknown` 행을 돌려준다.
    /// `execute`와 `check`는 부르지 않는다. `open` 직후와 그 뒤 주기적으로 부른다.
    pub fn reconcile(&self) -> Result<Vec<Row>, StoreError> {
        let mut store = self.lock()?;
        store.recover((self.clock)())?;
        for row in store.unknown_rows()? {
            let verdict = self.reread(&store, &row)?;
            store.update_unknown(&row.nonce, &verdict, (self.clock)(), "readback")?;
        }
        for row in store.unknown_rows()? {
            if row.reason == "settling" || row.notified_at.is_some() {
                continue;
            }
            match self.notifier.unresolved(&row) {
                Ok(()) => store.mark_notified(&row.nonce, (self.clock)())?,
                Err(why) => cli::log(&format!(
                    "미확인 알림을 보내지 못했습니다(nonce {}): {why}",
                    row.nonce
                )),
            }
        }
        store.unknown_rows()
    }

    fn reread(&self, store: &Store, row: &Row) -> Result<Verdict, StoreError> {
        let undecided = |reason, detail: &str| Verdict::new(State::Unknown, reason, detail.into());
        let envelope = store.envelope(&row.nonce)?;
        let approval = match approval::verify(&envelope, &self.cfg, row.claimed_at) {
            Ok(verified) => verified.approval,
            Err(e) => return Ok(undecided("envelope_unverifiable", e.code())),
        };
        let Some(handler) = self.resolver.for_readback(&approval) else {
            return Ok(undecided("no_handler", ""));
        };
        let calling_at = row
            .calling_at
            .ok_or_else(|| StoreError::Corrupt("미확인 행에 calling_at이 없음".into()))?;
        let observed_at = (self.clock)();
        Ok(verdict::judge(
            handler.readback(&approval),
            calling_at,
            observed_at,
            handler.settle_secs(),
        ))
    }

    /// 끝나지 않은 행. 같은 대상의 새 승인을 막는 행과 같다. DB를 읽기만 한다.
    pub fn unresolved(&self) -> Result<Vec<Row>, StoreError> {
        self.lock()?.open_rows()
    }

    pub fn find(&self, nonce: &str) -> Result<Option<Row>, StoreError> {
        self.lock()?.find(nonce)
    }

    /// 저장한 행과 봉투로 만든 공통 기록. 행이 없거나 `started`면 None.
    pub fn record(&self, nonce: &str) -> Result<Option<Record>, StoreError> {
        let store = self.lock()?;
        let Some(row) = store.find(nonce)? else {
            return Ok(None);
        };
        // 키를 폐기해 검증하지 못하면 행에 있는 값만 적는다.
        let approval = approval::verify(&store.envelope(nonce)?, &self.cfg, row.claimed_at)
            .ok()
            .map(|verified| verified.approval);
        let now = (self.clock)();
        Ok(Record::executed(&row, approval.as_ref(), now))
    }

    /// 저장소에 남지 않는 거부의 공통 기록. `at`은 요청을 받은 시각이고, 봉투를 그 시각으로 다시 검증한다.
    pub fn refusal_record(&self, envelope: &[u8], why: &Refusal, at: i64) -> Record {
        let approval = match why {
            // 잠금을 기다리는 사이 만료된 건은 `at`으로 검증하면 통과하므로 거부한 이유를 따른다.
            Refusal::Approval(e) => Err(e.clone()),
            _ => approval::verify(envelope, &self.cfg, at).map(|verified| verified.approval),
        };
        Record::refused(why, approval.as_ref(), at)
    }

    /// 사람이 `unknown`을 확정한다. 확정해도 그 승인은 다시 실행되지 않는다.
    /// `who`의 인증은 부르는 쪽이 맡는다.
    pub fn resolve_by_human(
        &self,
        nonce: &str,
        applied: bool,
        who: &str,
        note: &str,
    ) -> Result<(), StoreError> {
        if who.is_empty() || who.len() > 128 || who.chars().any(char::is_control) {
            return Err(StoreError::BadInput("who"));
        }
        let state = if applied {
            State::Succeeded
        } else {
            State::Failed
        };
        let verdict = Verdict::new(state, "human", note.into());
        self.lock()?
            .update_unknown(nonce, &verdict, (self.clock)(), &format!("person:{who}"))
    }
}

fn used(store: &Store, approval: &Approval) -> Result<Option<Row>, RunError> {
    store
        .find_used(&approval.nonce, &approval.proposal_id)
        .map_err(before_call)
}
