# 승인 문서 v2 형식 보강 계약 (v2x)

- 이슈: #24. 발급 쪽: `bot-loop/bot-approval#12`, 그 계약 `bot-approval` 저장소 `docs/design/tasks/ba-v2x.md`
- 형식, 카드 정규 표현, 검증 순서, 공유 벡터의 원본은 이 문서. `ba-v2x.md`는 형식을 복사하지 않고 여기를 가리킴
- 기준: `docs/design/tasks/bg-v2.md`(13개 필드)와 main 92e7128의 `src/approval/`. 이 문서에 적지 않은 규칙은 `bg-v2.md` 그대로이고, 둘이 다르면 이 문서를 따름
- 대상 작업: `bg.v2x.impl`(이 저장소), `ba.v2x.impl`(`bot-approval`)

## 목표

- 사람이 본 승인 카드의 해시를 서명에 넣고, 검증기가 실행 직전에 카드를 다시 만들어 대조
- `params`에 문자열 배열을 더함
- 카드에 정책 버전과 되돌리기 가능 여부가 들어가고, 바뀌면 거부

## 범위 밖

| 일 | 맡는 작업 |
|---|---|
| `ontology` 정의 파일에서 `ActionDef`를 만드는 코드 | `bot-guard#4`. 고정한 커밋의 정의만 읽음 |
| `(action, version)` 허용 목록, 파라미터 타입·범위·필수 여부, 정책 승인 문서의 실행 거부 | `bot-guard#4` |
| 첨부 바이트의 SHA-256·크기 비교 | `bot-guard#25` |
| nonce 1회 실행 | `bot-guard#5` |
| 카드 생성, 저장, Slack 표시, 클릭 대조, 발급 | `bot-approval#12` |

## 정한 것

### 이슈의 세 값을 싣는 방법

| 값 | 정한 것 | 이유 |
|---|---|---|
| 화면 해시 | `card_sha256`, `card_template` 두 필드를 더함 | 아래 「카드 해시를 필드로 두는 이유」 |
| 정책 버전 | 필드를 더하지 않음. `action_type_version`이 정책 버전 | 승인 수, 역할, 자기 승인 금지, 만료, 되돌리기가 모두 정의 파일 안에 있고 버전은 그 파일 내용의 SHA-256 앞 16자. 정책을 바꾸면 버전이 바뀜 |
| 되돌리기 가능 여부 | 필드를 더하지 않음. 정의의 `revert`에서 나오고 카드에 표시 | `action`과 `action_type_version`이 정하면 값이 하나로 정해짐. 필드로 또 실으면 정의와 다른 값을 서명한 문서가 생기고, 어느 쪽을 믿을지 정하는 규칙이 더 필요함 |

카드 해시를 필드로 두는 이유.

- 해시 값 자체는 서명된 필드, 정의, 템플릿 번호로 다시 계산할 수 있음
- 필드가 나르는 정보는 값이 정해진 시점. `card_sha256`은 카드를 만들어 보여 줄 때 저장한 값이고 나머지 필드는 서명할 때의 값. 둘을 비교해야 표시와 서명 사이에 바뀐 `params`, 정의, 카드 코드를 찾음
- 검증기만 다시 계산하고 비교할 값이 없으면 어떤 카드가 나와도 통과
- `card_template`은 다른 필드에서 나오지 않음. 나중에 카드 모양이 바뀌어도 옛 문서를 어느 규칙으로 다시 만들지 알 수 있음

정책 버전이 덮지 못하는 것.

- 정의가 이름으로 가리키는 설정 값(`config.gateways`, `config.never_block`)과 역할 구성원. 정의 파일 밖에 있어 버전이 그대로임. 실행기 설정과 승인 시점 역할 확인이 맡음
- 버전은 64비트로 자른 값. 정의 파일을 쓸 수 있는 공격자를 막는 용도로 쓰지 않음. 정의 저장소의 리뷰와 고정 커밋이 맡음

### 이슈 완료 조건과 대응

「세 필드가 빠지거나 서명 뒤 바뀐 벡터를 거부」는 아래 벡터로 확인.

| 값 | 빠짐 | 서명 뒤 바뀜 | 다시 서명했지만 카드와 다름 |
|---|---|---|---|
| 화면 해시 | `card_sha256 누락`, `card_template 누락` | `card_sha256 변조`, `card_template 변조` | `카드 뒤 params 변경` 등 `card_mismatch` 9개 |
| 정책 버전 | `action_type_version 누락` | `action_type_version 변조` | `모르는 정의 버전` |
| 되돌리기 | 카드가 늘 담으므로 빠진 문서를 만들 수 없음. 표시가 다른 카드로 확인 | `card_sha256 변조` | `카드의 되돌리기 표시 불일치` |

### 배열 파라미터

- 정한 것: `params` 값에 문자열 배열을 더함
- 정의에서 배열을 빼는 안을 고르지 않은 이유
  - `create_issue.labels`와 `mute_alert.matchers`는 개수가 정해지지 않은 목록이라 문자열 하나로 합치면 구분자 규칙이 필요함. 라벨과 매처 값에 구분자가 들어오면 두 구현의 해석이 갈림
  - `label_1`, `label_2`처럼 나누면 정의의 파라미터 이름이 늘고 순서와 빈자리 규칙이 또 생김
- 정수 배열, 중첩 배열은 쓰는 정의가 없어 받지 않음
- 빈 배열을 거부. 값이 없으면 키를 빼는 규칙과 겹쳐 같은 뜻의 문서가 두 가지가 됨. `matchers`는 빈 목록이 전체 음소거로 읽힐 수 있음

### 형식 버전을 v2로 유지

- 봉투의 `v`는 2, 접두사는 `bot-loop/approval/v2\0` 그대로. v2 실행기와 발급기는 아직 배포된 적이 없음
- 이 변경 전 13개 필드로 서명한 문서는 서명이 맞아도 `malformed_payload`. 새 필드가 모두 필수이고 빠진 필드를 기본값으로 채우지 않기 때문
- 거부하는 이유: 카드 해시가 없는 문서는 승인자가 무엇을 보고 눌렀는지 증명할 값이 없음. 받아 주는 갈래를 두면 해시를 빼는 것이 우회로가 됨
- 반대로 이 변경 전 검증기는 새 문서를 모르는 필드로 거부함. 두 저장소의 판이 섞이면 실행이 멈추고, 잘못 실행되지는 않음

## 형식

### payload

필드 15개, 모두 필수. 1~13은 `bg-v2.md`와 같고 14, 15를 더함. 서명자는 이 순서로 씀.

| 순서 | 필드 | 타입 | 규칙 | 위반 때 `reason` |
|---|---|---|---|---|
| 12 | `params` | 객체 | 값 종류에 문자열 배열을 더함. 아래 | 기존 넷과 `list_count`, `list_item`, `list_duplicate` |
| 14 | `card_template` | 정수 | 1. 검증기가 아는 템플릿 번호만 | `unsupported` |
| 15 | `card_sha256` | 문자열 | 소문자 16진 64자 | `format` |

- 정책 승인(`policy:…`) 문서도 같은 규칙. 사람이 보지 않았으므로 값의 뜻은 「플랫폼이 이 제안으로 만든 카드」. 빈 값을 허용하는 갈래를 두지 않음
- 늘어나는 payload는 99바이트. 봉투 상한 16384바이트와 payload 최대 12180바이트(`key_id` 17바이트일 때)는 그대로

`params`의 문자열 배열.

| 항목 | 규칙 | 위반 |
|---|---|---|
| 개수 | 1~32 | `list_count` |
| 요소 | 1~1024바이트, 제어 문자 없음 | `list_item` |
| 중복 | 바이트가 같은 요소 없음 | `list_duplicate` |
| 요소 타입 | 문자열만. 숫자, `null`, 배열, 객체는 해석 실패 | `malformed_payload` |

- 요소 순서는 의미가 있음. 정렬하지 않고, 순서가 다르면 다른 카드
- 검사 순서는 요소마다 `list_item`, `list_duplicate` 순

