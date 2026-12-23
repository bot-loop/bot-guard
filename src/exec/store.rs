//! SQLite 저장소. 승인 하나를 한 번만 선점하고, 끝난 행은 바꾸지 않는다.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OpenFlags, ffi, params};

use super::verdict::{State, Verdict};
use crate::approval::Approval;

const SCHEMA: &str = include_str!("../../migrations/0001_execution.sql");
const SCHEMA_VERSION: i64 = 1;
const MAX_DETAIL_BYTES: usize = 512;
const MAX_EXTERNAL_REF_BYTES: usize = 2048;
const COLUMNS: &str = "nonce, proposal_id, action, target, state, reason, detail, external_ref, \
                       claimed_at, calling_at, finished_at, notified_at, resolved_by";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    Missing,
    AlreadyExists,
    Locked,
    UnknownSchema(i64),
    Corrupt(String),
    Poisoned,
    BadTransition,
    BadInput(&'static str),
    Io(String),
    Sqlite(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "저장소 파일이 없습니다"),
            Self::AlreadyExists => write!(f, "저장소 파일이 이미 있습니다"),
            Self::Locked => write!(f, "다른 실행기가 저장소를 쓰고 있습니다"),
            Self::UnknownSchema(v) => write!(f, "지원하지 않는 저장소 형식입니다({v})"),
            Self::Corrupt(why) => write!(f, "저장소가 손상되었습니다: {why}"),
            Self::Poisoned => write!(f, "앞선 실행이 중단되어 실행기를 다시 띄워야 합니다"),
            Self::BadTransition => write!(f, "허용되지 않는 상태 변경입니다"),
            Self::BadInput(field) => write!(f, "입력 값이 올바르지 않습니다({field})"),
            Self::Io(why) => write!(f, "저장소 파일 오류: {why}"),
            Self::Sqlite(why) => write!(f, "저장소 오류: {why}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                Self::Corrupt(e.to_string())
            }
            _ => Self::Sqlite(e.to_string()),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// 봉투 바이트는 싣지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub nonce: String,
    pub proposal_id: String,
    pub action: String,
    pub target: String,
    pub state: State,
    pub reason: String,
    pub detail: String,
    pub external_ref: String,
    pub claimed_at: i64,
    pub calling_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub notified_at: Option<i64>,
    pub resolved_by: String,
}

/// 새 DB 파일을 만든다. 이미 있으면 `AlreadyExists`.
pub fn create_store(path: &Path, now_unix: i64) -> Result<(), StoreError> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => StoreError::AlreadyExists,
            _ => e.into(),
        })?;
    let mut conn = connect(path)?;
    let tx = conn.transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.execute(
        "INSERT INTO store_meta (id, created_at) VALUES (1, ?1)",
        [now_unix],
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

/// 선점 커밋이 전원 차단 뒤 되돌아가면 같은 승인을 다시 실행하게 되므로 내구성 설정을 둔다.
fn connect(path: &Path) -> Result<Connection, StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    conn.pragma_update(None, "synchronous", "EXTRA")?;
    conn.pragma_update(None, "fullfsync", "ON")?;
    Ok(conn)
}

fn lock_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".lock");
    name.into()
}

/// 프로세스가 죽으면 풀린다. 닫기만 하면 다른 스레드가 띄우는 중인 자식이 `exec` 전까지
/// 물려받은 디스크립터로 잠금을 쥐고 있으므로 명시적으로 푼다.
#[derive(Debug)]
struct Lock(File);

impl Lock {
    fn acquire(db: &Path) -> Result<Lock, StoreError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path(db))?;
        file.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => StoreError::Locked,
            TryLockError::Error(e) => e.into(),
        })?;
        Ok(Lock(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // 실패해도 바로 뒤에 닫히고, 남은 잠금은 다음 실행을 거부하는 쪽이다
        let _ = self.0.unlock();
    }
}

#[derive(Debug)]
pub(super) struct Store {
    conn: Connection,
    /// 연결보다 뒤에 풀리도록 마지막에 둔다.
    _lock: Lock,
}

