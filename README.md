# bot-guard

bot-loop에서 변경 권한 토큰을 쥐는 유일한 저장소다. 구성은 셋이다.

1. 실행기: `bot-approval`이 서명한 승인만 받아, 허용 목록에 있는 동작을 한 번만 실행하고 결과를 다시 읽어 확인한다
2. 샌드박스 런처: 에이전트(LLM) 프로세스를 토큰 없이, 정해진 디렉터리와 네트워크 안에서만 실행한다(Linux, macOS)
3. 읽기 전용 도구 프록시: 에이전트가 읽기 토큰도 직접 갖지 않고 허용된 GET 요청만 프록시를 거쳐 부른다

다른 bot-loop 저장소보다 작게 유지하고 리뷰를 더 엄하게 한다.

## 언어

Rust. 이 저장소의 코드는 모두 bot-loop의 Rust 판단 기준에 해당한다.

- 격리·권한 경계: 변경 토큰을 쥐는 실행기, 샌드박스
- 적대적 입력 파서: 승인 문서, 정책 파일, 프록시 요청
- 상주 데몬: 실행기와 프록시는 메모리 제약 아래에서 상시 실행

## 하지 않는 일

- 승인 판단(승인자 재확인, 자기 승인 금지, N인 승인, SHA 고정, 만료 설정). `bot-approval`이 하고 결과에 서명한다. bot-guard는 서명과 만료, 승인자 수만 다시 확인한다
- 탐지, 분류, 요약 같은 판정. 각 봇 저장소가 한다
- 모델 호출. 이 저장소 프로세스는 모델을 부르지 않는다

## 흐름

```text
봇(제안만) ── record.ProposedAction ──▶ bot-approval(사람 버튼, 승인 규칙, 서명)
                                              │ 서명된 승인 문서
                                              ▼
                                     bot-guard 실행기(서명·만료·허용 목록·1회 실행 확인)
                                              │ 좁힌 토큰
                                              ▼
                                     GitHub·설정 저장소·차단 목록 ── readback ──▶ 공통 기록
```

## 폴더

| 경로 | 내용 | 상태 |
|---|---|---|
| `.github/workflows/ci.yml` | 이 저장소 CI(ubuntu, macOS) | 있음 |
| `src/lib.rs` | 크레이트 루트 | 있음 |
| `src/approval/` | 승인 문서 해석과 ed25519 검증 | 있음 |
| `src/config.rs` | `guard.toml`의 `[approval]` 절(공개 키, 승인자 수, 유효 기간) | 있음 |
| `testdata/approval/v1/vectors.json` | `bot-approval#7`과 공유하는 테스트 벡터 | 있음 |
| `src/executor/` | 허용 목록, 1회 실행 저장소, 핸들러(이슈, PR, promote, IP 차단) | 계획 |
| `src/sandbox/` | 정책 형식과 OS별 백엔드 | 계획 |
| `src/proxy/` | 읽기 전용 도구 프록시와 MCP 노출 | 계획 |
| `guard.toml.example` | 동작 허용 목록 예시 | 계획 |
| `docs/decisions/` | 샌드박스 방식 결정 등 | 계획 |

## 권한 경계

| 프로세스 | 모델 | 갖는 토큰 | 들어오는 신뢰할 수 없는 입력 |
|---|---|---|---|
| 실행기 `bot-guard exec` | 없음 | 저장소·권한을 좁힌 변경 토큰, bot-approval 공개 키 | 승인 문서(서명 검증 전까지 신뢰하지 않음), 핸들러 인자 |
| 샌드박스 런처 `bot-guard run` | 없음 | 없음. 자식 프로세스에 토큰 환경 변수를 넘기지 않음 | 정책 파일 |
| 샌드박스 안 에이전트 | 있음 | 모델 자격 증명만 | 웹 페이지, 메신저 메시지, PR 내용 |
| 도구 프록시 `bot-guard proxy` | 없음 | 읽기 전용 토큰 | 에이전트의 도구 요청 |

- 변경 토큰은 실행기 프로세스만 읽는다. 샌드박스 런처와 프록시는 변경 토큰을 받지 않는다
- 실행기는 승인 문서 하나에 동작 하나만 실행하고, 실패해도 다시 실행하지 않는다

## 다른 저장소와 연결

