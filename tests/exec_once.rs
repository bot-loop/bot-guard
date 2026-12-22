//! 같은 승인은 한 번만 실행한다. 거부 순서, 잠금, 결과 판정.

mod common;
mod exec_support;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use bot_guard::exec::handlers::{ExecuteError, Observation};
use bot_guard::exec::{Executor, Refusal, RunError, State, StoreError};
use exec_support::*;

fn refusal(executor: &Executor, envelope: &[u8]) -> Refusal {
    match executor.run(envelope) {
        Err(RunError::Refused(why)) => why,
        other => panic!("거부되지 않음: {other:?}"),
    }
}

fn setup() -> (TempDir, Fake) {
    let dir = TempDir::new();
    let fake = Fake::new(&dir.0);
    (dir, fake)
}

#[test]
fn same_approval_twice_is_already_used() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let env = envelope("p-1", 'a');
    let verdict = executor.run(&env).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason, verdict.external_ref.as_str()),
        (State::Succeeded, "readback_ok", "ref-p-1")
    );
    let why = refusal(&executor, &env);
    assert_eq!(why, Refusal::AlreadyUsed(State::Succeeded));
    assert_eq!(why.code(), "already_used");

    drop(executor);
    assert_eq!(
        refusal(&fake.open(), &env),
        Refusal::AlreadyUsed(State::Succeeded)
    );
    assert_eq!(calls(&fake.dir), 1);

    // 끝나지 않은 승인을 다시 보내면 대상 막힘이 아니라 그 승인의 상태를 받는다.
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    let executor = fake.open();
    executor.run(&env).unwrap();
    assert_eq!(
        refusal(&executor, &env),
        Refusal::AlreadyUsed(State::Unknown)
    );
    assert_eq!(calls(&fake.dir), 1);
}

#[test]
fn concurrent_same_approval_runs_once() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let env = envelope("p-1", 'a');
    let results: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..16).map(|_| s.spawn(|| executor.run(&env))).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let succeeded = results
        .iter()
        .filter(|r| matches!(r, Ok(v) if v.state == State::Succeeded))
        .count();
    let used = Err(RunError::Refused(Refusal::AlreadyUsed(State::Succeeded)));
    assert_eq!(succeeded, 1);
    assert_eq!(results.iter().filter(|r| **r == used).count(), 15);
    assert_eq!(calls(&fake.dir), 1);
}

#[test]
fn same_proposal_with_new_nonce_is_already_used() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        refusal(&executor, &envelope("p-1", 'b')),
        Refusal::AlreadyUsed(State::Succeeded)
    );
    assert_eq!(
        refusal(&executor, &envelope("p-2", 'a')),
        Refusal::AlreadyUsed(State::Succeeded)
    );
    assert_eq!(calls(&fake.dir), 1);
}

const LOCK_DIR: &str = "BG_LOCK_DIR";

fn locked(path: &Path) -> bool {
    let fake = Fake::new(path.parent().unwrap());
    let result = Executor::open(
        path,
        common::cfg(1),
        Box::new(fake.clone()),
        Box::new(fake),
        Box::new(|| NOW),
    );
    matches!(result, Err(StoreError::Locked))
}

#[test]
fn second_process_is_locked() {
    if let Ok(dir) = std::env::var(LOCK_DIR) {
        let dir = Path::new(&dir);
        assert!(locked(&dir.join("exec.db")));
        assert!(locked(&dir.join("link.db")));
        std::fs::write(dir.join("child"), "locked").unwrap();
        return;
    }
    let (_dir, fake) = setup();
    std::os::unix::fs::symlink(fake.db(), fake.dir.join("link.db")).unwrap();
    let executor = fake.open();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "second_process_is_locked", "--nocapture"])
        .env(LOCK_DIR, &fake.dir)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(lines(&fake.dir.join("child")), ["locked"]);
    drop(executor);
    assert!(!locked(&fake.db()));
}

#[test]
fn approval_older_than_store_is_refused() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    // clock_skew_secs = 60
    let old = envelope_approved_at("p-1", 'a', STORE_CREATED + 60);
    let why = refusal(&executor, &old);
    assert_eq!(why, Refusal::PredatesStore);
    assert_eq!(why.code(), "predates_store");
    assert_eq!(executor.find(&nonce('a')).unwrap(), None);
    executor
        .run(&envelope_approved_at("p-1", 'a', STORE_CREATED + 61))
        .unwrap();
    assert_eq!(calls(&fake.dir), 1);
}

#[test]
fn unverified_or_unlisted_approval_leaves_no_row() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let why = refusal(&executor, b"{}");
    assert_eq!(why.code(), "malformed_envelope");

    fake.allow.store(false, Ordering::SeqCst);
    let why = refusal(&executor, &envelope("p-1", 'a'));
    assert_eq!(why, Refusal::NotAllowed("not_listed".into()));
    assert_eq!(why.code(), "not_allowed");

    fake.now.store(EXPIRES_AT, Ordering::SeqCst);
    let why = refusal(&executor, &envelope("p-1", 'a'));
    assert_eq!(why.code(), "expired");

    assert_eq!(executor.find(&nonce('a')).unwrap(), None);
    assert_eq!(calls(&fake.dir), 0);
}