impl Store {
    pub(super) fn open(path: &Path) -> Result<Store, StoreError> {
        let path = path.canonicalize().map_err(|e| match e.kind() {
            ErrorKind::NotFound => StoreError::Missing,
            _ => e.into(),
        })?;
        let lock = Lock::acquire(&path)?;
        let conn = connect(&path)?;
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(StoreError::Corrupt(check));
        }
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(StoreError::UnknownSchema(version));
        }
        Ok(Store { conn, _lock: lock })
    }

    pub(super) fn created_at(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT created_at FROM store_meta WHERE id = 1", [], |r| {
                r.get(0)
            })?)
    }

    fn select(&self, condition: &str, args: impl rusqlite::Params) -> Result<Vec<Row>, StoreError> {
        let sql =
            format!("SELECT {COLUMNS} FROM execution WHERE {condition} ORDER BY claimed_at, nonce");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(args)?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let state: String = r.get(4)?;
            out.push(Row {
                nonce: r.get(0)?,
                proposal_id: r.get(1)?,
                action: r.get(2)?,
                target: r.get(3)?,
                state: State::parse(&state)
                    .ok_or_else(|| StoreError::Corrupt(format!("모르는 상태: {state}")))?,
                reason: r.get(5)?,
                detail: r.get(6)?,
                external_ref: r.get(7)?,
                claimed_at: r.get(8)?,
                calling_at: r.get(9)?,
                finished_at: r.get(10)?,
                notified_at: r.get(11)?,
                resolved_by: r.get(12)?,
            });
        }
        Ok(out)
    }

    pub(super) fn find(&self, nonce: &str) -> Result<Option<Row>, StoreError> {
        Ok(self.select("nonce = ?1", [nonce])?.pop())
    }

    /// 같은 `nonce`나 같은 `proposal_id`를 이미 쓴 행.
    pub(super) fn find_used(
        &self,
        nonce: &str,
        proposal_id: &str,
    ) -> Result<Option<Row>, StoreError> {
        Ok(self
            .select("nonce = ?1 OR proposal_id = ?2", [nonce, proposal_id])?
            .into_iter()
            .next())
    }

    /// 같은 대상에서 끝나지 않은 행.
    pub(super) fn find_open(&self, action: &str, target: &str) -> Result<Option<Row>, StoreError> {
        Ok(self
            .select(
                "state IN ('started', 'unknown') AND action = ?1 AND target = ?2",
                [action, target],
            )?
            .into_iter()
            .next())
    }

    pub(super) fn open_rows(&self) -> Result<Vec<Row>, StoreError> {
        self.select("state IN ('started', 'unknown')", [])
    }

    pub(super) fn unknown_rows(&self) -> Result<Vec<Row>, StoreError> {
        self.select("state = 'unknown'", [])
    }

    pub(super) fn envelope(&self, nonce: &str) -> Result<Vec<u8>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT envelope FROM execution WHERE nonce = ?1",
            [nonce],
            |r| r.get(0),
        )?)
    }

    /// `nonce`나 `proposal_id`가 이미 있으면 `false`. 유일성은 스키마가 보장한다.
    pub(super) fn claim(
        &self,
        approval: &Approval,
        envelope: &[u8],
        now: i64,
    ) -> Result<bool, StoreError> {
        let inserted = self.conn.execute(
            "INSERT INTO execution (nonce, proposal_id, action, target, envelope, state, \
             reason, detail, external_ref, claimed_at, resolved_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, 'started', '', '', '', ?6, '')",
            params![
                approval.nonce,
                approval.proposal_id,
                approval.action,
                approval.target,
                envelope,
                now
            ],
        );
        match inserted {
            Ok(_) => Ok(true),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if matches!(
                    e.extended_code.get(),
                    ffi::SQLITE_CONSTRAINT_PRIMARYKEY | ffi::SQLITE_CONSTRAINT_UNIQUE
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// 바깥 호출 바로 앞에서 커밋한다.
    pub(super) fn mark_calling(&self, nonce: &str, now: i64) -> Result<(), StoreError> {
        one_row(self.conn.execute(
            "UPDATE execution SET calling_at = ?2 \
             WHERE nonce = ?1 AND state = 'started' AND calling_at IS NULL",
            params![nonce, now],
        )?)
    }

    /// `started` 행에 실행 결과를 쓴다.
    pub(super) fn finish_started(
        &self,
        nonce: &str,
        verdict: &Verdict,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(State::Started, nonce, verdict, now, "executor")
    }

    /// `unknown` 행에 되읽기나 사람의 결과를 쓴다.
    pub(super) fn update_unknown(
        &self,
        nonce: &str,
        verdict: &Verdict,
        now: i64,
        resolved_by: &str,
    ) -> Result<(), StoreError> {
        self.write(State::Unknown, nonce, verdict, now, resolved_by)
    }

    fn write(
        &self,
        from: State,
        nonce: &str,
        verdict: &Verdict,
        now: i64,
        resolved_by: &str,
    ) -> Result<(), StoreError> {
        let finished_at = matches!(verdict.state, State::Succeeded | State::Failed).then_some(now);
        one_row(self.conn.execute(
            "UPDATE execution SET state = ?3, reason = ?4, detail = ?5, external_ref = ?6, \
             finished_at = ?7, resolved_by = ?8 WHERE nonce = ?1 AND state = ?2",
            params![
                nonce,
                from.as_str(),
                verdict.state.as_str(),
                verdict.reason,
                truncate(&verdict.detail, MAX_DETAIL_BYTES),
                truncate(&verdict.external_ref, MAX_EXTERNAL_REF_BYTES),
                finished_at,
                resolved_by
            ],
        )?)
    }

    /// 재시작 복구 1단계. 호출 전에 죽은 것이 확실한 행만 실패이고 나머지는 미확인이다.
    pub(super) fn recover(&mut self, now: i64) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE execution SET state = 'failed', reason = 'interrupted_before_call', \
             finished_at = ?1, resolved_by = 'recovery' \
             WHERE state = 'started' AND calling_at IS NULL",
            [now],
        )?;
        tx.execute(
            "UPDATE execution SET state = 'unknown', reason = 'interrupted', \
             resolved_by = 'recovery' WHERE state = 'started' AND calling_at IS NOT NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn mark_notified(&self, nonce: &str, now: i64) -> Result<(), StoreError> {
        one_row(self.conn.execute(
            "UPDATE execution SET notified_at = ?2 WHERE nonce = ?1 AND state = 'unknown'",
            params![nonce, now],
        )?)
    }
}

fn one_row(changed: usize) -> Result<(), StoreError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(StoreError::BadTransition)
    }
}

