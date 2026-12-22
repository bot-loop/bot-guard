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
| `src/approval/` | 승인 문서 해석과 ed25519 검증 | 계획 |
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

## 검증

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

## 확인한 것과 못 한 것

- 구현 코드가 없어 확인한 동작이 없다
- CI는 골격(`src/lib.rs`)만 검사한다
- Linux·macOS 샌드박스는 둘 다 아직 돌려 보지 못했다