### 카드 정규 표현

카드는 화면을 그리는 데 쓰는 값만 담은 JSON 객체. Slack 블록은 이 값에서 만들고 해시에 넣지 않음.

「정상 1명」 벡터의 카드(실제로는 한 줄, 공백 없음).

```json
  {"template":1,
   "action":{"id":"create_issue","version":"0123456789abcdef","description":"이슈를 만든다",
     "risk":"medium","revert_kind":"action","revert_action":"close_issue",
     "target":"bot-loop/bot-guard","bound_sha":"","params":[],"attachments":[]},
   "untrusted":{"reason":"vector"}}
```

| 자리 | 출처 |
|---|---|
| `template` | payload `card_template` |
| `action.id`, `action.version` | payload `action`, `action_type_version`. 이 둘로 정의를 찾음 |
| `action.description`, `risk` | 정의의 `description`, `risk` |
| `action.revert_kind`, `revert_action` | 정의의 `revert.kind`, `revert.action`. 액션이 없으면 `""` |
| `action.target`, `bound_sha`, `attachments` | payload의 같은 필드. 첨부는 payload 순서, 키는 `name`, `sha256`, `size` 순 |
| `action.params` | `{"name","type","value"}` 배열. 정의의 `parameters` 순서. `type`은 정의에 적힌 이름 그대로, `value`는 payload 값 |
| `untrusted.reason` | payload `reason` |

- 바이트 규칙
  - 키 순서는 위 순서. 공백 없음. 모든 키를 늘 씀
  - 문자열은 RFC 8785 3.2.2.2절과 같음. `"`와 `\`, U+0000~U+001F만 이스케이프하고 `\b \t \n \f \r`은 짧은 표기, 나머지 제어 문자는 소문자 `\u00xx`. 그 밖의 글자는 그대로
  - 정수는 10진 표기
- 해시: SHA-256(`"bot-loop/approval-card\0"` + 정규 표현 바이트), 소문자 16진 64자
- payload에 없는 선택 파라미터는 카드에도 없음
- payload에 있는데 정의에 없는 파라미터가 있으면 카드를 만들지 않음. 검증기는 `card_mismatch`. 승인자가 보지 못한 값으로 실행하는 길을 막음
- `params`의 payload 키 순서는 카드에 영향이 없음. 정의 순서로 다시 놓기 때문
- `reason`을 해시에 넣는 이유: 승인자가 본 화면 전체를 사후에 증명. `untrusted` 안에만 있어 `action` 값은 `reason`과 무관
- 요청자, 필요한 승인 수, 제안 기한은 카드에 넣지 않음. payload에 없거나(`requested_by`, 승인 수) 값이 달라(`expires_at`은 발급 때 줄어듦) 검증기가 다시 만들 수 없음. 화면에는 해시 밖 「진행」 영역으로 표시

### 누가 언제 만드는지

| 시점 | 하는 쪽 | 입력 | 하는 일 |
|---|---|---|---|
| 제안 접수 | `bot-approval` 플랫폼 코드 | 고정된 정의, `params`, 대상, 첨부 | 카드 생성, 해시를 제안에 저장. 봇은 카드 문구를 줄 수 없고 `reason`만 줌 |
| 버튼 클릭 | `bot-approval` 게이트 | 버튼에 든 해시 | 저장한 해시와 비교 |
| 서명 직전 | `bot-approval` 서명자 | 그 시점의 정의와 `params` | 카드를 다시 만들어 저장한 해시와 비교. 같을 때만 저장한 해시를 서명에 넣음 |
| 실행 직전 | `bot-guard`의 `verify` | 서명된 payload, 실행기가 따로 고정한 정의 | 카드를 다시 만들어 `card_sha256`과 비교 |

- 실행기의 정의는 `bot-approval`에서 받지 않음. 같은 출처면 발급 쪽 정의가 틀려도 해시가 맞음
- 막지 못하는 것: 서명 키를 쥔 `bot-approval`이 장악된 경우. 거짓 카드를 보여 주고 올바른 해시로 서명할 수 있음

## 공개 인터페이스

`src/approval/mod.rs`에서 내보냄.

```rust
pub enum ParamValue { Text(String), Int(i64), List(Vec<String>) }

pub struct Approval {
    // 기존 13개, 이어서
    pub card_template: i64,
    pub card_sha256: String,
}

pub const CARD_TEMPLATE: i64 = 1;
pub const CARD_DOMAIN: &[u8] = b"bot-loop/approval-card\0";

pub struct ParamDef { pub name: String, pub kind: String } // kind는 정의의 parameters[].type
pub struct ActionDef {
    pub action: String,
    pub version: String,
    pub description: String,
    pub risk: String,
    pub revert_kind: String,
    pub revert_action: String,
    pub params: Vec<ParamDef>,
}