/// 문자 경계에서 `max` 바이트 이하로 자른다.
fn truncate(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max)]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("bot-guard-store-{}-{n}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            TempDir(dir)
        }

        fn db(&self) -> PathBuf {
            self.0.join("exec.db")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new();
        create_store(&dir.db(), 1000).unwrap();
        let store = Store::open(&dir.db()).unwrap();
        (dir, store)
    }

    fn approval(nonce: char, proposal_id: &str) -> Approval {
        Approval {
            proposal_id: proposal_id.into(),
            action: "create_issue".into(),
            target: "t".into(),
            reason: String::new(),
            bound_sha: String::new(),
            approvers: vec!["a".into()],
            approved_at: 1100,
            expires_at: 2000,
            nonce: nonce.to_string().repeat(32),
            traceparent: String::new(),
            action_type_version: "0123456789abcdef".into(),
            params: BTreeMap::new(),
            attachments: Vec::new(),
            card_template: 1,
            card_sha256: "0".repeat(64),
        }
    }

    #[test]
    fn claim_rejects_same_nonce() {
        let (_dir, store) = store();
        assert_eq!(store.claim(&approval('a', "p-1"), b"e", 1100), Ok(true));
        assert_eq!(store.claim(&approval('a', "p-2"), b"e", 1100), Ok(false));
    }

    #[test]
    fn claim_rejects_same_proposal_id() {
        let (_dir, store) = store();
        assert_eq!(store.claim(&approval('a', "p-1"), b"e", 1100), Ok(true));
        assert_eq!(store.claim(&approval('b', "p-1"), b"e", 1100), Ok(false));
    }

    #[test]
    fn create_refuses_existing_file_and_uses_0600() {
        let (dir, _store) = store();
        assert_eq!(
            create_store(&dir.db(), 1000),
            Err(StoreError::AlreadyExists)
        );
        for path in [dir.db(), lock_path(&dir.db())] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{path:?}");
        }
    }

    #[test]
    fn open_never_creates_file() {
        let dir = TempDir::new();
        assert_eq!(Store::open(&dir.db()).unwrap_err(), StoreError::Missing);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    /// 복제한 디스크립터는 `exec` 전의 자식이 물려받은 것과 같은 잠금을 가리킨다.
    #[test]
    fn dropped_store_unlocks_inherited_descriptor() {
        let (dir, store) = store();
        let _inherited = store._lock.0.try_clone().unwrap();
        assert_eq!(Store::open(&dir.db()).unwrap_err(), StoreError::Locked);
        drop(store);
        Store::open(&dir.db()).unwrap();
    }

    #[test]
    fn open_rejects_unfinished_or_newer_schema() {
        let dir = TempDir::new();
        File::create(dir.db()).unwrap();
        assert_eq!(
            Store::open(&dir.db()).unwrap_err(),
            StoreError::UnknownSchema(0)
        );

        let (dir, store) = store();
        store.conn.pragma_update(None, "user_version", 2).unwrap();
        drop(store);
        assert_eq!(
            Store::open(&dir.db()).unwrap_err(),
            StoreError::UnknownSchema(2)
        );
    }

    #[test]
    fn open_rejects_non_database_file() {
        let dir = TempDir::new();
        std::fs::write(dir.db(), [b'x'; 4096]).unwrap();
        assert!(matches!(
            Store::open(&dir.db()),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn open_rejects_failed_integrity_check() {
        let (dir, store) = store();
        store.claim(&approval('a', "p-1"), b"e", 1100).unwrap();
        store
            .conn
            .execute_batch(
                "PRAGMA ignore_check_constraints = ON; UPDATE execution SET state = 'weird';",
            )
            .unwrap();
        drop(store);
        assert!(matches!(
            Store::open(&dir.db()),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn pragmas_are_durable() {
        let (_dir, store) = store();
        let get = |name: &str| -> rusqlite::types::Value {
            store
                .conn
                .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(get("journal_mode"), "delete".to_string().into());
        assert_eq!(get("synchronous"), 3.into());
        assert_eq!(get("fullfsync"), 1.into());
    }

    #[test]
    fn unrecognized_state_is_corrupt() {
        let (_dir, store) = store();
        let used = approval('a', "p-1");
        store.claim(&used, b"e", 1100).unwrap();
        store
            .conn
            .execute_batch(
                "PRAGMA ignore_check_constraints = ON; UPDATE execution SET state = 'weird';",
            )
            .unwrap();
        assert!(matches!(
            store.find_used(&used.nonce, "p-1"),
            Err(StoreError::Corrupt(_))
        ));
    }

    #[test]
    fn terminal_row_cannot_change() {
        for (nonce, state) in [('a', State::Succeeded), ('b', State::Failed)] {
            let (_dir, store) = store();
            let a = approval(nonce, "p-1");
            store.claim(&a, b"e", 1100).unwrap();
            store.mark_calling(&a.nonce, 1101).unwrap();
            let done = Verdict::new(state, "readback_ok", String::new());
            store.finish_started(&a.nonce, &done, 1102).unwrap();

            let other = Verdict::new(State::Unknown, "interrupted", String::new());
            assert_eq!(
                store.finish_started(&a.nonce, &other, 1103),
                Err(StoreError::BadTransition)
            );
            assert_eq!(
                store.update_unknown(&a.nonce, &other, 1103, "readback"),
                Err(StoreError::BadTransition)
            );
            assert_eq!(
                store.mark_calling(&a.nonce, 1103),
                Err(StoreError::BadTransition)
            );
            assert_eq!(store.find(&a.nonce).unwrap().unwrap().state, state);
        }
    }

    #[test]
    fn long_text_is_cut_on_char_boundary() {
        let (_dir, store) = store();
        let a = approval('a', "p-1");
        store.claim(&a, b"e", 1100).unwrap();
        let verdict = Verdict {
            external_ref: "가".repeat(1000),
            ..Verdict::new(State::Failed, "check_failed", "가".repeat(200))
        };
        store.finish_started(&a.nonce, &verdict, 1102).unwrap();
        let row = store.find(&a.nonce).unwrap().unwrap();
        // 한 글자가 3바이트라 상한에서 남는 바이트는 버린다.
        assert_eq!(row.detail.len(), 510);
        assert_eq!(row.external_ref.len(), 2046);
    }
}
