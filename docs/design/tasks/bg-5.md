# 승인 1회 실행 저장소와 재시작 처리 계약 (bg5)

- 이슈: #5(본문과 댓글 「추가 요구사항」). 구현 작업: `bg5.impl`
- 기준 코드: main 92e7128의 `src/approval/`, `src/config.rs`
- 같이 읽을 것: `docs/design/tasks/bg-v2.md`, `ontology` 저장소 `docs/design/action-types.md`, `bot-record` 저장소 `schema/bot-record.yaml`

## 목표

- 승인 하나로 바깥 시스템을 바꾸는 호출은 많아야 한 번. 같은 `nonce`나 같은 `proposal_id`를 다시 받으면 거부
- 실행 중 죽은 건은 재시작 뒤 다시 실행하지 않음. 호출을 시작했을 수 있으면 `unknown`(미확인)으로 두고, 대상 시스템을 다시 읽은 결과로만 `succeeded`나 `failed`를 확정
- 다시 읽어도 판정할 수 없으면 `unknown` 유지, 같은 대상의 새 승인 실행 거부, 사람에게 알림
- 대상을 다시 읽는 방법이 없는 액션은 `unknown`에서 멈추고 사람에게 넘김
- 동시 요청은 한 건씩 처리

## 범위 밖

| 일 | 맡는 이슈 |
|---|---|
| `(action, action_type_version)` 허용 목록, `target` 패턴, 정책 승인 문서 거부, 실행 단계 규칙 | #4 |
| 실제 핸들러와 핸들러별 `readback`, 토큰 | #7, #8, #20, #26 |
| 첨부 바이트 전달과 해시 확인 | #25 |
| 공통 기록 JSON 출력 | #6 |
| 액션마다 미확인을 확정하는 되읽기 세부 | #7, #8, #20, #26 |

## 선행이 없어 인터페이스 뒤로 뺀 것

| 정하지 않은 것 | 여기서 두는 자리 | 정하는 곳 |
|---|---|---|
| 허용 목록과 핸들러 찾기 | `Resolver` trait. 운영용 구현을 넣지 않으므로 #4 전에는 실행되는 액션이 없음 | #4 |
| 액션별 확인·호출·되읽기 | `Handler` trait | #7, #8, #20, #26 |
| 알림을 보낼 곳 | `Notifier` trait | 실행기 명령을 만드는 이슈(아직 없음) |
| `bot-guard exec` 명령, DB 경로 설정 키, `reconcile` 호출 주기, 미확인을 사람이 확정하는 명령과 그 사람의 인증 | `create_store`, `Executor::open`, `reconcile`, `resolve_by_human` | 실행기 명령을 만드는 이슈(아직 없음) |
| 제안 생성 단계에서 미확인 대상을 막는 것 | `Executor::unresolved`가 목록 제공. 이 저장소는 실행 단계에서만 막음 | `ontology` 제안 API, `bot-approval` |
| 첨부 바이트를 핸들러에 넘기는 인자 | 없음. #25가 `run`과 `Handler::execute`를 넓힘 | #25 |

- 빈 구현이나 모두 허용하는 구현을 `src/`에 두지 않음. 시험용 구현은 `tests/`와 `#[cfg(test)]`에만 둠

## 상태