- `bot-approval`: 승인 규칙을 적용하고 승인 문서에 서명한다. 서명 발급과 공개 키 배포는 `bot-loop/bot-approval#7`. bot-approval의 IP 차단 핸들러는 이 저장소로 옮긴다(#20)
- `bot-record`: 실행 결과를 `schema/bot-record.yaml` 필수 속성을 갖춘 JSON으로 남기고 `reconcile` 기대 목록에 등록한다
- `deploy-check`, `ops-board`, `work-bot`: 실행기의 동작(promote, 이슈 생성, PR 열기, IP 차단)을 쓴다
- `ui-qa`, `work-bot`: 샌드박스 런처와 도구 프록시를 쓴다

## 승인 문서 형식 v1

`bot-approval`이 서명하고 `approval::verify`가 확인한다. `bot-approval#7`은 이 형식을 따라 발급해야 하고, 같은 벡터(`testdata/approval/v1/vectors.json`)로 같은 봉투가 나오는지 확인한다.

봉투(최대 16KiB):

```json
{"v":1,"key_id":"bot-approval-2027-01","payload":"<base64url 무패딩>","sig":"<base64url 무패딩 64바이트>"}
```

- 서명 대상은 `b"bot-loop/approval/v1\0"` + payload 바이트. 정규화 JSON이 아니라 payload 바이트 그대로에 서명하고, 검증자는 서명을 확인한 뒤에 payload를 해석한다
- 앞의 도메인 접두사는 다른 용도의 ed25519 서명을 승인으로 재사용하지 못하게 한다
- 봉투와 payload 모두 모르는 필드, 중복 키, 뒤에 붙은 바이트(JSON 공백 제외)를 거부한다
- base64url은 무패딩만 받고 패딩·비정규 꼬리 비트는 거부한다

payload(필드 10개 모두 필수, 키 순서·공백은 서명자 자유):

| 필드 | 타입 | 규칙 |
|---|---|---|
| `proposal_id` | 문자열 | 1~128바이트, 제어 문자 없음 |
| `action` | 문자열 | `^[a-z][a-z0-9_]{0,63}$` |
| `target` | 문자열 | 1~1024바이트, 제어 문자 없음 |
| `reason` | 문자열 | 0~4096바이트 |
| `bound_sha` | 문자열 | 빈 문자열 또는 소문자 16진 40자·64자 |
| `approvers` | 문자열 배열 | 1~16개, 각 1~128바이트·제어 문자 없음, 서로 다름 |
| `approved_at` | 정수 | Unix 초(UTC), 0 초과 |
| `expires_at` | 정수 | Unix 초, `approved_at` 초과, `approved_at + max_ttl_secs` 이하 |
| `nonce` | 문자열 | 소문자 16진 32자 |
| `traceparent` | 문자열 | 빈 문자열 또는 W3C `00-<32hex>-<16hex>-<2hex>` |

검사 순서: 길이 → 봉투 → 버전 → 키 → base64 → `verify_strict` → payload → 필드 → 승인 시각(`approved_at ≤ now + clock_skew_secs`) → 만료(`now < expires_at`) → 승인자 수.

키 설정(`guard.toml`):

```toml
[approval]
min_approvers = 1
max_ttl_secs = 86400
clock_skew_secs = 60

[[approval.keys]]
id = "bot-approval-2027-01"
public_key = "<base64url 무패딩 32바이트>"
```

- 키 여러 개 허용(교체 기간). 키를 지우면 폐기
- 같은 `id` 두 번, 32바이트 아님, 약한 공개 키, 모르는 필드, 키 없음, `min_approvers` 0, `max_ttl_secs` 0은 설정 오류

## 검증

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

## 확인한 것과 못 한 것

- 승인 문서 검증은 macOS에서 `cargo fmt`, `clippy`, `test`(단위·벡터·proptest)로 확인했다
- `ed25519-dalek` 3.0.0은 기본 기능만으로 `SigningKey::from_bytes`를 쓸 수 있다. `base64` 0.22의 `URL_SAFE_NO_PAD`는 패딩과 비정규 꼬리 비트를 거부한다(테스트로 확인)
- `verify_strict`와 `verify`를 바꿔도 실패하는 테스트가 없다. 정상 공개 키로는 작은 위수 R 서명을 만들 수 없고, 약한 공개 키는 설정 단계에서 막기 때문이다. `verify_strict`는 이중 방어다
- `bot-approval#7`(Go) 서명이 같은 벡터로 같은 봉투를 만드는지는 확인하지 못했다
- Linux 결과는 CI에서 확인한다
- 샌드박스 후보 srt 0.0.84의 탈출 시나리오를 macOS와 ubuntu-latest 러너에서 돌렸다(`docs/sandbox-decision.md`). bot-guard 자체 샌드박스 코드는 아직 없다
- 실행기(`bot-guard exec`), nonce 1회 실행, 허용 목록은 아직 없다