pub struct ActionDefs(/* 비공개: (action, version) → ActionDef */);
impl ActionDefs {
    pub fn new(defs: Vec<ActionDef>) -> Result<ActionDefs, DefError>;
    pub fn get(&self, action: &str, version: &str) -> Option<&ActionDef>;
}
pub struct DefError { pub action: String, pub field: &'static str }

/// 카드의 정규 표현 바이트. 정의에 없는 파라미터가 있으면 None.
pub fn card_canonical(a: &Approval, def: &ActionDef) -> Option<Vec<u8>>;

// verify의 모양은 그대로
pub fn verify(envelope_bytes: &[u8], cfg: &ApprovalConfig, now_unix: i64)
    -> Result<Verified, ApprovalError>;

// src/config.rs
pub struct ApprovalConfig {
    // 기존 필드, 이어서
    pub actions: ActionDefs,
}

// ApprovalError에 더하는 변형
UnknownActionType { action: String, version: String } // "unknown_action_type"
CardMismatch                                          // "card_mismatch"
```

- 정의는 `ApprovalConfig.actions`에 둠. `bot-guard#5`의 실행기(`docs/design/tasks/bg-5.md`)가 `run`과 되읽기에서 `verify(envelope, cfg, now)`를 부르므로 호출부를 고치지 않아도 두 곳 모두 카드를 대조함
- 카드를 대조하지 않는 `verify`나 나중에 부르는 별도 함수를 두지 않음
- `guard.toml` 형식은 그대로. `GuardConfig::from_toml_str`는 `actions`를 빈 값으로 두고, 정의를 채우는 일은 `bot-guard#4`가 맡음
- `actions`가 비어 있으면 모든 문서가 `unknown_action_type`. 채우는 것을 잊으면 실행이 멈춤
- 되읽기는 저장한 봉투를 다시 검증함. 끝나지 않은 실행이 남아 있는 동안 그 정의 버전이나 템플릿 번호를 지우면 `envelope_unverifiable`로 미확인에 남음. 지우기 전에 끝나지 않은 행이 없는지 확인

`ActionDefs::new`가 확인하는 것. 어기면 `DefError`이고 하나라도 틀리면 전체를 만들지 않음.

| `field` | 규칙 |
|---|---|
| `action` | `^[a-z][a-z0-9_]{0,63}$` |
| `version` | 소문자 16진 16자 |
| `description` | 1~512바이트, 제어 문자 없음 |
| `risk` | `low`, `medium`, `high` |
| `revert_kind` | `none`, `action`, `expiry`, `action_and_expiry` |
| `revert_action` | `action`, `action_and_expiry`면 액션 이름 형식, 나머지는 빈 문자열 |
| `params` | 32개 이하, `name`과 `kind`는 액션 이름과 같은 형식, `name`은 서로 다름 |
| `duplicate` | 같은 `(action, version)`이 두 번 |

구현 메모.

- 카드는 `serde::Serialize`를 단 구조체로 쓰고 필드 선언 순서가 키 순서. `serde_json::Value`를 거치면 키가 이름순이 됨
- `serde_json::to_vec`의 문자열 이스케이프와 Go `encoding/json/v2`의 출력이 위 바이트 규칙과 같음을 「문자열 이스케이프」 벡터로 확인
- 의존성에 `sha2 = "0.11"` 추가. `ed25519-dalek` 3이 이미 쓰는 판(0.11.3)이라 `Cargo.lock`에 새로 들어오는 크레이트는 기본 기능이 켜는 `const-oid` 하나
- `ParamValue`는 `visit_seq`를 더하고 요소를 `String`으로만 읽음
- `unsafe` 없음

## 검사 순서와 오류

1~7, 9~11은 `bg-v2.md`와 같음.

| 순서 | 검사 | 오류 코드 |
|---|---|---|
| 8 | 필드 규칙. 새 필드는 `attachments` 뒤, `policy` 앞에서 `card_template`, `card_sha256` 순 | `invalid_field` |
| 11 | 승인자 수 | `too_few_approvers` |
| 12 | `(action, action_type_version)`의 정의가 있음 | `unknown_action_type` |
| 13 | 다시 만든 카드의 해시가 `card_sha256`과 같음 | `card_mismatch` |

- 모든 오류는 실행 거부. 다른 템플릿이나 다른 버전의 정의로 다시 시도하지 않음
- `card_mismatch`의 `Display`에는 두 해시나 `params`를 넣지 않음. 무엇이 달랐는지는 `card_canonical` 출력과 `bot-approval`이 같은 제안으로 만든 정규 표현을 비교해 찾음

### 템플릿을 바꾸는 절차

- 카드에 담는 값, 키 순서, 화면 문구나 배치를 바꾸면 `card_template`을 올림. 화면만 바꿔도 올리는 이유는 해시가 「이 값을 이 규칙으로 그린 화면」을 가리키기 때문
- 순서: `bot-guard`가 새 번호를 함께 받는 판 배포 → `bot-approval`이 새 번호로 발급 → 옛 문서의 `expires_at`이 지나고 옛 번호로 시작해 끝나지 않은 실행이 없을 때 `bot-guard`에서 옛 번호 삭제

## 파일별 변경

| 파일 | 변경 |
|---|---|
| `src/approval/card.rs` | 새 파일. 위 카드 타입, `ActionDefs`, 정규 표현, 해시 대조 |
| `src/approval/mod.rs` | `Approval` 필드 둘, `verify`의 12·13단계, 내보내기. `Attachment`에 `Serialize` 추가 |
| `src/approval/params.rs` | `ParamValue::List`, 배열 해석, `Serialize` |
| `src/approval/fields.rs` | 배열 규칙, `card_template`, `card_sha256`. 이름·제어 문자·16진 검사 함수를 `card.rs`와 함께 쓰도록 공개 범위 조정 |
| `src/approval/error.rs` | 변형 둘과 코드, 문구 |
| `src/config.rs` | `ApprovalConfig.actions`. toml에서 만들 때는 빈 값 |
| `src/exec/store.rs` | 단위 테스트의 `Approval` 값에 새 필드 둘. `bot-guard#5` 구현이 먼저 병합됐을 때만 |
| `tests/exec_support/mod.rs` | `payload` 함수에 새 필드 둘과 카드 해시. 위와 같은 조건 |
| `src/approval/tests.rs` | 도우미 payload를 15개 필드로 바꾸고 아래 테스트 추가. `params_값_종류`에서 배열은 통과 쪽으로 옮김 |
| `tests/common/mod.rs` | 벡터 파일의 `defs`로 `cfg().actions`를 채우는 도우미. 실행기 테스트도 이 설정을 씀 |
| `tests/approval_vectors.rs` | 새 파일 모양, 이름 목록 59개, 카드 정규 표현 비교 |
| `tests/approval_proptest.rs` | 왕복에 배열과 카드 해시 추가, 임의 `params` 판정에 `CardMismatch` 추가 |
| `testdata/approval/v2/vectors.json` | 부록으로 교체 |
| `Cargo.toml`, `Cargo.lock` | `sha2` |
| `README.md` | 「승인 문서 형식 v2」의 필드 표(15개), 배열 규칙, 검사 순서 12·13, 카드 정규 표현은 이 문서 링크. 「확인한 것과 못 한 것」 갱신 |

- `bg.v2x.impl`의 touches 밖: `src/config.rs`, `src/exec/store.rs`(테스트 모듈만). 작업 정의가 설계 목록을 따르라고 하므로 위 표가 범위
- 나머지는 touches와 공통 예외(`Cargo.toml`, `Cargo.lock`, `README.md`) 안
- `bot-guard#5` 구현과 같은 때 진행됨. 병합 전에 `origin/main`을 합치고 `Approval {`과 payload를 만드는 곳을 다시 찾아 고침
- `docs/design/tasks/bg-v2.md`는 고치지 않음. 설계 시점 기록

## 안전장치와 테스트

안전장치를 빼면 적힌 테스트가 실패해야 함. 단언은 오류 코드까지 비교.

| 안전장치 | 빼는 방법 | 실패해야 하는 테스트(`src/approval/tests.rs`) | 통과로 바뀌는 벡터(`벡터_파일`) |
|---|---|---|---|
| 승인 카드 해시 불일치 거부 | 13단계의 해시 비교 삭제 | `카드_해시_불일치_거부` | `카드 뒤 …` 여섯, `카드의 …` 둘 |
| 승인 카드 해시 불일치 거부 | 정책 승인 문서만 13단계 생략 | `정책_승인도_카드_대조` | `카드 뒤 bound_sha 변경`, `카드 뒤 첨부 변경` |
| 승인 카드 해시 불일치 거부 | 카드에 넣을 때 정의에 없는 파라미터를 조용히 뺌 | `정의에_없는_파라미터_거부` | `정의에 없는 파라미터` |
| 모르는 필드 거부 유지 | `Approval`의 `deny_unknown_fields` 삭제 | `payload_모르는_필드` | `payload 모르는 필드` |
| 모르는 필드 거부 유지 | `Attachment`의 `deny_unknown_fields` 삭제 | `첨부_모르는_필드` | `attachments 모르는 필드` |
| 모르는 필드 거부 유지 | `Envelope`의 `deny_unknown_fields` 삭제 | `봉투_모르는_필드` | `봉투 모르는 필드` |
| 배열 값 규칙 | 개수 확인 삭제 | `params_배열_규칙` | `params 빈 배열` |
| 배열 값 규칙 | 요소 확인 삭제 | `params_배열_규칙` | `params 배열 빈 요소`, `params 배열 줄바꿈 요소` |
| 배열 값 규칙 | 중복 확인 삭제 | `params_배열_규칙` | `params 배열 중복 요소` |

- 위 벡터는 안전장치 하나만 빼면 `ok`가 되도록 나머지 값(서명, 카드 해시)을 모두 맞춘 것. 다른 검사에 먼저 걸려 우연히 거부되는 벡터는 안전장치를 확인하지 못함
- `card_template` 확인과 `card_sha256` 형식 확인은 빼도 13단계에서 거부됨. 벡터 `card_template 2`, `card_sha256 대문자`는 코드가 `card_mismatch`로 바뀌어 실패. 두 검사는 원인을 알려 주는 용도

나머지 테스트.

| 테스트 | 확인하는 것 |
|---|---|
| `카드_해시_불일치_거부` | `params` 한 값, 배열 순서, `target`, `bound_sha`, 첨부 해시, `reason`을 하나씩 바꾸고 다시 서명하면 모두 `CardMismatch` |
| `정의가_다르면_카드_불일치` | 같은 문서를 `description`, `risk`, `revert_kind`, `revert_action`, 파라미터 순서, 파라미터 `kind`가 하나씩 다른 정의로 검증하면 모두 `CardMismatch` |
| `모르는_정의_버전_거부` | `from_toml_str`가 만든 그대로의 빈 `actions`, 버전만 다른 정의에서 `UnknownActionType` |
| `액션_정의_규칙` | `ActionDefs::new` 표의 `field`마다 한 가지 위반과 경계 통과 |
| `params_배열_규칙` | 1개·32개 통과, 0개·33개, 빈 요소, 1024·1025바이트, 제어 문자, 중복. 숫자·`null`·중첩은 `malformed_payload` |
| `카드_필드_형식` | `card_template` 0·2·`"1"`, `card_sha256` 63자·65자·대문자·빈 문자열 |
| `payload_필드_누락`(기존) | 15개 필드로 늘림 |
| `reason은_동작_영역을_바꾸지_않는다` | `reason`만 다른 두 카드의 정규 표현에서 `action` 값의 바이트가 같음 |
| `벡터_파일`, `벡터_이름_목록_고정`(기존) | 59개의 `expect`. `ok` 여덟은 다시 서명한 봉투와 `card_canonical` 출력이 파일과 같음 |
| `유효_범위_왕복`(proptest, 기존) | 배열을 포함한 임의 유효 값에 카드 해시를 채우면 그대로 돌아옴 |

## 공유 벡터

- 원본: `testdata/approval/v2/vectors.json`. `bot-approval`은 바이트가 같은 사본을 씀
- 맨 위가 배열에서 객체로 바뀜: `{"defs":[…],"vectors":[…]}`
  - `defs`: 모든 벡터에 함께 쓰는 정의 셋(`create_issue`, `block_ip`, `post_review_comment`). 파일 키는 `action`, `version`, `description`, `risk`, `revert_kind`, `revert_action`, `params[].name`, `params[].type`
  - `vectors`: 기존 다섯 키에 `card`를 더함. `ok`면 카드 정규 표현 문자열, 아니면 빈 문자열
- `defs`의 `zero`, `max`, `min`, `a`는 시험용 파라미터이고 실제 정의에 없음
- 검증기 설정과 키는 그대로(`max_ttl_secs` 86400, `clock_skew_secs` 60, RFC 8032 7.1 TEST 1 공개 시험 키)
- 따로 적지 않으면 `now` 1800000010, `min_approvers` 1

기존 31개. 이름은 모두 유지하고 삭제한 벡터는 없음. `expect`도 그대로. payload에 새 필드가 들어가 31개 중 「해석 불가 payload와 위조 서명」을 뺀 30개의 봉투가 바뀜.

| 기존 이름 | 필드 추가 말고 바뀐 것 |
|---|---|
| 정상 1명, 정상 2명, params 정의 순서, params 정수 경계, 정책 승인과 첨부 | 없음 |
| 문자열 이스케이프 | `body` 끝에 U+0008, U+000C, U+000D, U+001F를 더해 짧은 표기와 `\u00xx` 표기를 고정 |
| params 중첩 | 없음. 객체 값 `{"a":{}}`은 계속 거부 |
| 나머지 | 없음 |

추가한 28개. A는 「정상 1명」, B는 「정책 승인과 첨부」, L은 「params 문자열 배열」. 「변조」는 `sig`를 A의 것으로 두고, 그 밖은 고친 payload에 다시 서명.

| 이름 | 만드는 법 | `expect` |
|---|---|---|
| params 문자열 배열 | A의 `params`를 `{"title":"느린 엔드포인트","labels":["p1","bug"]}`로 | `ok` |
| params 순서 뒤바뀜 | L에서 `labels`를 `title` 앞에 씀. 카드와 해시는 L과 같음 | `ok` |
| card_sha256 변조 | 0 64자로 | `bad_signature` |
| card_template 변조 | 2로 | `bad_signature` |
| action_type_version 변조 | `fedcba9876543210`으로 | `bad_signature` |
| card_sha256 누락 | 키 삭제 | `malformed_payload` |
| card_template 누락 | 키 삭제 | `malformed_payload` |
| action_type_version 누락 | 키 삭제 | `malformed_payload` |
| 보강 전 13개 필드 | A에서 새 필드 둘 삭제 | `malformed_payload` |
| params 배열 숫자 섞임 | L의 배열을 `["p1",1]`로 | `malformed_payload` |
| params 배열 null | `["p1",null]` | `malformed_payload` |
| params 배열 중첩 | `["p1",["bug"]]` | `malformed_payload` |
| params 빈 배열 | `labels`를 `[]`로, 카드 해시도 이 값으로 계산 | `invalid_field` |
| params 배열 빈 요소 | `["p1",""]`, 위와 같음 | `invalid_field` |
| params 배열 중복 요소 | `["p1","p1"]`, 위와 같음 | `invalid_field` |
| params 배열 줄바꿈 요소 | `["p1\nbug"]`, 위와 같음 | `invalid_field` |
| card_template 2 | A의 값을 2로 | `invalid_field` |
| card_sha256 대문자 | A의 해시를 대문자로 | `invalid_field` |
| 모르는 정의 버전 | A의 버전을 `fedcba9876543210`으로 | `unknown_action_type` |
| 카드 뒤 params 변경 | L의 `title`을 `다른 엔드포인트`로 | `card_mismatch` |
| 카드 뒤 배열 순서 변경 | L의 배열을 `["bug","p1"]`로 | `card_mismatch` |
| 카드 뒤 target 변경 | A의 `target`을 `bot-loop/ontology`로 | `card_mismatch` |
| 카드 뒤 bound_sha 변경 | B의 `bound_sha`를 `f` 40자로 | `card_mismatch` |
| 카드 뒤 첨부 변경 | B의 첨부 해시 앞 8자를 0으로 | `card_mismatch` |
| 카드 뒤 reason 변경 | A의 `reason`을 `other`로 | `card_mismatch` |
| 카드의 되돌리기 표시 불일치 | A의 해시를 `revert_kind` `none`, `revert_action` `""`인 카드의 해시로 | `card_mismatch` |
| 카드의 위험도 표시 불일치 | A의 해시를 `risk` `low`인 카드의 해시로 | `card_mismatch` |
| 정의에 없는 파라미터 | A의 `params`를 `{"force":"yes"}`로, 해시는 A 그대로 | `card_mismatch` |

- 서명자 쪽 비교: `bad_signature`, `unsupported_version`, `malformed_envelope`를 뺀 50개는 payload에 다시 서명한 봉투가 파일과 같음. `ok` 여덟은 해석한 payload를 다시 직렬화해도 같음

## ontology 문서와 어긋나는 곳

`bot-loop/ontology` main af4a152의 `docs/design/action-types.md` 기준. 이 작업에서는 고치지 않음.

| 자리 | 지금 | 이 계약에 맞는 값 |
|---|---|---|
| 「필드 규칙」의 `parameters.type` | 배열 타입이 없음. 아래 두 액션은 배열을 씀 | `string_list` 추가. `max_items`(1~32)와 요소 바이트 상한(1024 이하) 필수, 허용 목록은 `values_from` |
| `create_issue`의 `labels` | `enum 배열` | `string_list`와 `values_from`. 라벨이 없으면 키를 뺌 |
| `mute_alert`의 `matchers` | `string 배열` | `string_list`, `required: true` |
| `description` | 길이 규칙 없음 | 1~512바이트, 제어 문자 없음. 카드에 그대로 표시 |
| 「승인 문서와의 관계」의 v2 필드 표 | 13개 필드 | `card_template`, `card_sha256` 추가. 실행기 검사는 카드 재계산과 대조 |
| 「승인 문서와의 관계」의 첫 문단 | 「지금 승인 문서 v1」 | 두 저장소 모두 이미 v2만 있음 |

- `string_list`라는 이름은 벡터의 `defs`에 쓴 값. 검증 코드는 타입 이름을 해석하지 않으므로 정의 스키마가 다른 이름을 골라도 코드와 형식은 그대로
- `mute_alert`의 `reason`은 액션 파라미터라 카드의 `action.params`에 들어감. 제안의 `reason`(`untrusted`)과 이름만 같음

## 검증 명령

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
! grep -rn 'approval/v1' src tests
```

벡터 꺼내기(저장소 루트에서 실행).

```sh
sed -n '/^{$/,/^}$/p' docs/design/tasks/bg-v2x.md > testdata/approval/v2/vectors.json
shasum -a 256 testdata/approval/v2/vectors.json
# 9558410af91c61d05642110c5f7a0d3eace39fbbb0789360f78632ddba3eaa46
```

## 설계 때 확인한 것

- 이 계약대로 만든 버리는 사본 둘(Rust 1.100.1, Go 1.27.4, macOS arm64)이 부록의 벡터 59개에서 `expect`와 모두 같은 결과
- 벡터는 Go 사본이 만들고 Rust 사본이 따로 계산. `ok` 여덟의 카드 정규 표현, 해시, 봉투가 바이트까지 같음
- Rust 사본에서 「안전장치와 테스트」 표의 안전장치를 하나씩 빼면 표에 적은 벡터만 `ok`로 바뀜
- 사본은 커밋하지 않음

## 확인하지 못한 것

- 구현 코드와 단위·proptest 결과. `bg.v2x.impl`에서 확인
- Linux 결과. 구현 PR의 CI에서 확인
- 실제 `ontology` 정의 파일에서 만든 `ActionDef`. 정의 파일이 아직 없음
- `sha2`, `const-oid`의 `cargo deny check`. 이 저장소에 아직 그 검사가 없음(`bot-guard#10`)
- 승인자가 카드를 실제로 읽고 판단하는지. 해시는 보여 준 내용만 증명함

## 참고한 원문

- 승인을 동작 해시에 묶고, 신뢰된 중개자가 실제 동작으로 화면을 만들고, 에이전트 설명은 신뢰 안 됨으로 표시하는 설계. 바꿔치기 3건 모두 거부이며 저자도 실증이 아닌 정확성 시연으로 적음. 모든 실행이 이 경로를 지난다는 가정이 필요함: https://arxiv.org/html/2606.02668
- JSON 문자열의 결정적 직렬화: https://www.rfc-editor.org/rfc/rfc8785#section-3.2.2.2
- 나머지는 `bg-v2.md`의 「참고한 원문」

## 부록: vectors.json

- 구현 PR이 병합된 뒤에는 `testdata/approval/v2/vectors.json`이 원본. 이 부록은 설계 시점 사본이며 갱신하지 않음

```json
{
"defs":[
  {"action":"create_issue","version":"0123456789abcdef","description":"이슈를 만든다","risk":"medium","revert_kind":"action","revert_action":"close_issue","params":[{"name":"title","type":"string"},{"name":"body","type":"markdown"},{"name":"labels","type":"string_list"},{"name":"zero","type":"int"},{"name":"max","type":"int"},{"name":"min","type":"int"},{"name":"a","type":"int"}]},
  {"action":"block_ip","version":"0123456789abcdef","description":"게이트웨이에서 IP 대역을 만료 시각까지 차단한다","risk":"high","revert_kind":"action_and_expiry","revert_action":"unblock_ip","params":[{"name":"cidr","type":"cidr"},{"name":"ttl","type":"duration"},{"name":"gateway","type":"enum"},{"name":"evidence","type":"object_ref"}]},
  {"action":"post_review_comment","version":"0123456789abcdef","description":"PR에 리뷰 댓글을 올린다","risk":"low","revert_kind":"action","revert_action":"dismiss_review_comment","params":[{"name":"pr","type":"object_ref"},{"name":"head_sha","type":"sha"},{"name":"comments","type":"attachment"},{"name":"summary","type":"markdown"}]}
],
"vectors":[
  {"name":"정상 1명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"정상 2명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSIsImJvYiJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"MQ2MWipS2JXLDXgYfm03GlDQt_9ixNjcElGHJaUqyvYwlzCfiTf8i49KdwVc4FcD7tozVIMoLPE04ipo8kIpAg\"}","now":1800000010,"min_approvers":2,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"params 정의 순서","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImJsb2NrX2lwIiwidGFyZ2V0IjoiMjAzLjAuMTEzLjAvMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIiLCJhcHByb3ZlcnMiOlsiYWxpY2UiLCJib2IiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJjaWRyIjoiMjAzLjAuMTEzLjAvMjQiLCJ0dGwiOjg2NDAwLCJnYXRld2F5IjoiZ3ctMSIsImV2aWRlbmNlIjoiYWxlcnQ6NDIifSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6IjkyYTIwMzAxOThlY2YyYzcxN2QxMDlhN2FjNzA5NzE0YmVlMGQzMDM4OTNiY2U4NWRhMzYyNzkzMGQxZjY0ZjcifQ\",\"sig\":\"yHXI_KHuc4C0qHDT8TlJ216Coc-VStSWZVc7cRsgjaJuK3gHLTpLJjRkT48EuNBELzAU1a6NjlsSmWLOuILCBA\"}","now":1800000010,"min_approvers":2,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"block_ip\",\"version\":\"0123456789abcdef\",\"description\":\"게이트웨이에서 IP 대역을 만료 시각까지 차단한다\",\"risk\":\"high\",\"revert_kind\":\"action_and_expiry\",\"revert_action\":\"unblock_ip\",\"target\":\"203.0.113.0/24\",\"bound_sha\":\"\",\"params\":[{\"name\":\"cidr\",\"type\":\"cidr\",\"value\":\"203.0.113.0/24\"},{\"name\":\"ttl\",\"type\":\"duration\",\"value\":86400},{\"name\":\"gateway\",\"type\":\"enum\",\"value\":\"gw-1\"},{\"name\":\"evidence\",\"type\":\"object_ref\",\"value\":\"alert:42\"}],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"params 정수 경계","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7Inplcm8iOjAsIm1heCI6OTAwNzE5OTI1NDc0MDk5MSwibWluIjotOTAwNzE5OTI1NDc0MDk5MX0sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiI2YjhhMTUxZTQxYzU4ZDRlZTliYmMzNDQ3ZGJlNTNiN2M1NzU4OTI2ZmQzYTFmZmZlNjA3NmMzZjZmNmU5ODVjIn0\",\"sig\":\"2sOOlIaiS-sM9MHCG7tfuyIrECcU-VH3xFALR5qJ2GknzlQe17vjYPQyzWvh-sGEQUobI8ibyKXnIJF0Z4B9AA\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[{\"name\":\"zero\",\"type\":\"int\",\"value\":0},{\"name\":\"max\",\"type\":\"int\",\"value\":9007199254740991},{\"name\":\"min\",\"type\":\"int\",\"value\":-9007199254740991}],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"문자열 이스케이프","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6Iu2VnOq4gCA8Yj4mXCJcXC9cblx04oCof1x1MDAwMSIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoiYTxiPiZjIiwiYm9keSI6IuyyqyDspIRcbuuRmOynuCDspIRcYlxmXHJcdTAwMWYifSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6IjUzOGNiYWMxOTAxNjNlMDg0YWI1MWEzM2E3YjRjOTk4MmQ1ZjJkMDM2NTNkYmE2YzZjZjdjYTBmZGE4NTg5YjQifQ\",\"sig\":\"X1UJK4sdo4ktDpFij5beUGcg5z_zoGGVWwq53gM6cqxDS31c8JaoPpdA0XsQRM91kj4SC9fU9dqpeCX-DjiyCw\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[{\"name\":\"title\",\"type\":\"string\",\"value\":\"a<b>&c\"},{\"name\":\"body\",\"type\":\"markdown\",\"value\":\"첫 줄\\n둘째 줄\\b\\f\\r\\u001f\"}],\"attachments\":[]},\"untrusted\":{\"reason\":\"한글 <b>&\\\"\\\\/\\n\\t \\u0001\"}}"},
  {"name":"정책 승인과 첨부","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiI3NGFmNDExNmE4ZmYzYzczODFjYjgyMWMyYjkwNDlkNDM4YzE3ZTBhMmQ2MWUwNjNiYjBmZjE4MDRmNzhlZGIxIn0\",\"sig\":\"P8BMsIX_tapASBohEZwKLJ9UWQm5iEwwln64nd-Iz8Yyrk7skF1uXsBMLHNq_fWGaGtQOQW9pQ1GihoUeBm7DQ\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"post_review_comment\",\"version\":\"0123456789abcdef\",\"description\":\"PR에 리뷰 댓글을 올린다\",\"risk\":\"low\",\"revert_kind\":\"action\",\"revert_action\":\"dismiss_review_comment\",\"target\":\"pr:bot-loop/bot-guard#24\",\"bound_sha\":\"0123456789abcdef0123456789abcdef01234567\",\"params\":[{\"name\":\"pr\",\"type\":\"object_ref\",\"value\":\"pr:bot-loop/bot-guard#24\"},{\"name\":\"head_sha\",\"type\":\"sha\",\"value\":\"0123456789abcdef0123456789abcdef01234567\"},{\"name\":\"comments\",\"type\":\"attachment\",\"value\":\"comments.json\"},{\"name\":\"summary\",\"type\":\"markdown\",\"value\":\"요약\"}],\"attachments\":[{\"name\":\"comments.json\",\"sha256\":\"4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945\",\"size\":2}]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"params 문자열 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64qQ66awIOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJwMSIsImJ1ZyJdfSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6Ijk3YWEzMWIxNmYxZGQzMDBmZDEzZTA1NGEwMGYzYWM1NWFmNWZlODViNmFmNjgwY2ZhNjI4NDkxODg0NGJkZGQifQ\",\"sig\":\"vrmDx0GHrmECLcEsGYOmA89pSTH9D2bC59ULgi_1Pz2rQxvmFJ9w9q2HGBHklvuuVHq-xsKdsWbXgsmOon3NAQ\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[{\"name\":\"title\",\"type\":\"string\",\"value\":\"느린 엔드포인트\"},{\"name\":\"labels\",\"type\":\"string_list\",\"value\":[\"p1\",\"bug\"]}],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"params 순서 뒤바뀜","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImxhYmVscyI6WyJwMSIsImJ1ZyJdLCJ0aXRsZSI6IuuKkOumsCDsl5Trk5ztj6zsnbjtirgifSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6Ijk3YWEzMWIxNmYxZGQzMDBmZDEzZTA1NGEwMGYzYWM1NWFmNWZlODViNmFmNjgwY2ZhNjI4NDkxODg0NGJkZGQifQ\",\"sig\":\"6O8D-ccFfmd9D2r_qlTXJuSPtnj41OAGHFhhbJwr08AarXC8-JdjSFw6zTFBaiNA3mkO308O4xAbb6q5VvEaAw\"}","now":1800000010,"min_approvers":1,"expect":"ok","card":"{\"template\":1,\"action\":{\"id\":\"create_issue\",\"version\":\"0123456789abcdef\",\"description\":\"이슈를 만든다\",\"risk\":\"medium\",\"revert_kind\":\"action\",\"revert_action\":\"close_issue\",\"target\":\"bot-loop/bot-guard\",\"bound_sha\":\"\",\"params\":[{\"name\":\"title\",\"type\":\"string\",\"value\":\"느린 엔드포인트\"},{\"name\":\"labels\",\"type\":\"string_list\",\"value\":[\"p1\",\"bug\"]}],\"attachments\":[]},\"untrusted\":{\"reason\":\"vector\"}}"},
  {"name":"필드 변조","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyRCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"card_sha256 변조","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6IjAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"card_template 변조","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoyLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"action_type_version 변조","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiJmZWRjYmE5ODc2NTQzMjEwIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"v1 접두사로 서명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"7U-ks1gPNdU5mNK7N0LFXasdxJxYSOUc1ehZ3lOsvmkS5L7tDc_eptBRVGcR9txNTFuvy43OXNyBbWZaN11SCQ\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"봉투 버전 1","envelope":"{\"v\":1,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"7U-ks1gPNdU5mNK7N0LFXasdxJxYSOUc1ehZ3lOsvmkS5L7tDc_eptBRVGcR9txNTFuvy43OXNyBbWZaN11SCQ\"}","now":1800000010,"min_approvers":1,"expect":"unsupported_version","card":""},
  {"name":"만료","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800003600,"min_approvers":1,"expect":"expired","card":""},
  {"name":"승인자 부족","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":2,"expect":"too_few_approvers","card":""},
  {"name":"payload 모르는 필드","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJleHRyYSI6MSwicHJvcG9zYWxfaWQiOiJwcm9wLTAwMDEiLCJhY3Rpb24iOiJjcmVhdGVfaXNzdWUiLCJ0YXJnZXQiOiJib3QtbG9vcC9ib3QtZ3VhcmQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIiLCJhcHByb3ZlcnMiOlsiYWxpY2UiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6e30sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"tfshgLRMkjymAICMrMxDTJmR4iDwxmNz06lQvUzROKPOt4ICWMt_P9Pm7QbBWQvxJd7j6ZtX-9JzDb0XyTolAg\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"payload 필드 누락","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"-lYLS13toPlpZI0AUNAU0yLA7Fk1YxB1E7t932ikVzEyTJgO_4I0cUjOlQZcRr-zurcgokyWMeOVAF6b1hgvCA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"card_sha256 누락","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxfQ\",\"sig\":\"WQO39zbLvuY3lJT0fbKJKBjdRcN0LXICasOuVk5t_zmLaCPZOOqsjQ6nNJWi6Ft7tdn5rXGS74iyH0OjQ4fDAw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"card_template 누락","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"FTF9CenOhacuFZLA04C8iW8toTswBDF842rW56W9y6YIdyOJlWTL2O6gyUsnKr1ZV-4ox_qTzlm5S_sczN1fAw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"action_type_version 누락","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsInBhcmFtcyI6e30sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"-tAxBz826KCnQ0RdboX_C2IioU2scKcRg179o7USD0ULV61hmzcfe8i7Lvw8KmEnIY81eWbcP_todL2ZoxqYBA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"보강 전 13개 필드","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"attachments 모르는 필드","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjIsInVybCI6IngifV0sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiNzRhZjQxMTZhOGZmM2M3MzgxY2I4MjFjMmI5MDQ5ZDQzOGMxN2UwYTJkNjFlMDYzYmIwZmYxODA0Zjc4ZWRiMSJ9\",\"sig\":\"ZeFiWmvLBo6eJSyicndMGs1t4eG4SY3n9sDAZTzp37oyNIFypXLkR3GCptjT3F_0L7-DaMxdTUJnHNj5Z5l6Bw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 중복 키","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjEsImEiOjJ9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"lQIVyWhQDNG10XQB5Xov-ZunBufa8SoNrQx3MdzNh36WlSMTQH2HPWqqPeC5EYCtccrdxXiTNVhK77WO31rpDg\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 소수","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjEuMH0sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"COEykzJRiFCKEl6rBsbxrr_-qZnMgF7Mqwd9NCu3EM5ShlLuKUmJ-91yrsBNS40fFF0mJgWl5RUeNjafvpZxCA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 지수","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjFlM30sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"bDoWMo_9StfIfmOv54iC_74oNqDe6_zlxBqnJEUldUlSm5lT6W_PsIG7c9NTowdlBWfpU2ISuxwKLFdUdjBRDA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 음의 영","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOi0wfSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"faxDD-QZjaqJ08Fnz56d1GGuL3tD85TfHZRjy6vg6coQpO40F3FzVP_Gh5z6ZV4eeJi9EBjsEMhdKmTS0DBhBA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 불리언","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOnRydWV9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"LqGxszg1nocNlMpZXWpJ5IlyOpWBDxJAQrMD9rf-sQAqNYsXyCAIsJI6NKWZjyIhU-I75UCj1Yb_a5qzTOojBQ\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params null","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOm51bGx9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"tLdhjgWJP0WmAA0JpE8KUU7bTODSXsVdfD7XEQLH3oXc0B2ADlWDLcTj76An5NCdqjlFDrMRMYhlxXNJHmGqBA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 중첩","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOnt9fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"ry6JHOZe4YENWSEwc29ugiHSaNj-gALKsqF5L7M2eKwtk0UuKrqG5HLoL7nUx4SqowzH0AFSPCHAxpAlzgs2Ag\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 배열 숫자 섞임","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64qQ66awIOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJwMSIsMV19LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiOTdhYTMxYjE2ZjFkZDMwMGZkMTNlMDU0YTAwZjNhYzU1YWY1ZmU4NWI2YWY2ODBjZmE2Mjg0OTE4ODQ0YmRkZCJ9\",\"sig\":\"PknHn6FXUuU35YKTQNjdzb5_wdu6Arm8gnZML28VAWWA3wTgB5tHggs8PZQOjbsZ_C42mvXL2tipLBUpL4gODA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 배열 null","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64qQ66awIOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJwMSIsbnVsbF19LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiOTdhYTMxYjE2ZjFkZDMwMGZkMTNlMDU0YTAwZjNhYzU1YWY1ZmU4NWI2YWY2ODBjZmE2Mjg0OTE4ODQ0YmRkZCJ9\",\"sig\":\"LIieOKjnAJQh3H-ujC8d5SoESPILHt__GHsXzRMeehWvZNCoMcTLmCpJkNps_KBvxoQpOKGsby1f56JGYmXFAg\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 배열 중첩","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64qQ66awIOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJwMSIsWyJidWciXV19LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiOTdhYTMxYjE2ZjFkZDMwMGZkMTNlMDU0YTAwZjNhYzU1YWY1ZmU4NWI2YWY2ODBjZmE2Mjg0OTE4ODQ0YmRkZCJ9\",\"sig\":\"9bXEqxPmZJSbO1fHwt1-cQ9HC65_3q2SnDtLYsKU7GhhRRcfrXUCEwb5uJl1ThUlpmbK44WHErjtsklnem32Dw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 정수 범위 밖","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjkwMDcxOTkyNTQ3NDA5OTJ9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"3GYiZb2Wp4oeTVSC98VSSk91A2u4TDb5Qm9AhWs_Vc7n8_61O5uFR21ljaPKjN8eeqnkQYK9JyKujZwgajxUCQ\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"params i64 밖","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjkyMjMzNzIwMzY4NTQ3NzU4MDh9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"l144RDtDgKPrxAoxx6ahflYCq1gsddjxG5eGVdRnW5JWxp7ZpokdPd1ggyZY2HZBAk8n-s_qyvoqI3OCM-6iAA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"params 빈 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImxhYmVscyI6W119LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiY2VhMDA5Mjk0ZTllNzdlZTMwNzEzMzgzYWQ1MGM2YmYwMGEwMDUxNTA4NzVkYjRlOGRhZjM1YTU0OWFiZDA1OCJ9\",\"sig\":\"C1snhmlKmeO5f54S1YHqi4cd_bEODxBvKmuo6F9btfzBouLxKYUrbi1O0ft4wppzxqYUcQkOqU_uanPsUbahBA\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"params 배열 빈 요소","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImxhYmVscyI6WyJwMSIsIiJdfSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6IjY2NzgzODA3NTljNTJhN2Y1YjFiZTFmODM5MWJlOWEzMzVmNmNiMzk0YmJlNzZkMTA3Y2VjNjc5Y2I1OTJkOGMifQ\",\"sig\":\"BSxWZ25FXI3KlU-2UcQ1kWojixNumrFvVwtKz8tIURgVY4cRAGP201ZgF5jhFC1V3iIfEox2taKIpq-RDTMADQ\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"params 배열 중복 요소","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImxhYmVscyI6WyJwMSIsInAxIl19LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiMzFlMjRiZWU4MjhiOWQ0ZjFmZTk4MWNhZWUzNjBjN2M5MzEzYmMzZDliZmRjN2YxNTlmNzViMjk5ZWQ2MzFlMCJ9\",\"sig\":\"NR_m3BJi44vsFPxKNtO35OkCL4sf0jdMH_uQ_xcQemP5JOEVPOiMptto7_Xmnj_Jpb5biyHK-g5-m3hWjRFYAA\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"params 배열 줄바꿈 요소","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImxhYmVscyI6WyJwMVxuYnVnIl19LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiODkzZDJhOGE3NTRkOGM4OTBkMTEwY2ZmMDkxYmE3ZTM2NTY4YTQwZmUxZThiMTU2OTI2ZjU3OWFiMDUyZWJjMCJ9\",\"sig\":\"p_RO0RVpOUd9K6yc9bHZCkeqMIxnwgtrboeJq1gso3WA1JN5q3Ko8OKpu7A-I2eyZ5kmJG6bhNBUo_IMn7pTBA\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"action_type_version 형식","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5QUJDREVGIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"1knwAd6XtUHV77CKr3JNCcggs6Ic5-z3BGSMaOeKynJjTTRbA5IxYGX9A10c2i5mxf59rrEIS0P-hXrfUbEXBQ\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"card_template 2","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoyLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"1Rbv6nCllOVBdP6mZvd8nLvsJvKJPcogXuA4iGC8kJX54cvLuQAv1K5MaF52wafxDZOCHMs9Tv8ElKxeNUNPAQ\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"card_sha256 대문자","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6IkQzQTQwRjhBMDBFOUExRTkwOTMzMzc0NkFDM0I2OThDMUM1N0NFRDI1MUVCQzc2QzNEQUFDRjY1MjFEMjI0OTMifQ\",\"sig\":\"XiB04uwX9K0t88Cs1E8msGa2ZSDotikaMM44-FoVeoHp-xatU4qKAO4oPfrrQISzJONKbHVwbFRvjcy1MipUBg\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"정책 승인 버전 불일치","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QGZlZGNiYTk4NzY1NDMyMTAiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiI3NGFmNDExNmE4ZmYzYzczODFjYjgyMWMyYjkwNDlkNDM4YzE3ZTBhMmQ2MWUwNjNiYjBmZjE4MDRmNzhlZGIxIn0\",\"sig\":\"WhO_jiBQOTW1vFQ_o5ikHvERUSKX8fGpc5Md7IKAw9cN9MU9GfZTF7KPzVhjTPw_BD6pl33W2EPEbpzzQz_FBg\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"정책 승인 금지 액션","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJwb2xpY3k6Y3JlYXRlX2lzc3VlQDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6e30sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"eNemDQaNd9OJuh-aP1HTBlEc4EhMY0ByOMzv9CJXlKKzBVlGQJza2OKZ5gjH8QVGRUm8XC1qy1JzofFapodDAw\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field","card":""},
  {"name":"모르는 정의 버전","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiJmZWRjYmE5ODc2NTQzMjEwIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"m0o0ULMTTaa9xfpyGk8z_8Bvi3wWdEB8cRlHTpW2ANOSZa9cOImdKpkKLIJC6dnSut28xNJHyPsfPw3nJWP2CA\"}","now":1800000010,"min_approvers":1,"expect":"unknown_action_type","card":""},
  {"name":"카드 뒤 params 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64uk66W4IOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJwMSIsImJ1ZyJdfSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6Ijk3YWEzMWIxNmYxZGQzMDBmZDEzZTA1NGEwMGYzYWM1NWFmNWZlODViNmFmNjgwY2ZhNjI4NDkxODg0NGJkZGQifQ\",\"sig\":\"ruKP-W0QlExdXTQSANXJybLXVdZX0bBB9SZt-OGQMgCGU_iBYUdgvxVmmDpleShhvpyZtoHczokVkkmlg7sOAQ\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드 뒤 배열 순서 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoi64qQ66awIOyXlOuTnO2PrOyduO2KuCIsImxhYmVscyI6WyJidWciLCJwMSJdfSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6Ijk3YWEzMWIxNmYxZGQzMDBmZDEzZTA1NGEwMGYzYWM1NWFmNWZlODViNmFmNjgwY2ZhNjI4NDkxODg0NGJkZGQifQ\",\"sig\":\"lRjP1TRokQ2S2Cdc87ehkqumPD1IUyfbh2T_0COS-TvqlyKz3oIZEZaoyA6jyzoGQlpS8-dFDjKsg_k9qVwyBA\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드 뒤 target 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL29udG9sb2d5IiwicmVhc29uIjoidmVjdG9yIiwiYm91bmRfc2hhIjoiIiwiYXBwcm92ZXJzIjpbImFsaWNlIl0sImFwcHJvdmVkX2F0IjoxODAwMDAwMDAwLCJleHBpcmVzX2F0IjoxODAwMDAzNjAwLCJub25jZSI6IjAwMTEyMjMzNDQ1NTY2Nzc4ODk5YWFiYmNjZGRlZWZmIiwidHJhY2VwYXJlbnQiOiIwMC0wYWY3NjUxOTE2Y2Q0M2RkODQ0OGViMjExYzgwMzE5Yy1iN2FkNmI3MTY5MjAzMzMxLTAxIiwiYWN0aW9uX3R5cGVfdmVyc2lvbiI6IjAxMjM0NTY3ODlhYmNkZWYiLCJwYXJhbXMiOnt9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"4DhXHmTpXTY7jB3EGvYmqLltRiF6_Z6cYytmDcJDShoxg-5DkvFeJSq7sV4U8_YAGWMbD3Jl2XktTISxzrv2AA\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드 뒤 bound_sha 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiJmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmIiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiI3NGFmNDExNmE4ZmYzYzczODFjYjgyMWMyYjkwNDlkNDM4YzE3ZTBhMmQ2MWUwNjNiYjBmZjE4MDRmNzhlZGIxIn0\",\"sig\":\"VUYXxtJZOcRNruu271oIPTkLSaabUE9vGboVNcUMYsNWOw7dZagf1ilGBxgwWtOFEE8w0UW-50M4hrR4xBsdCA\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드 뒤 첨부 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiMDAwMDAwMDA4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiI3NGFmNDExNmE4ZmYzYzczODFjYjgyMWMyYjkwNDlkNDM4YzE3ZTBhMmQ2MWUwNjNiYjBmZjE4MDRmNzhlZGIxIn0\",\"sig\":\"7Tx0_J0vrycq7d3mHlkJdy6JgtPEsLbe0LKb9A0Dm-xQXcFc4F2hG6i0xCXf99Ylcfo_obMao9YZZ4npsNofBQ\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드 뒤 reason 변경","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6Im90aGVyIiwiYm91bmRfc2hhIjoiIiwiYXBwcm92ZXJzIjpbImFsaWNlIl0sImFwcHJvdmVkX2F0IjoxODAwMDAwMDAwLCJleHBpcmVzX2F0IjoxODAwMDAzNjAwLCJub25jZSI6IjAwMTEyMjMzNDQ1NTY2Nzc4ODk5YWFiYmNjZGRlZWZmIiwidHJhY2VwYXJlbnQiOiIwMC0wYWY3NjUxOTE2Y2Q0M2RkODQ0OGViMjExYzgwMzE5Yy1iN2FkNmI3MTY5MjAzMzMxLTAxIiwiYWN0aW9uX3R5cGVfdmVyc2lvbiI6IjAxMjM0NTY3ODlhYmNkZWYiLCJwYXJhbXMiOnt9LCJhdHRhY2htZW50cyI6W10sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiZDNhNDBmOGEwMGU5YTFlOTA5MzMzNzQ2YWMzYjY5OGMxYzU3Y2VkMjUxZWJjNzZjM2RhYWNmNjUyMWQyMjQ5MyJ9\",\"sig\":\"rY0dv2fNOygn3rDYCSjQdaU_iVcHl0JQoun35szozm1-BitNU7hB3igRtfcTQKC5eagf8eprZl7XjjFoWiuaCg\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드의 되돌리기 표시 불일치","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6Ijc3NTlhNWI3MzU5ODVkZjgxNjRlZmJlZmQyYTUyZjk3ZjAwOGVkNTFkNTgxOGI3ZTEzMGQ4YmZmOGI3MjM5MmMifQ\",\"sig\":\"j-Uv2BxmxuBAFMgZ8xPIzt78ph3C24t38dZQvv2R5ALoGmLIUraaEV5FZrjsr32LCzORUdaLrCNnI46CaNQaDA\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"카드의 위험도 표시 불일치","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQ3OTAxYzU1ZDNkMDc5YzhiMDU3NGU2OTY1MmNjMDNkNTE1MDBjZjFjNDAxYWMwNGEzMmM5ZmJkYjFiOGExNGQifQ\",\"sig\":\"lM-sFfSOcpkCWj9sZU0xpYSOyOjjKlUSciTt8KfxbJXPsHd5G3ZAxDr8U29kwQlzuIoXpqstCePeOhtOVkzCCA\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"정의에 없는 파라미터","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImZvcmNlIjoieWVzIn0sImF0dGFjaG1lbnRzIjpbXSwiY2FyZF90ZW1wbGF0ZSI6MSwiY2FyZF9zaGEyNTYiOiJkM2E0MGY4YTAwZTlhMWU5MDkzMzM3NDZhYzNiNjk4YzFjNTdjZWQyNTFlYmM3NmMzZGFhY2Y2NTIxZDIyNDkzIn0\",\"sig\":\"iovO23EtzILP9swXTEmXY7InWvNKEwqdLIdSrbtgjJALavI3hQhLeS0RTnfZXRQJRUsHZJR2OBErU25p-uEuCw\"}","now":1800000010,"min_approvers":1,"expect":"card_mismatch","card":""},
  {"name":"해석 불가 payload와 위조 서명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"bm90IGpzb24\",\"sig\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature","card":""},
  {"name":"봉투 모르는 필드","envelope":"{\"alg\":\"none\",\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"sig\":\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_envelope","card":""},
  {"name":"봉투 배열","envelope":"[2,\"bot-approval-test\",\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdLCJjYXJkX3RlbXBsYXRlIjoxLCJjYXJkX3NoYTI1NiI6ImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMifQ\",\"viVCIW_lzzJ4TYyx-BFPX-l-H5XY_Ixh7Ztr1TAJpIOGum-g7k4g-RiilXIls24_Gtwt4NZeRVRnG-AePrCDCA\"]","now":1800000010,"min_approvers":1,"expect":"malformed_envelope","card":""},
  {"name":"payload 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"WyJwcm9wLTAwMDEiLCJjcmVhdGVfaXNzdWUiLCJib3QtbG9vcC9ib3QtZ3VhcmQiLCJ2ZWN0b3IiLCIiLFsiYWxpY2UiXSwxODAwMDAwMDAwLDE4MDAwMDM2MDAsIjAwMTEyMjMzNDQ1NTY2Nzc4ODk5YWFiYmNjZGRlZWZmIiwiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsIjAxMjM0NTY3ODlhYmNkZWYiLHt9LFtdLDEsImQzYTQwZjhhMDBlOWExZTkwOTMzMzc0NmFjM2I2OThjMWM1N2NlZDI1MWViYzc2YzNkYWFjZjY1MjFkMjI0OTMiXQ\",\"sig\":\"UfdZ_lS-ctgPsWbXl7d2B9NqG8fv_VIoyvYw8RrARiXwMeuggeAlLDPeVLITpStA_7j6O3J17QjZVKX5pyM1AA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""},
  {"name":"attachments 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOltbImNvbW1lbnRzLmpzb24iLCI0ZjUzY2RhMThjMmJhYTBjMDM1NGJiNWY5YTNlY2JlNWVkMTJhYjRkOGUxMWJhODczYzJmMTExNjEyMDJiOTQ1IiwyXV0sImNhcmRfdGVtcGxhdGUiOjEsImNhcmRfc2hhMjU2IjoiNzRhZjQxMTZhOGZmM2M3MzgxY2I4MjFjMmI5MDQ5ZDQzOGMxN2UwYTJkNjFlMDYzYmIwZmYxODA0Zjc4ZWRiMSJ9\",\"sig\":\"hmgD_6S4nwbEf_IRlgTHmgSXYo_mkLoQ1wtYw-LP26X6u26RhcL99GChtivha20Xc2ry-LHzuMNRsOPLKBe6Bw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload","card":""}
]
}
```