| 상태 | 뜻 | 다음 상태 | `bot.execution_status`(#6) |
|---|---|---|---|
| `started` | 승인을 선점함. `calling_at`이 비어 있으면 바깥 호출 전 | `succeeded`, `failed`, `unknown` | 내보내지 않음 |
| `succeeded` | 되읽기로 적용을 확인함 | 없음 | `success` |
| `failed` | 적용되지 않았거나 승인 내용과 다름을 확인함 | 없음 | `failure` |
| `unknown` | 적용 여부를 모름 | `unknown`(다시 확인), `succeeded`, `failed` | `undecidable` |

- 어느 상태에서도 같은 승인은 다시 실행하지 않음. `failed` 뒤에는 새 `proposal_id`로 새 승인을 받음
- `calling_at`은 바깥 호출 바로 앞에서 따로 커밋. 이 값이 있어야 「호출 전에 죽음」과 「호출했을 수 있음」이 갈림

`reason` 코드(고정 문자열):

| 상태 | 코드 | 언제 |
|---|---|---|
| `succeeded` | `readback_ok` | 되읽기 `Applied` |
| `failed` | `check_failed` | 선점 뒤 `check` 거부. 바깥 호출 없음 |
| `failed` | `expired_before_call` | `check`가 끝났을 때 만료 시각이 지남. 바깥 호출 없음 |
| `failed` | `interrupted_before_call` | `calling_at` 없이 죽음. 바깥 호출 없음 |
| `failed` | `not_applied` | `execute`가 `NotApplied`를 돌려줌 |
| `failed` | `readback_absent` | 되읽기 `Absent`이고 정착 시간이 지남 |
| `failed` | `readback_mismatch` | 되읽기 `Mismatch`. `external_ref`에 실제 결과를 남김 |
| `unknown` | `interrupted` | `calling_at`을 남기고 죽음. 아직 되읽지 않음 |
| `unknown` | `settling` | 되읽기 `Absent`이지만 정착 시간 안 |
| `unknown` | `readback_undetermined` | 되읽기 실패(시간 초과, 권한 오류 등) |
| `unknown` | `no_reader` | 대상을 다시 읽는 방법이 없는 액션 |
| `unknown` | `no_handler` | 재시작 뒤 되읽기 핸들러를 찾지 못함 |
| `unknown` | `envelope_unverifiable` | 저장한 봉투를 지금 설정으로 검증하지 못함(키 폐기, 형식 변경). `detail`에 승인 오류 코드 |
| `succeeded`, `failed` | `human` | 사람이 `unknown`을 확정함 |

- 정착 시간(`settle_secs`): 프로세스가 죽은 뒤에도 보낸 요청은 대상 시스템에서 처리될 수 있고 읽기 결과가 늦게 반영될 수 있음. 그동안의 `Absent`를 실패로 확정하면 두 번째 승인이 중복 실행이 됨
- 정착 시간은 핸들러가 정함. 기본값을 두지 않아 핸들러마다 값을 적어야 함

## 공개 인터페이스

### `src/exec/handlers/mod.rs`

```rust
pub enum ExecuteError {
    /// 적용되지 않은 것이 확실할 때만: 요청을 보내기 전 실패, 대상이 명시적으로 거부(408을 뺀 4xx).
    NotApplied(String),
    /// 그 밖의 전부: 시간 초과, 연결 끊김, 408, 5xx, 응답 해석 실패.
    Unclear(String),
}

pub enum Observation {
    Applied { external_ref: String },
    Absent,
    Mismatch { external_ref: String, detail: String },
    Undetermined(String),
    /// 이 액션은 대상을 다시 읽는 방법이 아직 없음.
    NoReader,
}

pub trait Handler: Send + Sync {
    /// 읽기만 한다. 바깥 시스템을 바꾸지 않는다.
    fn check(&self, approval: &Approval) -> Result<(), String>;
    /// 바깥 시스템을 바꾸는 호출. 스스로 재시도하지 않는다. 시간 제한을 반드시 둔다.
    fn execute(&self, approval: &Approval) -> Result<(), ExecuteError>;
    /// 읽기만 한다. 재시작 뒤 새 프로세스에서 승인 내용만으로 답할 수 있어야 한다.
    fn readback(&self, approval: &Approval) -> Observation;
    /// 호출 뒤 이만큼 지나야 `Absent`를 실패로 확정한다. 0 이상.
    fn settle_secs(&self) -> i64;
}

pub trait Resolver: Send + Sync {
    /// 허용 목록 검사. 거부하면 고정 코드를 돌려준다.
    fn for_execute(&self, approval: &Approval) -> Result<&dyn Handler, String>;
    /// 되읽기용. 허용 목록에서 빠진 버전이라도 핸들러가 남아 있으면 돌려준다.
    fn for_readback(&self, approval: &Approval) -> Option<&dyn Handler>;
}
```

- `execute`는 만든 결과의 ID를 돌려주지 않음. 성공 판정과 `external_ref`는 되읽기에서만 나오고, 정상 실행과 재시작이 같은 판정 함수를 씀
- 죽은 프로세스는 응답을 잃으므로 핸들러는 `proposal_id`를 대상에 남겨 되읽기 때 찾아야 함(이슈 본문 끝, 커밋 메시지 등)
- 오류 문자열과 `detail`에 토큰, 요청 헤더, 첨부 내용을 넣지 않음

### `src/exec/verdict.rs`

```rust
pub enum State { Started, Succeeded, Failed, Unknown }
impl State {
    pub fn as_str(self) -> &'static str;                  // DB 값
    pub fn record_status(self) -> Option<&'static str>;   // 위 표의 bot.execution_status
}
pub struct Verdict {
    pub state: State,
    pub reason: &'static str,
    pub detail: String,
    pub external_ref: String,
}
pub(super) fn judge(obs: Observation, calling_at: i64, now: i64, settle_secs: i64) -> Verdict;
```

- `judge`는 입출력 없는 함수. `Absent`는 `now - calling_at >= settle_secs`일 때만 `failed`(포화 뺄셈). 시계가 뒤로 가면 `settling`으로 남음

### `src/exec/store.rs`

```rust
/// 새 DB 파일을 만든다. 이미 있으면 AlreadyExists.
pub fn create_store(path: &Path, now_unix: i64) -> Result<(), StoreError>;

pub enum StoreError {
    Missing, AlreadyExists, Locked, UnknownSchema(i64), Corrupt(String),
    Poisoned, BadTransition, BadInput(&'static str), Io(String), Sqlite(String),
}

pub struct Row {
    pub nonce: String, pub proposal_id: String, pub action: String, pub target: String,
    pub state: State, pub reason: String, pub detail: String, pub external_ref: String,
    pub claimed_at: i64, pub calling_at: Option<i64>, pub finished_at: Option<i64>,
    pub notified_at: Option<i64>, pub resolved_by: String,
}
```

- `Store` 타입과 선점·상태 변경 함수는 `pub(super)`. 바깥 코드는 `Executor`로만 상태를 바꿈
- 봉투 바이트는 `Row`에 싣지 않음. `Store` 안에서 되읽기 대상만 따로 읽음

### `src/exec/mod.rs`

```rust
pub trait Notifier: Send + Sync {
    fn unresolved(&self, row: &Row) -> Result<(), String>;
}
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;   // Unix 초(UTC)

impl Executor {
    pub fn open(path: &Path, cfg: ApprovalConfig, resolver: Box<dyn Resolver>,
                notifier: Box<dyn Notifier>, clock: Clock) -> Result<Executor, StoreError>;
    pub fn run(&self, envelope: &[u8]) -> Result<Verdict, RunError>;
    pub fn reconcile(&self) -> Result<Vec<Row>, StoreError>;      // 처리 뒤 남은 unknown
    pub fn unresolved(&self) -> Result<Vec<Row>, StoreError>;     // DB 읽기만
    pub fn find(&self, nonce: &str) -> Result<Option<Row>, StoreError>;
    pub fn resolve_by_human(&self, nonce: &str, applied: bool, who: &str, note: &str)
        -> Result<(), StoreError>;
}

pub enum Refusal {
    Approval(ApprovalError), PredatesStore, AlreadyUsed(State),
    Unresolved { nonce: String }, NotAllowed(String),
}
pub enum RunError {
    Refused(Refusal),
    /// called가 참이면 바깥 호출이 이미 나갔을 수 있다. 호출자는 실패로 적지 않는다.
    Store { error: StoreError, called: bool },
}
```

- `run`은 검증된 구조체 대신 봉투 바이트를 받음. `approval::Verified`는 필드가 공개라 누구나 만들 수 있어, 받으면 서명 검사를 건너뛸 길이 생김
- `Refusal::code()`: `Approval`은 `ApprovalError::code()` 그대로, 나머지는 `predates_store`, `already_used`, `unresolved_target`, `not_allowed`
- `StoreError`, `RunError`, `Refusal`은 `Display`(한국어)와 `std::error::Error` 구현. 기존 `ApprovalError`와 같은 방식
- 비동기 런타임을 넣지 않음. 모두 동기 함수

## 저장소 형식

`migrations/0001_execution.sql` 전문. `include_str!`로 넣고 `create_store`가 한 트랜잭션 안에서 실행한 뒤 `PRAGMA user_version = 1`을 씀.

```sql
CREATE TABLE store_meta (
  id         INTEGER PRIMARY KEY CHECK (id = 1),
  created_at INTEGER NOT NULL CHECK (created_at > 0)
) STRICT;

CREATE TABLE execution (
  nonce       TEXT    NOT NULL PRIMARY KEY CHECK (length(nonce) = 32),
  proposal_id TEXT    NOT NULL UNIQUE,
  action      TEXT    NOT NULL,
  target      TEXT    NOT NULL,
  envelope    BLOB    NOT NULL,
  state       TEXT    NOT NULL CHECK (state IN ('started', 'succeeded', 'failed', 'unknown')),
  reason      TEXT    NOT NULL,
  detail      TEXT    NOT NULL,
  external_ref TEXT   NOT NULL,
  claimed_at  INTEGER NOT NULL CHECK (claimed_at > 0),
  calling_at  INTEGER,
  finished_at INTEGER,
  notified_at INTEGER,
  resolved_by TEXT    NOT NULL,
  CHECK (state <> 'succeeded' OR calling_at IS NOT NULL),
  CHECK (state <> 'unknown' OR calling_at IS NOT NULL),
  CHECK ((state IN ('succeeded', 'failed')) = (finished_at IS NOT NULL))
) STRICT;

CREATE INDEX execution_open ON execution (action, target) WHERE state IN ('started', 'unknown');
```

- 봉투 원문을 저장하는 이유: 되읽기에 `params`가 필요하고, 승인 내용을 해석하는 코드를 `src/approval/` 밖에 또 만들지 않기 위해서. 되읽기 전에 `verify(envelope, cfg, claimed_at)`로 다시 검증
- 의존성: `rusqlite = { version = "0.44", features = ["bundled"] }`. 0.44.0은 MIT, 최소 Rust 1.89, SQLite 3.55.0을 함께 빌드해 실행 호스트의 SQLite 판과 무관. `STRICT` 표는 SQLite 3.37.0부터([STRICT Tables](https://www.sqlite.org/stricttables.html))
- 연결 설정: `journal_mode=DELETE`, `synchronous=EXTRA`, `fullfsync=ON`
  - 선점 커밋이 전원 차단 뒤 되돌아가면 같은 승인을 다시 실행하게 됨. SQLite 문서는 롤백 저널에서 내구성이 필요하면 `EXTRA`를 권하고, `FULL`은 직전 트랜잭션이 되돌아갈 수 있다고 적음([PRAGMA synchronous](https://www.sqlite.org/pragma.html#pragma_synchronous))
  - `fullfsync`는 macOS에서만 효과가 있고 기본값은 꺼짐([PRAGMA fullfsync](https://www.sqlite.org/pragma.html#pragma_fullfsync))
- 파일 권한 0600. `params`에 민감한 값이 있을 수 있음
- `detail`과 `external_ref`는 저장 전에 각각 512바이트, 2048바이트 이하로 문자 경계에서 자름
- 행을 지우는 기능은 없음. 봉투 상한 16384바이트로 하루 100건이면 1년에 약 600MB가 상한

### 열기 규칙

1. 경로를 `canonicalize`. 없으면 `Missing`. 새 파일을 조용히 만들지 않음
2. `<정규 경로>.lock`을 열고 `File::try_lock`. 잡혀 있으면 `Locked`. 잠금은 `Store`가 사는 동안 유지되고 프로세스가 죽으면 풀림. `Store`를 버릴 때는 닫기에 맡기지 않고 `File::unlock`으로 품. 띄우는 중인 자식이 `exec` 전까지 같은 잠금을 물려받아 닫기만으로는 바로 풀리지 않기 때문(#41). Unix에서는 `flock`([File::try_lock](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock)). 잠금 파일은 지우지 않음
3. `PRAGMA integrity_check`가 `ok`가 아니면 `Corrupt`. `quick_check`는 UNIQUE를 확인하지 않아 쓰지 않음([PRAGMA quick_check](https://www.sqlite.org/pragma.html#pragma_quick_check))
4. `user_version`이 1이 아니면 `UnknownSchema`. 만들다 만 파일(0)도 여기서 거부
5. `Executor::open`은 이어서 아래 「재시작 복구」 1단계를 끝낸 뒤에만 값을 돌려줌

### DB 파일을 잃었을 때

- 새 파일로 시작하면 쓴 `nonce`를 모두 잊음. `approved_at <= store_meta.created_at + clock_skew_secs`인 승인을 `PredatesStore`로 거부해 앞 저장소에서 썼을 수 있는 승인을 막음
- 백업에서 되살린 파일은 이 검사로 잡지 못함. 되살린 파일로 실행하지 않고 `create_store`로 새로 만들며, 되살린 파일은 읽기용으로만 둠. 구현 PR이 이 규칙을 README에 적음

### 인스턴스 수

- 실행기는 DB 파일 하나에 프로세스 하나. 로컬 디스크에 두고 네트워크 파일 시스템에 두지 않음(잠금이 알려진 대로 동작하지 않을 수 있음, [How To Corrupt An SQLite Database File](https://www.sqlite.org/howtocorrupt.html))
- 서로 다른 DB 파일을 쓰는 실행기를 둘 이상 띄우면 1회 실행 보장이 깨짐. 여러 대로 늘리려면 공용 저장소로 바꾸는 결정이 먼저 필요

## 실행 순서

`run`은 `Mutex`를 잡은 채 끝까지 진행. 앞에서 멈추면 뒤는 하지 않음.

| 순서 | 할 일 | 실패하면 | 행이 남는지 |
|---|---|---|---|
| 1 | `Mutex` 잡기 | `Store{Poisoned, called: false}` | 아니오 |
| 2 | 잠금을 잡은 뒤의 시각으로 `approval::verify` | `Refused(Approval)` | 아니오 |
| 3 | `created_at` 비교 | `Refused(PredatesStore)` | 아니오 |
| 4 | `nonce` 또는 `proposal_id`가 같은 행 찾기 | `Refused(AlreadyUsed)` | 기존 행 그대로 |
| 5 | 같은 `(action, target)`의 `started`·`unknown` 행 찾기 | `Refused(Unresolved)` | 아니오 |
| 6 | `Resolver::for_execute` | `Refused(NotAllowed)` | 아니오 |
| 7 | 선점: `INSERT ... 'started'` 커밋 | UNIQUE 위반이면 `Refused(AlreadyUsed)`, 그 밖은 `Store{called: false}` | 예 |
| 8 | `Handler::check` | `failed/check_failed` | 예 |
| 9 | 만료 다시 확인(`now >= expires_at`) | `failed/expired_before_call` | 예 |
| 10 | `calling_at` 커밋 | `Store{called: false}`. 바깥 호출을 하지 않음 | 예 |
| 11 | `Handler::execute` 한 번 | `NotApplied`면 `failed/not_applied` | 예 |
| 12 | `Ok`나 `Unclear`면 `readback` 한 번, `judge` | `judge` 결과 | 예 |
| 13 | 결과 커밋 | `Store{called: true}`. 행은 `started`로 남고 복구가 처리 | 예 |

- 4를 5보다 먼저 함. 같은 승인을 다시 보낸 호출자가 `already_used`와 현재 상태를 받음
- 4에서 읽은 상태 문자열을 모르면 `Corrupt`. 「쓰지 않음」으로 처리하지 않음
- 8을 선점 뒤에 두는 이유: 거부된 시도도 행으로 남음. 대신 일시적인 읽기 오류도 승인을 소모함
- 12에서 `Unclear`의 설명은 되읽기 `detail`이 비었을 때 `detail`에 넣음
- 상태 변경 SQL은 `WHERE nonce = ? AND state IN (<허용된 앞 상태>)`를 붙이고 바뀐 행이 1이 아니면 `BadTransition`
- 핸들러가 패닉하면 `Mutex`가 오염되어 그 뒤 모든 호출이 `Poisoned`. 프로세스를 다시 띄워 복구를 거침. 오염을 풀고 계속하지 않음
- 바깥 호출이 오래 걸리면 다른 승인도 기다림. 기다리는 동안 만료되면 2에서 거부

## 재시작 복구

1. DB만 고치는 단계(한 트랜잭션, `Executor::open`과 `reconcile` 첫머리)
   - `started`이고 `calling_at`이 없으면 `failed/interrupted_before_call`
   - `started`이고 `calling_at`이 있으면 `unknown/interrupted`
2. 되읽는 단계(`reconcile`, `unknown` 행마다)
   - 저장한 봉투를 `claimed_at` 시각으로 다시 검증. 실패하면 `unknown/envelope_unverifiable`
   - `Resolver::for_readback`이 없으면 `unknown/no_handler`
   - `Handler::readback`과 `judge`로 상태 갱신. `execute`와 `check`는 부르지 않음
3. 알림
   - `unknown`으로 남고 `reason`이 `settling`이 아니며 `notified_at`이 비었으면 `Notifier::unresolved`
   - `Ok`일 때만 `notified_at` 기록. 실패하면 다음 `reconcile`에서 다시 보냄. 보낸 직후 죽으면 같은 알림이 두 번 갈 수 있음
   - `run` 안에서 `unknown`이 된 건도 다음 `reconcile`이 알림

- 행 하나의 되읽기가 실패해도 다음 행을 계속 처리. DB 오류는 그 자리에서 `Err`
- `reconcile`은 부르는 쪽이 `open` 직후 한 번, 그 뒤 주기적으로 부름. 부르지 않으면 `unknown`이 그대로 남고 같은 대상의 실행이 계속 막힘
- `resolve_by_human`은 `unknown`만 바꿈. `who`는 1~128바이트에 제어 문자 없음, 어기면 `BadInput`. `resolved_by`에 `person:<who>`를 적고 `note`는 `detail`에 넣음. 확정해도 그 승인은 다시 실행되지 않음. 나머지 행의 `resolved_by`는 `run`이 정하면 `executor`, 복구 1단계면 `recovery`, 되읽기면 `readback`이고 선점 때는 빈 문자열

## 파일별 변경 목록

| 파일 | 변경 |
|---|---|
| `Cargo.toml`, `Cargo.lock` | `rusqlite` 추가 |
| `migrations/0001_execution.sql` | 새 파일. 위 SQL 그대로 |
| `src/lib.rs` | `pub mod exec;` |
| `src/exec/mod.rs` | 새 파일. `Executor`, `Notifier`, `Clock`, `Refusal`, `RunError` |
| `src/exec/handlers/mod.rs` | 새 파일. `Handler`, `Resolver`, `ExecuteError`, `Observation` |
| `src/exec/verdict.rs` | 새 파일. `State`, `Verdict`, `judge`와 단위 테스트 |
| `src/exec/store.rs` | 새 파일. `create_store`, `Store`, `Row`, `StoreError`와 단위 테스트 |
| `tests/exec_support/mod.rs` | 새 파일. 봉투 만들기, 임시 디렉터리, 파일에 호출을 적는 시험용 핸들러 |
| `tests/exec_once.rs` | 새 파일. 재사용 거부, 동시 실행, 잠금, 거부 순서 |
| `tests/exec_crash.rs` | 새 파일. 프로세스를 죽이는 테스트 |
| `README.md` | 「폴더」의 `src/executor/`를 `src/exec/`로, 상태 표, DB 유실·인스턴스 수 규칙, 「확인한 것과 못 한 것」 |

- `src/approval/`, `src/config.rs`, `tests/common/mod.rs`는 고치지 않음
- 승인 문서 형식을 넓히는 작업(#24 후속)이 같은 때 진행됨. payload는 `tests/exec_support/mod.rs`의 함수 하나에서만 만들고, 병합 전에 `origin/main`을 합쳐 다시 시험
- #4는 `src/exec/mod.rs`와 `src/exec/handlers/mod.rs`에 모듈을 더하고 `Resolver`를 구현

## 테스트

### 안전장치와 테스트

| 안전장치 | 빼는 것 | 실패해야 하는 테스트 |
|---|---|---|
| 같은 승인 2회 실행 거부 | 순서 4의 조회 | `exec_once::same_approval_twice_is_already_used` |
| 같은 승인 2회 실행 거부 | `nonce`의 PRIMARY KEY | `exec::store::tests::claim_rejects_same_nonce` |
| 같은 승인 2회 실행 거부 | `proposal_id`의 UNIQUE | `exec::store::tests::claim_rejects_same_proposal_id` |
| 같은 승인 2회 실행 거부 | 잠금 파일 | `exec_once::second_process_is_locked` |
| 같은 승인 2회 실행 거부 | `created_at` 비교 | `exec_once::approval_older_than_store_is_refused` |
| 중단된 실행은 미확인 상태 | 복구에서 `unknown` 대신 `failed` | `exec_crash::killed_after_effect_becomes_succeeded_with_one_call` |
| 중단된 실행은 미확인 상태 | 정착 시간 비교 | `exec_crash::killed_before_effect_waits_then_fails` |
| 중단된 실행은 미확인 상태 | `Undetermined`를 실패로 처리 | `exec_crash::readback_down_stays_unknown` |
| 중단된 실행은 미확인 상태 | 순서 5의 조회 | `exec_once::unknown_blocks_new_approval_on_same_target` |

- 조회와 UNIQUE는 서로를 가림. 시제품에서 PRIMARY KEY와 UNIQUE를 뺐을 때 `run`을 거치는 테스트가 모두 통과했음. 그래서 UNIQUE 둘은 `Store`의 선점 함수를 바로 두 번 부르는 단위 테스트로 확인

### 이슈 완료 조건과 그 밖의 테스트

| 테스트 | 확인하는 것 |
|---|---|
| `exec_once::concurrent_same_approval_runs_once` | 스레드 16개가 같은 봉투로 `run`. 성공 1, `already_used` 15, 호출 1회 |
| `exec_once::same_proposal_with_new_nonce_is_already_used` | `nonce`만 다른 승인 거부 |
| `exec_once::check_failure_consumes_approval` | `failed/check_failed`, 호출 0회, 다시 보내면 거부 |
| `exec_once::expiry_is_checked_again_before_call` | `check` 동안 만료되면 호출 0회 |
| `exec_once::unclear_error_is_not_failed` | `Unclear` 뒤 되읽기 `Applied`면 `succeeded`, `Undetermined`면 `unknown` |
| `exec_once::no_reader_stops_at_unknown_and_notifies_once` | `NoReader`는 `execute`가 `Ok`여도 `unknown`, 알림 1회 |
| `exec_once::failed_notification_is_retried` | 첫 알림 실패 뒤 다음 `reconcile`에서 다시 보냄 |
| `exec_once::human_resolution_does_not_allow_rerun` | 확정 뒤에도 같은 승인은 `already_used`. 확정된 행은 다시 바꿀 수 없음 |
| `exec_once::handler_panic_poisons_executor` | 패닉 뒤 `Poisoned`, 다시 열면 `unknown` |
| `exec_crash::killed_after_effect_becomes_succeeded_with_one_call` | 호출 성공 직후 종료. 재시작 직후 `unknown`, `reconcile` 뒤 `succeeded`, 호출 1회 |
| `exec_crash::killed_in_check_fails_without_readback` | 호출 전 종료. 되읽기 없이 `failed/interrupted_before_call`, 호출 0회 |
| `exec_crash::killed_before_effect_waits_then_fails` | `calling_at` 뒤 효과 전 종료. 정착 시간 안에는 `settling`, 지나면 `readback_absent`, 호출 0회 |
| `exec_crash::readback_down_stays_unknown` | `reconcile`을 두 번 불러도 `unknown`, 알림 1회 |
| `exec_crash::revoked_key_stays_unknown` | 키를 뺀 설정으로 열면 `envelope_unverifiable` |
| `exec::store::tests::open_never_creates_file` | 없는 경로는 `Missing`이고 파일이 생기지 않음 |
| `exec::store::tests::open_rejects_unfinished_or_newer_schema` | `user_version` 0과 2 거부 |
| `exec::store::tests::pragmas_are_durable` | `journal_mode`가 `delete`, `synchronous`가 3 |
| `exec::store::tests::unrecognized_state_is_corrupt` | 모르는 상태 문자열을 「쓰지 않음」으로 처리하지 않음 |
| `exec::store::tests::terminal_row_cannot_change` | `succeeded`·`failed` 행을 바꾸면 `BadTransition` |
| `exec::verdict::tests::judge_table` | `Observation`마다 경계값(정착 시간 직전·정각, 시계 역행) |
| `exec::verdict::tests::record_status_matches_bot_record` | 상태별 `bot.execution_status` 값 |

### 프로세스를 죽이는 방법

- 부모 테스트가 `std::env::current_exe()`를 `--exact <테스트 이름> --nocapture`와 환경 변수(시험 디렉터리)를 붙여 다시 실행
- 환경 변수가 있으면 자식 역할. 시험용 핸들러가 정한 지점에서 `std::process::abort()`를 부르고, 살아서 끝나면 패닉
- 부모는 자식이 SIGABRT로 끝났는지 먼저 확인한 뒤 같은 DB를 다시 엶. 자식 전용 빈 테스트나 `#[ignore]`를 두지 않음
- 호출 횟수는 핸들러가 파일에 덧붙인 줄 수로 셈. 메모리 계수기는 자식과 함께 사라짐

## 검증 명령

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
! grep -rn '#\[ignore' src tests
```

- 위 안전장치 표의 항목을 하나씩 빼고 해당 테스트가 실패하는지 확인한 결과를 구현 PR에 적음

## 시제품으로 확인한 것

- 조건: macOS arm64, Rust 1.100.1, `rusqlite` 0.44.0. 시제품 코드는 저장소에 올리지 않음
- 효과 뒤·효과 전·`check` 중 종료, 되읽기 실패, 스레드 16개 동시 실행, 심볼릭 링크로 연 두 번째 접근의 `Locked`, 새 DB의 `PredatesStore`가 위 계약대로 동작
- 같은 프로세스 안에서 파일을 두 번 열어 잠금을 확인. 다른 프로세스에서 여는 시험은 구현의 `second_process_is_locked`가 맡음
- 조회 삭제, 복구를 `failed`로 변경, 정착 시간 비교 삭제는 각각 테스트가 실패함을 확인

## 확인 못 하는 것

- 전원 차단 뒤 커밋이 남는지. 프로세스 종료만 시험하고 디스크 내구성은 SQLite 문서에 기댐
- 대상 시스템별로 알맞은 `settle_secs`. 핸들러 이슈에서 정함 [미확인]
- 실제 GitHub·게이트웨이의 되읽기. 시험용 핸들러만 씀
- 백업에서 되살린 DB로 실행하는 실수. 코드로 잡지 못하고 운영 규칙으로만 막음
- Linux 동작은 구현 PR의 CI에서 확인

## 다른 문서와 어긋난 곳

| 문서 | 내용 | 여기서 정한 것 |
|---|---|---|
| 이슈 #5 본문 | `started`에서 멈춘 건은 실패로 표시 | 댓글을 따름. 호출 전이 확실할 때만 실패, 그 밖은 미확인 |
| `ontology`의 `action-types.md` `effect.readback` | 되읽기 실패는 실행 실패로 기록 | 불일치는 실패, 되읽기를 못 한 것은 미확인. 재실행하지 않는 규칙은 같음. 문서 수정은 `ontology` 몫 |
| README 「폴더」 | `src/executor/` | `src/exec/`. 구현 PR이 README를 고침 |
