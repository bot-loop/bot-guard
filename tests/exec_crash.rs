//! 실행 중 프로세스가 죽은 뒤의 복구. 자식 프로세스가 `abort`로 죽고 부모가 같은 DB를 다시 연다.

mod common;
mod exec_support;

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;

use bot_guard::exec::handlers::Observation;
use bot_guard::exec::{Executor, Refusal, RunError, State};
use exec_support::*;

const CRASH_DIR: &str = "BG_CRASH_DIR";
const SIGABRT: i32 = 6;

/// 자식 역할이면 `point`에서 죽고, 부모면 자식이 죽은 뒤의 상태를 돌려준다.
/// `test`는 부르는 테스트의 이름이어야 한다.
fn crashed(test: &str, point: Crash) -> (TempDir, Fake) {
    if let Ok(dir) = std::env::var(CRASH_DIR) {
        let fake = Fake::new(Path::new(&dir));
        fake.set(|s| s.crash = Some(point));
        let result = fake.open().run(&envelope("p-1", 'a'));
        panic!("자식이 살아 있음: {result:?}");
    }
    let dir = TempDir::new();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CRASH_DIR, &dir.0)
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(SIGABRT), "{status:?}");
    let fake = Fake::new(&dir.0);
    (dir, fake)
}

fn row_state(executor: &Executor) -> (State, String) {
    let row = executor.find(&nonce('a')).unwrap().unwrap();
    (row.state, row.reason)
}

fn assert_used(executor: &Executor, state: State) {
    assert_eq!(
        executor.run(&envelope("p-1", 'a')),
        Err(RunError::Refused(Refusal::AlreadyUsed(state)))
    );
}

#[test]
fn killed_after_effect_becomes_succeeded_with_one_call() {
    let (_dir, fake) = crashed(
        "killed_after_effect_becomes_succeeded_with_one_call",
        Crash::AfterEffect,
    );
    let executor = fake.open();
    assert_eq!(row_state(&executor), (State::Unknown, "interrupted".into()));
    assert_used(&executor, State::Unknown);
    assert_eq!(executor.reconcile().unwrap(), []);
    assert_eq!(
        row_state(&executor),
        (State::Succeeded, "readback_ok".into())
    );
    assert_used(&executor, State::Succeeded);
    assert_eq!(calls(&fake.dir), 1);
    assert_eq!(notices(&fake.dir), 0);
}

#[test]
fn killed_in_check_fails_without_readback() {
    let (_dir, fake) = crashed("killed_in_check_fails_without_readback", Crash::InCheck);
    let executor = fake.open();
    assert_eq!(
        row_state(&executor),
        (State::Failed, "interrupted_before_call".into())
    );
    assert_eq!(executor.reconcile().unwrap(), []);
    assert_used(&executor, State::Failed);
    assert_eq!((calls(&fake.dir), readbacks(&fake.dir)), (0, 0));
}

#[test]
fn killed_before_effect_waits_then_fails() {
    let (_dir, fake) = crashed("killed_before_effect_waits_then_fails", Crash::BeforeEffect);
    let executor = fake.open();
    fake.now.store(NOW + SETTLE - 1, Ordering::SeqCst);
    assert_eq!(executor.reconcile().unwrap().len(), 1);
    assert_eq!(row_state(&executor), (State::Unknown, "settling".into()));
    assert_eq!(notices(&fake.dir), 0);

    fake.now.store(NOW + SETTLE, Ordering::SeqCst);
    assert_eq!(executor.reconcile().unwrap(), []);
    assert_eq!(
        row_state(&executor),
        (State::Failed, "readback_absent".into())
    );
    assert_eq!(calls(&fake.dir), 0);
}

#[test]
fn readback_down_stays_unknown() {
    let (_dir, fake) = crashed("readback_down_stays_unknown", Crash::AfterEffect);
    fake.set(|s| s.observation = Some(Observation::Undetermined("503".into())));
    fake.now.store(NOW + SETTLE * 10, Ordering::SeqCst);
    let executor = fake.open();
    for _ in 0..2 {
        assert_eq!(executor.reconcile().unwrap().len(), 1);
        assert_eq!(
            row_state(&executor),
            (State::Unknown, "readback_undetermined".into())
        );
    }
    assert_used(&executor, State::Unknown);
    assert_eq!((calls(&fake.dir), notices(&fake.dir)), (1, 1));
}

#[test]
fn revoked_key_stays_unknown() {
    let (_dir, fake) = crashed("revoked_key_stays_unknown", Crash::AfterEffect);
    let executor = fake.open_with(revoked_cfg());
    assert_eq!(executor.reconcile().unwrap()[0].detail, "unknown_key");
    assert_eq!(
        row_state(&executor),
        (State::Unknown, "envelope_unverifiable".into())
    );
    assert_eq!((readbacks(&fake.dir), notices(&fake.dir)), (0, 1));
}

#[test]
fn missing_handler_stays_unknown() {
    let (_dir, fake) = crashed("missing_handler_stays_unknown", Crash::AfterEffect);
    fake.has_reader.store(false, Ordering::SeqCst);
    let executor = fake.open();
    assert_eq!(executor.reconcile().unwrap().len(), 1);
    assert_eq!(row_state(&executor), (State::Unknown, "no_handler".into()));
    assert_eq!((readbacks(&fake.dir), notices(&fake.dir)), (0, 1));
}