#[test]
fn check_failure_consumes_approval() {
    let (_dir, fake) = setup();
    fake.set(|s| s.check_error = Some("head 불일치".into()));
    let executor = fake.open();
    let env = envelope("p-1", 'a');
    let verdict = executor.run(&env).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason, verdict.detail.as_str()),
        (State::Failed, "check_failed", "head 불일치")
    );
    fake.set(|s| s.check_error = None);
    assert_eq!(
        refusal(&executor, &env),
        Refusal::AlreadyUsed(State::Failed)
    );
    assert_eq!(calls(&fake.dir), 0);
    assert_eq!(readbacks(&fake.dir), 0);
}

#[test]
fn expiry_is_checked_again_before_call() {
    let (_dir, fake) = setup();
    let now = fake.now.clone();
    fake.set(|s| s.in_check = Some(Box::new(move || now.store(EXPIRES_AT, Ordering::SeqCst))));
    let executor = fake.open();
    let verdict = executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason),
        (State::Failed, "expired_before_call")
    );
    assert_eq!(calls(&fake.dir), 0);
}

#[test]
fn not_applied_fails_without_readback() {
    let (_dir, fake) = setup();
    fake.set(|s| s.execute_error = Some(ExecuteError::NotApplied("422".into())));
    let verdict = fake.open().run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason, verdict.detail.as_str()),
        (State::Failed, "not_applied", "422")
    );
    assert_eq!(readbacks(&fake.dir), 0);
}

#[test]
fn unclear_error_is_not_failed() {
    let (_dir, fake) = setup();
    fake.set(|s| s.execute_error = Some(ExecuteError::Unclear("timeout".into())));
    let verdict = fake.open().run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason, verdict.detail.as_str()),
        (State::Succeeded, "readback_ok", "timeout")
    );

    let (_dir, fake) = setup();
    fake.set(|s| {
        s.execute_error = Some(ExecuteError::Unclear("timeout".into()));
        s.observation = Some(Observation::Undetermined(String::new()));
    });
    let executor = fake.open();
    let verdict = executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason, verdict.detail.as_str()),
        (State::Unknown, "readback_undetermined", "timeout")
    );
    let row = executor.find(&nonce('a')).unwrap().unwrap();
    assert_eq!((row.state, row.finished_at), (State::Unknown, None));
}

#[test]
fn no_reader_stops_at_unknown_and_notifies_once() {
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    let executor = fake.open();
    let verdict = executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(
        (verdict.state, verdict.reason),
        (State::Unknown, "no_reader")
    );
    assert_eq!(notices(&fake.dir), 0);
    executor.reconcile().unwrap();
    let left = executor.reconcile().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].notified_at, Some(NOW));
    assert_eq!(notices(&fake.dir), 1);
}

#[test]
fn failed_notification_is_retried() {
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    fake.notify_fails.store(true, Ordering::SeqCst);
    let executor = fake.open();
    executor.run(&envelope("p-1", 'a')).unwrap();
    assert_eq!(executor.reconcile().unwrap()[0].notified_at, None);
    fake.notify_fails.store(false, Ordering::SeqCst);
    assert_eq!(executor.reconcile().unwrap()[0].notified_at, Some(NOW));
    assert_eq!(notices(&fake.dir), 1);
}

#[test]
fn unknown_blocks_new_approval_on_same_target() {
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    let executor = fake.open();
    executor.run(&envelope("p-1", 'a')).unwrap();
    let why = refusal(&executor, &envelope("p-2", 'b'));
    assert_eq!(why, Refusal::Unresolved { nonce: nonce('a') });
    assert_eq!(why.code(), "unresolved_target");
    assert_eq!(executor.find(&nonce('b')).unwrap(), None);
    assert_eq!(executor.unresolved().unwrap().len(), 1);
    assert_eq!(calls(&fake.dir), 1);
}

#[test]
fn human_resolution_does_not_allow_rerun() {
    let (_dir, fake) = setup();
    fake.set(|s| s.observation = Some(Observation::NoReader));
    let executor = fake.open();
    let env = envelope("p-1", 'a');
    executor.run(&env).unwrap();

    for who in ["", "a\nb", &"x".repeat(129)] {
        assert_eq!(
            executor.resolve_by_human(&nonce('a'), true, who, ""),
            Err(StoreError::BadInput("who"))
        );
    }
    executor
        .resolve_by_human(&nonce('a'), false, "operator-1", "이슈 없음 확인")
        .unwrap();
    let row = executor.find(&nonce('a')).unwrap().unwrap();
    assert_eq!(
        (row.state, row.reason.as_str(), row.detail.as_str()),
        (State::Failed, "human", "이슈 없음 확인")
    );
    assert_eq!(row.resolved_by, "person:operator-1");
    assert_eq!(
        refusal(&executor, &env),
        Refusal::AlreadyUsed(State::Failed)
    );
    assert_eq!(
        executor.resolve_by_human(&nonce('a'), true, "operator-1", ""),
        Err(StoreError::BadTransition)
    );
    assert_eq!(calls(&fake.dir), 1);
}

