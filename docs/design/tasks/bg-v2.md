# 승인 문서 v2 검증 계약 (bg.v2)

- 이슈: #24. 짝이 되는 발급 쪽: `bot-loop/bot-approval#12`, 그 계약 `bot-approval` 저장소 `docs/design/tasks/ba-v2.md`
- 형식, 필드 규칙, 오류 코드는 `ba-v2.md`와 같음. 한쪽만 바꾸지 않음
- 근거: 온톨로지 서비스 결정 기록 ADR-0003의 「승인 문서 v2만 운영」, `ontology` 저장소 `docs/design/action-types.md`의 「승인 문서와의 관계」
- 대상 작업: `bg.v2.impl`(구현), `bg.v2.verify`(검증)
- 기준 코드: main 8eb1491의 `src/approval/`

## 목표

- `approval::verify`가 v2 승인 문서만 받음
- v1 검증 코드, v1 벡터, README 「승인 문서 형식 v1」 절 삭제
- 공유 벡터 원본은 `testdata/approval/v2/vectors.json`. `bot-approval`은 이 파일을 복사해 같은 봉투가 나오는지 확인
- 서명자(Go)와 검증자(Rust)가 갈릴 수 있는 곳(숫자, 중복 키, 배열로 쓴 객체)은 한 가지 해석만 남기고 나머지는 거부

## 범위 밖

| 일 | 맡는 작업 |
|---|---|
| `(action, action_type_version)` 허용 목록 | `bot-guard#4` |
| 정의에 없는 파라미터 거부, 파라미터별 형식·범위 확인 | `bot-guard#4`의 `execute` 단계 규칙 |
| `target`과 정의의 `target.param` 값 일치 확인 | `bot-guard#4`. 검증기는 정의를 몰라 확인할 수 없음 |
| 첨부 바이트의 SHA-256·크기 비교 | `bg.attach` |
| nonce 1회 실행 | 실행기 저장소 작업 |
| 정책 승인(`policy:…`) 문서 실행 거부 | `bot-guard#4`. 아래 「정책 승인」 |
| 첨부 파라미터 값과 `attachments[].name` 일치 확인 | `bot-guard#4`, `bg.attach` |
| 서명 발급 | `bot-approval#12` |

- `guard.toml` 형식과 `src/config.rs`는 그대로

## 형식

### 봉투

```json
{"v":2,"key_id":"bot-approval-2027-01","payload":"<base64url 무패딩>","sig":"<base64url 무패딩 64바이트>"}
```

- 전체 길이 상한 16384바이트(v1과 같음). 뒤에 붙은 JSON 공백도 길이에 포함
- 서명 대상: `b"bot-loop/approval/v2\0"` + base64url을 푼 payload 바이트 그대로. 정규화 없음
- 봉투 필드는 4개 모두 필수. 모르는 필드, 중복 키, 뒤에 붙은 비공백 바이트, 패딩, 비정규 꼬리 비트 거부
- `key_id`가 17바이트면 payload는 최대 12180바이트, 64바이트면 12144바이트. 큰 값은 첨부로 뺌

### payload

13개 필드 모두 필수. 앞의 10개는 v1과 규칙이 같고 `approvers`에 정책 승인 규칙을 더함.

| 필드 | 타입 | 규칙 |
|---|---|---|
| `proposal_id` | 문자열 | 1~128바이트, 제어 문자 없음 |
| `action` | 문자열 | `^[a-z][a-z0-9_]{0,63}$` |
| `target` | 문자열 | 1~1024바이트, 제어 문자 없음 |
| `reason` | 문자열 | 0~4096바이트 |
| `bound_sha` | 문자열 | 빈 문자열 또는 소문자 16진 40자·64자 |
| `approvers` | 문자열 배열 | 1~16개, 각 1~128바이트, 제어 문자와 쉼표 없음, 서로 다름. `policy:`로 시작하는 값은 아래 「정책 승인」 |
| `approved_at` | 정수 | Unix 초(UTC), 0 초과 |
| `expires_at` | 정수 | `approved_at` 초과, `approved_at + max_ttl_secs` 이하 |
| `nonce` | 문자열 | 소문자 16진 32자 |
| `traceparent` | 문자열 | 빈 문자열 또는 `00-<32hex>-<16hex>-<2hex>` |
| `action_type_version` | 문자열 | 소문자 16진 16자 |
| `params` | 객체 | 0~32개. 아래 「params」 |
| `attachments` | 객체 배열 | 0~8개. 아래 「attachments」 |

- 검증자는 필드 순서와 공백을 따지지 않음. 서명자는 벡터와 바이트가 같아야 하므로 위 표 순서, 공백 없는 JSON으로 씀

### 정책 승인

- 승인자 문자열: `policy:<action>@<action_type_version>`
- `policy:`로 시작하는 승인자가 하나라도 있으면 셋을 모두 만족해야 함. 어기면 `invalid_field`(`approvers`, `policy`)
  - 승인자가 정확히 한 명
  - `action`이 `post_review_comment`. 코드 상수로 두고 설정으로 늘리지 않음
  - 문자열이 문서의 `action`, `action_type_version`으로 만든 값과 같음
- `min_approvers = 1`이면 정책 승인 하나로 승인자 수 검사를 통과함. 이 액션의 실행기는 게시기이므로 `bot-guard#4`는 `policy:` 승인자가 있는 문서를 실행하지 않고, `post_review_comment`를 허용 목록에 넣지 않음

### params

- 0~32개. 없으면 `{}`
- 키: `^[a-z][a-z0-9_]{0,63}$`. 중복 키는 `malformed_payload`
- 값은 두 종류만 허용

| 값 | 규칙 | Rust |
|---|---|---|
| 문자열 | 0~8192바이트. 줄바꿈과 제어 문자 허용(`markdown` 파라미터) | `ParamValue::Text(String)` |
| 정수 | -9007199254740991~9007199254740991 | `ParamValue::Int(i64)` |

- `null`, 불리언, 배열, 객체, 소수, 지수 표기, `-0`, i64 밖의 정수는 `malformed_payload`
- i64 안에서 위 범위를 벗어난 정수는 `invalid_field`(`int_range`)
- 선택 파라미터가 없으면 키를 뺌. `null`로 채우지 않음
- 서명자는 액션 유형 정의의 파라미터 순서대로 씀. 검증자는 순서를 확인하지 않고 이름으로 찾음
- 정수 범위는 RFC 8259 6절이 구현끼리 값이 일치한다고 적은 범위
- 문자열 상한 8192바이트는 `post_review_comment`의 `summary`(8KiB)에 맞춘 값
- `duration`은 초 단위 정수, `attachment`는 `attachments[].name`과 같은 문자열, 나머지 타입은 `int`만 정수이고 모두 문자열(`ba-v2.md`)

배열 파라미터의 빈자리.

- `action-types.md`의 `create_issue.labels`(enum 배열)와 `mute_alert.matchers`(문자열 배열)를 담을 값 종류가 v2에 없음. `ba-v2.md`도 배열을 거부함
- 두 액션을 정의하는 작업(`on.actions`) 전에 정할 일: 문자열 배열을 v2 값으로 더하거나, 정의에서 배열을 쓰지 않음
- 더하기로 하면 `ParamValue`, 벡터, `ba-v2.md`를 함께 바꿈. 한쪽만 배열을 받으면 같은 문서에 두 검증기의 판정이 갈리므로 이번 구현에는 넣지 않음

### attachments

```json
[{"name":"body.md","sha256":"<소문자 16진 64자>","size":3}]
```

| 필드 | 규칙 |
|---|---|
| `name` | `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`, 서로 다름. 경로 구분자를 쓸 수 없음 |
| `sha256` | 소문자 16진 64자 |
| `size` | 정수 1~1048576(1MiB) |

- 0~8개. 없으면 `[]`
- 요소의 세 필드 모두 필수, 모르는 필드 거부
- 1MiB는 지금 가장 큰 정의(`create_issue`의 `body` 64KiB)보다 넉넉하게 잡은 형식 상한. 파라미터별 상한은 정의가 더 좁게 둠

## 공개 인터페이스

`src/approval/mod.rs`에서 내보내는 이름. `verify`의 모양과 `Verified`, `ApprovalError`는 그대로.

```rust
pub const DOMAIN: &[u8] = b"bot-loop/approval/v2\0";
pub const MAX_ENVELOPE_BYTES: usize = 16 * 1024;
pub const MAX_ATTACHMENT_BYTES: i64 = 1024 * 1024;
pub const MAX_SAFE_INT: i64 = (1 << 53) - 1;

pub enum ParamValue { Text(String), Int(i64) }

#[serde(deny_unknown_fields)]
pub struct Attachment { pub name: String, pub sha256: String, pub size: i64 }

#[serde(deny_unknown_fields)]
pub struct Approval {
    // v1과 같은 10개 필드, 이어서
    pub action_type_version: String,
    pub params: BTreeMap<String, ParamValue>,
    pub attachments: Vec<Attachment>,
}

pub fn verify(envelope_bytes: &[u8], cfg: &ApprovalConfig, now_unix: i64)
    -> Result<Verified, ApprovalError>;
```

- 새 타입 모두 `Debug, Clone, PartialEq, Eq`
- `Verified`를 만드는 곳은 `verify` 하나. 서명 전 payload를 돌려주는 함수나 v1·v2를 고르는 인자를 두지 않음

### 해석 규칙

- `json::parse<T>`(기존 `parse_json`을 옮김)는 맨 위 값이 `{`로 시작하는 객체일 때만 받음
  - serde derive로 만든 구조체는 JSON 배열도 필드 순서대로 받음. 지금 main은 봉투와 payload를 배열로 써도 통과함(v1 코드에서 실행해 확인)
  - 배열에는 필드 이름이 없어 모르는 필드 검사가 돌지 않고, Go 구조체 해석과도 결과가 갈림
  - 방법: `visit_map`만 구현한 `ObjectOnly<T>`로 감싸고 `serde::de::value::MapAccessDeserializer`로 `T`에 넘김. `attachments` 요소도 같은 포장을 씀