#[test]
fn handler_panic_poisons_executor() {
    let (_dir, fake) = setup();
    fake.set(|s| s.panic_in_execute = true);
    let executor = fake.open();
    let env = envelope("p-1", 'a');
    let panicked = std::thread::scope(|s| s.spawn(|| executor.run(&env)).join());
    assert!(panicked.is_err());
    assert_eq!(
        executor.run(&envelope("p-2", 'b')),
        Err(RunError::Store {
            error: StoreError::Poisoned,
            called: false
        })
    );
    assert_eq!(executor.reconcile(), Err(StoreError::Poisoned));
    drop(executor);
    let row = fake.open().find(&nonce('a')).unwrap().unwrap();
    assert_eq!(
        (row.state, row.reason.as_str()),
        (State::Unknown, "interrupted")
    );
    assert_eq!(calls(&fake.dir), 1);
}

type Held = Arc<Mutex<Option<rusqlite::Connection>>>;

/// 다른 연결이 배타 잠금을 쥐면 이후의 커밋이 실패한다. `Held`를 비우면 풀린다.
fn block_commits(fake: &Fake) -> (Held, Box<dyn Fn() + Send>) {
    let held = Held::default();
    let (slot, db) = (held.clone(), fake.db());
    let block = move || {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
        *slot.lock().unwrap() = Some(conn);
    };
    (held, Box::new(block))
}

#[test]
fn no_call_when_calling_at_is_not_committed() {
    let (_dir, fake) = setup();
    let (_held, hook) = block_commits(&fake);
    fake.set(|s| s.in_check = Some(hook));
    let result = fake.open().run(&envelope("p-1", 'a'));
    assert!(
        matches!(result, Err(RunError::Store { called: false, .. })),
        "{result:?}"
    );
    assert_eq!(calls(&fake.dir), 0);
}

#[test]
fn commit_failure_after_call_is_reported_and_recovered() {
    let (_dir, fake) = setup();
    let (held, hook) = block_commits(&fake);
    fake.set(|s| s.in_execute = Some(hook));
    let executor = fake.open();
    let result = executor.run(&envelope("p-1", 'a'));
    assert!(
        matches!(result, Err(RunError::Store { called: true, .. })),
        "{result:?}"
    );
    held.lock().unwrap().take();

    assert_eq!(executor.unresolved().unwrap()[0].state, State::Started);
    assert_eq!(
        refusal(&executor, &envelope("p-2", 'b')),
        Refusal::Unresolved { nonce: nonce('a') }
    );
    assert_eq!(executor.reconcile().unwrap(), []);
    let row = executor.find(&nonce('a')).unwrap().unwrap();
    assert_eq!(
        (row.state, row.resolved_by.as_str()),
        (State::Succeeded, "readback")
    );
    assert_eq!(calls(&fake.dir), 1);
}

/// 첨부 바이트를 확인하는 길이 없는 동안은 핸들러를 부르지 않고 승인도 소모하지 않는다.
#[test]
fn attachments_are_refused_until_verified() {
    let (_dir, fake) = setup();
    let executor = fake.open();
    let with = |attachments| {
        let payload = serde_json::json!({
            "proposal_id": "p-1", "action": "create_issue", "target": "bot-loop/bot-guard",
            "reason": "test", "bound_sha": "", "approvers": ["alice"],
            "approved_at": APPROVED_AT, "expires_at": EXPIRES_AT, "nonce": nonce('a'),
            "traceparent": "", "action_type_version": "0123456789abcdef", "params": {},
            "attachments": attachments, "card_template": 1,
        });
        sealed(&common::vector_defs(), payload)
    };
    let body = serde_json::json!([{ "name": "body.md", "sha256": "0".repeat(64), "size": 1 }]);
    let checks = Arc::new(Mutex::new(0));
    let seen = checks.clone();
    fake.set(|s| s.in_check = Some(Box::new(move || *seen.lock().unwrap() += 1)));
    assert_eq!(
        refusal(&executor, &with(body)),
        Refusal::NotAllowed("attachments_unavailable".into())
    );
    assert_eq!(*checks.lock().unwrap(), 0);
    assert_eq!(calls(&fake.dir), 0);
    assert_eq!(executor.find(&nonce('a')).unwrap(), None);

    let verdict = executor.run(&with(serde_json::json!([]))).unwrap();
    assert_eq!(verdict.state, State::Succeeded);
    assert_eq!(*checks.lock().unwrap(), 1);
}