- `params`는 `serde_json::Map`이나 `Value`로 받지 않음. 둘 다 중복 키의 앞 값을 조용히 버림. `BTreeMap`에 넣으면서 이미 있는 키면 오류를 내는 visitor를 직접 둠
- `ParamValue`는 `visit_str`, `visit_i64`, `visit_u64`만 구현. `visit_f64`가 없어 소수·지수·`-0`은 타입 오류가 됨. `visit_u64`는 i64로 못 바꾸면 오류
- `flatten`과 `serde(default)`를 쓰지 않음. `deny_unknown_fields`는 `flatten`과 함께 쓰는 것을 지원하지 않음
- `serde_json`의 `arbitrary_precision`과 `preserve_order` 기능을 켜지 않음. 의존성 추가 없음, `unsafe` 없음

## 검사 순서와 오류

앞 단계에서 실패하면 뒤 단계를 돌리지 않음. 오류 변형과 코드는 v1과 같고 새 변형을 만들지 않음.

| 순서 | 검사 | 오류 코드 |
|---|---|---|
| 1 | 봉투 길이 | `too_large` |
| 2 | 봉투 JSON, 모르는 필드, 중복 키 | `malformed_envelope` |
| 3 | `v == 2` | `unsupported_version` |
| 4 | `key_id`가 설정에 있음 | `unknown_key` |
| 5 | `sig` base64와 길이, 이어서 `payload` base64 | `malformed_signature`, `malformed_envelope` |
| 6 | v2 접두사로 `verify_strict` | `bad_signature` |
| 7 | payload JSON, 타입, 모르는 필드, 중복 키, i64 밖의 정수 | `malformed_payload` |
| 8 | 필드 규칙 | `invalid_field` |
| 9 | `approved_at <= now + clock_skew_secs` | `not_yet_valid` |
| 10 | `now < expires_at` | `expired` |
| 11 | 승인자 수 | `too_few_approvers` |

`invalid_field`에 더하는 `field`와 `reason`. 기존 필드 검사 뒤에 표 순서로 돎.

| field | reason |
|---|---|
| `action_type_version` | `format` |
| `params` | `count`, `name`, `length`, `int_range` |
| `attachments` | `count`, `name`, `duplicate`, `sha256`, `size` |
| `approvers` | `policy` |

- `policy` 검사는 `action_type_version` 형식을 확인한 뒤라 맨 끝
- 위반이 둘 이상이면 코드는 두 저장소가 같고, `params` 안에서 먼저 걸리는 항목은 다를 수 있음(Rust는 이름순, Go는 적힌 순서)

### 실패 때 동작

- 모든 오류는 실행 거부. 기본값으로 채우거나 v1로 다시 시도하지 않음
- `verify`는 부수 효과가 없음. 같은 입력과 시각이면 같은 결과
- 호출자는 `code()`를 기록에 남김. `malformed_*`의 상세 문구는 라이브러리 버전에 따라 바뀌므로 비교하지 않음
- 어떤 입력에도 패닉하지 않음

### v1 문서가 거부되는 자리

- 봉투가 `"v":1`이면 3단계에서 `unsupported_version`
- 공격자가 `v`만 2로 고치면 6단계에서 `bad_signature`. 봉투의 `v`는 서명되지 않으므로 접두사가 실제 방어선
- v1 필드 10개만 담아 v2 접두사로 서명하면 7단계에서 `malformed_payload`

## 파일별 변경

| 파일 | 변경 |
|---|---|
| `src/approval/mod.rs` | `DOMAIN`, `v` 검사, 새 상수·타입·필드, 문서 주석을 v2로 수정. `parse_json` 제거 |
| `src/approval/json.rs` | 새 파일. `ObjectOnly<T>`, `parse<T>` |
| `src/approval/params.rs` | 새 파일. `ParamValue`, `MAX_SAFE_INT`, `params` 해석 |
| `src/approval/envelope.rs` | `json::parse` 사용 |
| `src/approval/fields.rs` | 새 필드 규칙, 정책 승인 규칙과 허용 액션 상수. `valid_action`은 `params` 키와 규칙이 같으므로 `valid_name`으로 바꿔 함께 씀. 주석의 v1 표기 수정 |
| `src/approval/error.rs` | 변경 없음 |
| `src/approval/tests.rs` | 도우미를 v2로 바꾸고 아래 테스트 추가. `버전_2`는 `버전_1과_3_거부`로 바꿈 |
| `tests/common/mod.rs` | 봉투의 `v`를 2로 수정 |
| `tests/approval_vectors.rs` | v2 경로, 벡터 이름 목록 고정, 모듈 주석의 이슈 번호를 `bot-approval#12`로 |
| `tests/approval_proptest.rs` | 새 필드를 넣은 왕복, 임의 `params` 테스트 |
| `testdata/approval/v1/vectors.json` | 삭제 |
| `testdata/approval/v2/vectors.json` | 추가. 부록에서 꺼냄 |
| `README.md` | 아래 「README 변경」 |

- 테스트에 `approval/v1` 문자열을 그대로 쓰면 완료 조건의 grep에 걸림. v1 접두사는 `concat!("bot-loop/approval/", "v1\0").as_bytes()`로 만듦

### README 변경

- 「승인 문서 형식 v1」 절을 「승인 문서 형식 v2」로 교체. 내용은 이 문서의 「형식」, 「검사 순서와 오류」, 「v1 문서가 거부되는 자리」. `guard.toml` 설정 부분은 유지
- 폴더 표의 벡터 경로와 이슈 번호를 `testdata/approval/v2/vectors.json`, `bot-approval#12`로 수정
- 「다른 저장소와 연결」의 서명 발급 이슈를 `bot-loop/bot-approval#12`로 수정
- 「확인한 것과 못 한 것」을 구현 뒤 실제로 돌린 결과로 수정

## 안전장치와 테스트

안전장치를 빼면 아래 테스트가 실패해야 함. 단언은 오류 코드까지 비교하고 `is_err()`로 줄이지 않음.

| 안전장치 | 빼는 방법 | 실패해야 하는 테스트(`src/approval/tests.rs`) | 벡터 |
|---|---|---|---|
| 서명 확인 전 payload 해석 금지 | 7단계를 6단계 앞으로 옮김 | `서명_전에는_payload를_해석하지_않는다` | 해석 불가 payload와 위조 서명 |
| 모르는 필드 거부(봉투) | `Envelope`의 `deny_unknown_fields` 삭제 | `봉투_모르는_필드` | 봉투 모르는 필드 |
| 모르는 필드 거부(payload) | `Approval`의 `deny_unknown_fields` 삭제 | `payload_모르는_필드` | payload 모르는 필드 |
| 모르는 필드 거부(첨부) | `Attachment`의 `deny_unknown_fields` 삭제 | `첨부_모르는_필드` | attachments 모르는 필드 |
| v1 접두사 거부 | `DOMAIN`을 v1로 되돌리거나 v1 접두사도 허용 | `v1_접두사로_서명한_v2_봉투_거부` | v1 접두사로 서명 |
| v1 버전 거부 | 3단계에서 1도 허용 | `버전_1과_3_거부` | 봉투 버전 1 |
| 객체만 허용 | `ObjectOnly` 제거 | `봉투_배열_거부`, `payload_배열_거부`, `첨부_요소_배열_거부` | 봉투 배열, payload 배열, attachments 배열 |
| `params` 중복 키 거부 | 중복 확인 삭제 | `params_중복_키` | params 중복 키 |
| 정책 승인 제한 | 액션 이름 비교 삭제 | `정책_승인_금지_액션` | 정책 승인 금지 액션 |

- `v1_접두사로_서명한_v2_봉투_거부`의 payload는 v2로 유효해야 함. v1 필드만 있으면 접두사 검사를 빼도 7단계에서 거부돼 테스트가 아무것도 잡지 못함
- `봉투_배열_거부`, `payload_배열_거부`, `첨부_요소_배열_거부`의 배열은 요소 수·타입·서명이 모두 맞아야 함. 이유는 위와 같음

나머지 테스트.

| 테스트 | 확인하는 것 |
|---|---|
| `봉투_길이_경계` | 유효 봉투 뒤를 공백으로 채워 16384바이트면 통과, 16385바이트면 `too_large` |
| `action_type_version_형식` | 15자, 17자, 대문자, 빈 문자열 거부 |
| `params_값_종류` | 문자열과 정수 통과. `null`, `true`, 배열, 객체는 `malformed_payload` |
| `params_정수_범위` | ±9007199254740991 통과, ±9007199254740992는 `int_range`. `1.0`, `1e3`, `-0`, `9223372036854775808`은 `malformed_payload` |
| `params_이름과_개수` | 32개 통과, 33개는 `count`, 빈 이름과 대문자 이름은 `name` |
| `params_문자열_경계` | 8192바이트 통과, 8193바이트는 `length`. `\n`과 `\u0001` 통과 |
| `첨부_규칙` | `attachments`의 `reason` 다섯 가지. `../a`와 `.a`는 `name`, `size` 0·-1·1048577은 `size`, 1과 1048576은 통과 |
| `정책_승인_규칙` | 올바른 정책 승인 통과. 버전 불일치, 사람과 섞인 승인자, 형식이 깨진 `policy:`는 `policy`. `min_approvers = 2`면 `too_few_approvers` |
| `payload_필드_누락` | 13개 필드를 하나씩 뺀 경우 모두 `malformed_payload` |
| `벡터_파일` | 벡터마다 `expect` 비교, `ok`면 다시 서명한 봉투가 파일과 같음 |
| `벡터_이름_목록_고정` | 파일의 이름 목록이 테스트 안 상수 31개와 같음. 벡터를 몰래 빼면 실패 |
| `유효_범위_왕복`(proptest) | 새 필드 셋을 포함한 임의 유효 값이 그대로 돌아옴 |
| `임의_params는_패닉_없이_판정`(proptest) | 임의 JSON 값을 `params`에 넣고 서명해도 패닉 없음 |

- 기존 v1 테스트는 v2 도우미로 옮겨 모두 유지. 이름을 바꾸는 것은 `버전_2` 하나

## 공유 벡터

- 원본: `testdata/approval/v2/vectors.json`. UTF-8, 벡터 하나가 한 줄
- 항목: `name`, `now`, `min_approvers`, `expect`(`ok` 또는 오류 코드), `envelope`(봉투 문자열)
- 검증기 설정: `max_ttl_secs = 86400`, `clock_skew_secs = 60`, 키 하나(`bot-approval-test`). 키는 RFC 8032 7.1 TEST 1의 공개 시험 키이며 실제 키가 아님
- 앞의 26개는 이름, 입력, `expect`가 `ba-v2.md`의 표와 같음. 뒤의 다섯은 이 계약에서 더함

더한 다섯. 기준 문서 A는 「정상 1명」, B는 「정책 승인과 첨부」.

| 이름 | 만드는 법 | `expect` |
|---|---|---|
| 해석 불가 payload와 위조 서명 | payload는 `not json`, `sig`는 0 64바이트 | `bad_signature` |
| 봉투 모르는 필드 | A의 봉투 맨 앞에 `"alg":"none"` 추가 | `malformed_envelope` |
| 봉투 배열 | A의 봉투를 `[2,key_id,payload,sig]`로 씀 | `malformed_envelope` |
| payload 배열 | A의 payload를 값만 순서대로 담은 배열로 바꾸고 다시 서명 | `malformed_payload` |
| attachments 배열 | B의 첨부 요소를 `[name,sha256,size]`로 바꾸고 다시 서명 | `malformed_payload` |

서명자 쪽에서 쓰는 법.

| `expect` | v2 접두사로 확인한 서명 | payload에 다시 서명한 봉투 |
|---|---|---|
| `bad_signature`, `unsupported_version` | 유효하지 않음 | 비교하지 않음 |
| `malformed_envelope` | 확인하지 않음 | 비교하지 않음 |
| 그 밖 | 유효함 | 파일의 봉투와 바이트가 같음 |

- `ok` 여섯은 payload를 해석했다가 다시 직렬화해도 바이트가 같아야 함
- 「params 정의 순서」는 키가 이름순이 아님. 정렬해서 쓰는 직렬화기는 여기서 어긋남
- 「문자열 이스케이프」의 payload에는 이스케이프하지 않은 U+2028, U+007F가 들어 있음. 둘을 이스케이프하는 직렬화기는 바이트가 달라짐

갱신 규칙.

- 벡터를 바꾸면 bot-guard PR을 먼저 병합하고 `bot-approval`이 커밋 SHA를 적어 복사
- 이미 있는 벡터의 `expect`를 느슨하게 바꾸는 변경은 `AGENTS.md`의 사람 리뷰 두 명 대상

## 검증 명령

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
! grep -rn 'approval/v1' src tests
test ! -e testdata/approval/v1
```

벡터 꺼내기(저장소 루트에서 실행).

```sh
mkdir -p testdata/approval/v2
sed -n '/^\[$/,/^\]$/p' docs/design/tasks/bg-v2.md > testdata/approval/v2/vectors.json
shasum -a 256 testdata/approval/v2/vectors.json
# 8ebc20ab20ab541f1610c4c59531378fee004d43c610e628339025fe6de9e6d4
```

## 설계 때 확인한 것

- 이 계약대로 만든 버리는 사본(macOS, Rust 1.100.1)에서 부록의 벡터 31개가 모두 `expect`와 같은 결과
- 같은 사본에서 위 안전장치 표의 항목을 하나씩 빼면 표에 적은 벡터가 실패. `DOMAIN`을 v1로 바꾼 경우 말고는 적힌 벡터만 실패
- `ok` 여섯의 `sig`가 `ba-v2.md`에 적힌 값과 같음
- `bot-approval` 서명 코드 사본의 접두사와 버전만 v2로 바꿔(Go 1.27.4) 다시 서명하니 비교 대상 25개의 봉투가 바이트까지 같음. `ok` 여섯은 `encoding/json/v2`로 해석하고 다시 직렬화한 payload도 같음
- 사본은 커밋하지 않음

## 확인하지 못한 것

- 구현 코드의 테스트 결과. `bg.v2.impl`과 `bg.v2.verify`에서 확인
- Linux 결과. 구현 PR의 CI에서 확인
- `bot-approval`과 게시기의 실제 구현이 같은 벡터를 통과하는지
- `verify_strict`를 `verify`로 바꿨을 때 실패하는 테스트는 없음. v1 때와 같고, 약한 공개 키를 설정에서 막은 위에 두는 이중 방어
- 위 테스트 표의 단위·proptest 가운데 벡터에 없는 경계값(길이, 개수). 사본에서 돌리지 않음
- 실제 액션 정의로 만든 승인 문서가 16384바이트 안에 드는 비율. 정의 파일이 아직 없음

## 참고한 원문

- RFC 8259 4절(객체 이름의 유일성), 6절(정수의 상호 운용 범위): https://www.rfc-editor.org/rfc/rfc8259
- RFC 8032 7.1절(시험 키): https://www.rfc-editor.org/rfc/rfc8032#section-7.1
- serde `deny_unknown_fields`와 `flatten`: https://serde.rs/container-attrs.html#deny_unknown_fields
- serde_json 1.0.157 `src/de.rs`(`deserialize_struct`가 배열을 받는 코드, `-0`을 실수로 만드는 코드): https://docs.rs/crate/serde_json/1.0.157/source/src/de.rs
- serde_json 1.0.157 `src/value/de.rs`(중복 키를 덮어쓰는 `visit_map`): https://docs.rs/crate/serde_json/1.0.157/source/src/value/de.rs

## 부록: vectors.json

- 구현 PR이 병합된 뒤에는 `testdata/approval/v2/vectors.json`이 원본. 이 부록은 설계 시점 사본이며 갱신하지 않음

```json
[
  {"name":"정상 1명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800000010,"min_approvers":1,"expect":"ok"},
  {"name":"정상 2명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSIsImJvYiJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"Nad_0QWVUBnFFEMksr8GBvVpVlSVCsaRwomVpq1OHCXDRcT2kbeEKOx_nAOonOEbx57OmuOL0VUQ3DAramu5Cg\"}","now":1800000010,"min_approvers":2,"expect":"ok"},
  {"name":"params 정의 순서","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImJsb2NrX2lwIiwidGFyZ2V0IjoiMjAzLjAuMTEzLjAvMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIiLCJhcHByb3ZlcnMiOlsiYWxpY2UiLCJib2IiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJjaWRyIjoiMjAzLjAuMTEzLjAvMjQiLCJ0dGwiOjg2NDAwLCJnYXRld2F5IjoiZ3ctMSIsImV2aWRlbmNlIjoiYWxlcnQ6NDIifSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"hUEkwjEdupjSJykFCeOt8th1983Pxnvfw1UrGmsMXCn3BNGBATXGj0FQ91n69i-IzuV9CXIW1Q88eClHrrqSBg\"}","now":1800000010,"min_approvers":2,"expect":"ok"},
  {"name":"params 정수 경계","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7Inplcm8iOjAsIm1heCI6OTAwNzE5OTI1NDc0MDk5MSwibWluIjotOTAwNzE5OTI1NDc0MDk5MX0sImF0dGFjaG1lbnRzIjpbXX0\",\"sig\":\"xefyq6bUUN7775gOlhfIlbJjYjLNZMabP_QJxYrSH6yIC8eT5tVCAmJqXG8bYtElDUSG8Iwfpz026b3E6sYAAw\"}","now":1800000010,"min_approvers":1,"expect":"ok"},
  {"name":"문자열 이스케이프","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6Iu2VnOq4gCA8Yj4mXCJcXC9cblx04oCof1x1MDAwMSIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7InRpdGxlIjoiYTxiPiZjIiwiYm9keSI6IuyyqyDspIRcbuuRmOynuCDspIQifSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"jkQssNvYjieQ0lyupwjgDkryMxaz3xLq8DU-P99WeXuTu53u48lHQm6ICCqRkFX-gJ93yk0CS-xSvb2gsUcoCA\"}","now":1800000010,"min_approvers":1,"expect":"ok"},
  {"name":"정책 승인과 첨부","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XX0\",\"sig\":\"ybI5Gi0JLWQmYsjRSPAmhKnC6wFzw-QaV5UKv0xcnRwrWJXy6k4xq8G6pkk8KP0RvHFYGEEB_cE9kznHN5b5Dg\"}","now":1800000010,"min_approvers":1,"expect":"ok"},
  {"name":"필드 변조","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyRCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature"},
  {"name":"v1 접두사로 서명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"qx9vHF_e52mqGxFuJ-bPVyf7BY4lMZUbmGYJj0w9lNIi3oiazGosUKiaaR0YOT5UYSmp29A_KGkMhEhnX85UDg\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature"},
  {"name":"봉투 버전 1","envelope":"{\"v\":1,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"qx9vHF_e52mqGxFuJ-bPVyf7BY4lMZUbmGYJj0w9lNIi3oiazGosUKiaaR0YOT5UYSmp29A_KGkMhEhnX85UDg\"}","now":1800000010,"min_approvers":1,"expect":"unsupported_version"},
  {"name":"만료","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800003600,"min_approvers":1,"expect":"expired"},
  {"name":"승인자 부족","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800000010,"min_approvers":2,"expect":"too_few_approvers"},
  {"name":"payload 모르는 필드","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJleHRyYSI6MSwicHJvcG9zYWxfaWQiOiJwcm9wLTAwMDEiLCJhY3Rpb24iOiJjcmVhdGVfaXNzdWUiLCJ0YXJnZXQiOiJib3QtbG9vcC9ib3QtZ3VhcmQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIiLCJhcHByb3ZlcnMiOlsiYWxpY2UiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6e30sImF0dGFjaG1lbnRzIjpbXX0\",\"sig\":\"Fj1wKJT7w8DwIH64lLkBw3PsyuGDcpW4zSH--zqr_IfCLiUYR0Zc3avJdepA06bzL1hF4UhPLxVC6WUmobMkBA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"payload 필드 누락","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fX0\",\"sig\":\"tTlY3-QdNCnBIjrSRrGRLNaelHP9kAdNsV-deublXzPJvO-GyGuSRE7iIKsbuq-mw2X3eLetLqKuypom-Yu3Dw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"attachments 모르는 필드","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjIsInVybCI6IngifV19\",\"sig\":\"0NjnbQCMGIZ8LSkgoS2TGauAp4Dp88QrT50bH6DGQskL70R6eJVaOh_R8BhjPaY_FyvmnOqAfKvbPIZvI9PnCA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 중복 키","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjEsImEiOjJ9LCJhdHRhY2htZW50cyI6W119\",\"sig\":\"kRxvIVb4jUjCOpFoKgevVl8WvhS6LVSLJAdKxXwZdGiioRry2Q-dLAc-d-fl0D4itnJMRPMuXSnwBN5jhGEuAQ\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 소수","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjEuMH0sImF0dGFjaG1lbnRzIjpbXX0\",\"sig\":\"pGi8P1EJKJUCuYMNdxhyg4jz2MvSgllfq-i7agnoSFsC71Ap0qkCvqbvoAtDZ6znxKzdB4GmTx4tKsw5jZAgCA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 지수","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjFlM30sImF0dGFjaG1lbnRzIjpbXX0\",\"sig\":\"6ZJpgcMENsgjPjy7X6xf-i7EyqDepeSqk4et4Yj_ELYv7Lf944TcEMBzYhGPxw8xkf6V69nPbtnxFRWh6CdhAQ\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 음의 영","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOi0wfSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"w98EtQuvHhLSl0ljRy0Finm4KlQgZ_NVWzP_oN-d7PbokH7FKhWiq5xnAv2RxMx1r8dh71vTdDjnR7GoY38DDA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 불리언","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOnRydWV9LCJhdHRhY2htZW50cyI6W119\",\"sig\":\"MuNkzaHqgrKdux9WzT21n13uOMuDg09Le1cT5FwPRodFf9CAKuPdrD8Zv20sptwJVdnifqmFji8DG-E3AhBbDw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params null","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOm51bGx9LCJhdHRhY2htZW50cyI6W119\",\"sig\":\"PDqAjihijPKbsZ4dGo034c7Umf6QeslJPjs-3bXwA1Na7xRsRj5hD4y55G8ROSvcIZU6z-rsmPLAlaBP1lqcBg\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 중첩","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOnt9fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"y1L83saHfHTi6gq2qkia25t2YULk0lwXFGn8ZBMPPTGMK3c3g0cjjbTDtIdKtMoPHMqgAFPH0u62x9NvzXm6Ag\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"params 정수 범위 밖","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjkwMDcxOTkyNTQ3NDA5OTJ9LCJhdHRhY2htZW50cyI6W119\",\"sig\":\"c6r4er_8O9IIMKL9vN3ydLaXoR4Ewv8EiRe_r3mLVWaug2a-wx_pL5meew4tNTc5irQM1pJ0DMmzAvHZWkJlBg\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field"},
  {"name":"params i64 밖","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7ImEiOjkyMjMzNzIwMzY4NTQ3NzU4MDh9LCJhdHRhY2htZW50cyI6W119\",\"sig\":\"mfbS5AERCv_KUgDvEN4FskW3jn8ljW3jvH0tlzOiBjXeo0AKmNv_VHJlcpQbatmOU4a6AdyozP-VDKRgfckiCw\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"action_type_version 형식","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5QUJDREVGIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"YYZ0LDyGYyKI6mIgsSzndEfdsRihCW1cKNlmyoYCxjtKRUqSw67maDdkPeWw13Ff7rHuFtjQ6G9zqGUbMzKSCg\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field"},
  {"name":"정책 승인 버전 불일치","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QGZlZGNiYTk4NzY1NDMyMTAiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOlt7Im5hbWUiOiJjb21tZW50cy5qc29uIiwic2hhMjU2IjoiNGY1M2NkYTE4YzJiYWEwYzAzNTRiYjVmOWEzZWNiZTVlZDEyYWI0ZDhlMTFiYTg3M2MyZjExMTYxMjAyYjk0NSIsInNpemUiOjJ9XX0\",\"sig\":\"61DPUxdPJ1tyi0cp_eLSNCVDxAhJpBS1xj_ES8vFuRYeZXlTgbEJs0ZvfO86yOPqMNsv7SzHsiRRsxPg2Ru-Dg\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field"},
  {"name":"정책 승인 금지 액션","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJwb2xpY3k6Y3JlYXRlX2lzc3VlQDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6e30sImF0dGFjaG1lbnRzIjpbXX0\",\"sig\":\"3IMhBgzlsSz9v5QgE5z5jWQb6OsE8C0zBR4xpDMB_-sIwzXTop565Cv6RKr38DgxKM7XegU1D04wD0ffCGY-CA\"}","now":1800000010,"min_approvers":1,"expect":"invalid_field"},
  {"name":"해석 불가 payload와 위조 서명","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"bm90IGpzb24\",\"sig\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}","now":1800000010,"min_approvers":1,"expect":"bad_signature"},
  {"name":"봉투 모르는 필드","envelope":"{\"alg\":\"none\",\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"sig\":\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_envelope"},
  {"name":"봉투 배열","envelope":"[2,\"bot-approval-test\",\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6ImNyZWF0ZV9pc3N1ZSIsInRhcmdldCI6ImJvdC1sb29wL2JvdC1ndWFyZCIsInJlYXNvbiI6InZlY3RvciIsImJvdW5kX3NoYSI6IiIsImFwcHJvdmVycyI6WyJhbGljZSJdLCJhcHByb3ZlZF9hdCI6MTgwMDAwMDAwMCwiZXhwaXJlc19hdCI6MTgwMDAwMzYwMCwibm9uY2UiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiIsInRyYWNlcGFyZW50IjoiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsImFjdGlvbl90eXBlX3ZlcnNpb24iOiIwMTIzNDU2Nzg5YWJjZGVmIiwicGFyYW1zIjp7fSwiYXR0YWNobWVudHMiOltdfQ\",\"WqEVnYFEzoMcmib8Prbu-MZdaF5e5orcxWZ4NZm-23VCySGahlQLXOgnsUqP3mENZStunw8XZw0n-PU3Y4L_DA\"]","now":1800000010,"min_approvers":1,"expect":"malformed_envelope"},
  {"name":"payload 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"WyJwcm9wLTAwMDEiLCJjcmVhdGVfaXNzdWUiLCJib3QtbG9vcC9ib3QtZ3VhcmQiLCJ2ZWN0b3IiLCIiLFsiYWxpY2UiXSwxODAwMDAwMDAwLDE4MDAwMDM2MDAsIjAwMTEyMjMzNDQ1NTY2Nzc4ODk5YWFiYmNjZGRlZWZmIiwiMDAtMGFmNzY1MTkxNmNkNDNkZDg0NDhlYjIxMWM4MDMxOWMtYjdhZDZiNzE2OTIwMzMzMS0wMSIsIjAxMjM0NTY3ODlhYmNkZWYiLHt9LFtdXQ\",\"sig\":\"feMbmUDUluY2pfXJGqh-YJAKM-8NWqi-2uP80tzOwI3jk8MtNzJmT0HoSIjY1RUlc6555h6RJX18AEAUWE1vDA\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"},
  {"name":"attachments 배열","envelope":"{\"v\":2,\"key_id\":\"bot-approval-test\",\"payload\":\"eyJwcm9wb3NhbF9pZCI6InByb3AtMDAwMSIsImFjdGlvbiI6InBvc3RfcmV2aWV3X2NvbW1lbnQiLCJ0YXJnZXQiOiJwcjpib3QtbG9vcC9ib3QtZ3VhcmQjMjQiLCJyZWFzb24iOiJ2ZWN0b3IiLCJib3VuZF9zaGEiOiIwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3IiwiYXBwcm92ZXJzIjpbInBvbGljeTpwb3N0X3Jldmlld19jb21tZW50QDAxMjM0NTY3ODlhYmNkZWYiXSwiYXBwcm92ZWRfYXQiOjE4MDAwMDAwMDAsImV4cGlyZXNfYXQiOjE4MDAwMDM2MDAsIm5vbmNlIjoiMDAxMTIyMzM0NDU1NjY3Nzg4OTlhYWJiY2NkZGVlZmYiLCJ0cmFjZXBhcmVudCI6IjAwLTBhZjc2NTE5MTZjZDQzZGQ4NDQ4ZWIyMTFjODAzMTljLWI3YWQ2YjcxNjkyMDMzMzEtMDEiLCJhY3Rpb25fdHlwZV92ZXJzaW9uIjoiMDEyMzQ1Njc4OWFiY2RlZiIsInBhcmFtcyI6eyJwciI6InByOmJvdC1sb29wL2JvdC1ndWFyZCMyNCIsImhlYWRfc2hhIjoiMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2NyIsImNvbW1lbnRzIjoiY29tbWVudHMuanNvbiIsInN1bW1hcnkiOiLsmpTslb0ifSwiYXR0YWNobWVudHMiOltbImNvbW1lbnRzLmpzb24iLCI0ZjUzY2RhMThjMmJhYTBjMDM1NGJiNWY5YTNlY2JlNWVkMTJhYjRkOGUxMWJhODczYzJmMTExNjEyMDJiOTQ1IiwyXV19\",\"sig\":\"MDfBbVOHrnr_MDhuVKCuC7qA2fsUiYwtG7PuUXAb6_qzw5S6fcJqLcIizaTTD2ovsFKjGA8ddhTza0sWPc0fCg\"}","now":1800000010,"min_approvers":1,"expect":"malformed_payload"}
]
```
