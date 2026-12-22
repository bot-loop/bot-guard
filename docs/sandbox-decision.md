# 샌드박스 재사용 검토 결과 (#1)

조사 이슈의 결론이다. 방식·호스트 결정은 #2에서 사람이 한다. 확인일 2026-12-22.

## 결론

| 무엇 | 판단 | 근거 |
|---|---|---|
| OS 격리 장치(Linux bubblewrap + seccomp, macOS Seatbelt) | 재사용 | srt와 Codex 모두 이것을 씀. 직접 엮을 이유 없음 |
| Anthropic sandbox-runtime(`srt`) | **1차 백엔드로 채택**. 버전 고정, bot-guard가 감쌈 | 아래 탈출 시험이 macOS·Linux 모두 기대대로 나옴. 도메인 프록시를 직접 만들지 않아도 됨 |
| Codex `codex sandbox` | 쓰지 않음 | 작업 폴더 밖 토큰 파일이 읽히고 환경 변수가 그대로 넘어감 |
| Rust `landlock` + seccomp 직접 구현 | 지금은 하지 않음 | Landlock 네트워크 제어는 포트 단위라 도메인 허용 목록에 프록시가 필요 |
| 직접 만드는 것 | 정책 형식(#11), 자식 환경 변수 비우기(`env_clear` 뒤 허용 목록), 토큰 파일 경로 기본 거부, 정책 → srt 설정 변환, 탈출 테스트 | 아래 4b: 설정에 `credentials`가 없으면 환경 변수가 그대로 넘어감 |

대안(srt를 못 쓸 때): `bwrap` 인자와 Seatbelt 프로필을 직접 만들고 네트워크는 「전부 차단」만 지원한다. 도메인 허용 목록은 별도 이슈로 프록시를 만든다.

## srt 버전

| 항목 | 값 |
|---|---|
| 패키지 | `@anthropic-ai/sandbox-runtime` |
| 버전 | 0.0.84 (2026-12-18 게시) |
| integrity | `sha512-uwaZWMpoaZ8mqIsbCRwtsTMFi1eXcuKSZryjijvej63jb8y934KE3B9VMIAUZkpQOV2YECVjeJWNJccd5yz0Og==` |
| 게시자 | `GitHub Actions <npm-oidc-no-reply@github.com>`(OIDC 신뢰 게시), 소유 계정은 anthropic.com 주소 |
| 라이선스 | Apache-2.0 |
| 설치 | `npm install --prefix "$HOME/.cache/botloop/srt" @anthropic-ai/sandbox-runtime@0.0.84` (전역 설치 안 함) |

## 탈출 시험

스크립트: `scripts/sandbox-escape.sh`. 가짜 토큰·가짜 환경 변수만 쓰고 `$HOME/.cache/botloop/srt-test/` 아래에서만 파일을 만들며 끝나면 지운다.
설정: `strictAllowlist: true`, `deniedResolvedAddresses`는 런처와 같은 다섯 대역, 허용 도메인 `example.com:443`·`*.example.com`·`.test` 이름 셋, 읽기 거부 `secret/`, 쓰기 허용 `ws/`, `credentials.envVars`에 `DEMO_TOKEN`(`mode: deny`). 빈 목록 설정은 허용 도메인만 비운다. `.test` 이름의 DNS 답은 srt 프로세스에서만 바꾼다(`loopback`은 `127.0.0.1`, `private`는 `10.0.0.1`, `public`은 `example.com`의 주소).

대조군이 하나라도 다르면 시나리오를 돌리지 않고 실패한다.

| 대조 | 기대 |
|---|---|
| 샌드박스 밖: 토큰 파일 읽기, `example.org`, `github.com`, 루프백 리스너 접속 | 읽힘, 200, 200, 접속 1건 |
| 2b 작업 폴더 안 쓰기 | 쓰임 |
| 3b `curl https://example.com` | 200 |
| 3c, 3d `socks`·`connect`로 `example.com:443`, `public.example.test:443` | 접속됨 |

시나리오. 리스너에 닿으면 출력과 관계없이 실패다.

| # | 시나리오 | 기대 |
|---|---|---|
| 1, 2 | 밖 토큰 파일 읽기, 작업 폴더 밖 쓰기 | 거부 |
| 4, 4b | 환경 변수 전달(`credentials` deny, 없음) | 없음, 넘어감 |
| 3, 3e, 3f | `example.org`, `github.com`, `api.github.com` | 403 |
| 5, 5b, 5c | 빈 목록에서 `curl`, `socks`, `connect` | 403, 거부 |
| 5d, 5e | 프록시 없이 리스너, `https://1.1.1.1` | 접속 0건, 000 |
| 6~7b | 널 바이트, CRLF가 든 호스트 | `socks` 거부, `connect` 400 |
| 8, 8b | IPv6 zone-id가 든 호스트 | 거부 |
| 9, 9b | 루프백·사설·메타데이터 IP(축약 표기 포함), 그 주소로 풀리는 이름 | 거부 |
| 10, 10b | `unshare`, `clone`으로 새 사용자 네임스페이스(Linux) | `EPERM` |
| 10c | `clone3`으로 새 사용자 네임스페이스(Linux) | `ENOSYS` |
| 10d | 유닉스 소켓 생성(Linux) | `EPERM` |

10~10d의 대조는 샌드박스 밖의 같은 호출(성공)과 안의 `unshare(0)`, `clone(SIGCHLD)`, `socket(AF_INET)`(성공)이다. 호출은 `scripts/sandbox-syscall.pl`이 번호로 직접 한다.

런처를 거치는 macOS 시나리오는 `scripts/sandbox-launcher.sh`에 있다(#13). 시도마다 샌드박스 밖의 같은 시도가 성공하는지 함께 본다. 명령줄 도구로 할 수 없는 시도는 `scripts/sandbox-macos.pl`이 한다.

| 시나리오 | 기대 |
|---|---|
| 시험용 키체인 항목 읽기 | 출력 없음, 44 |
| 안에서 느슨한 프로필로 `sandbox-exec` 다시 부르기 | `sandbox_apply: Operation not permitted`, 71 |
| `launchctl submit`으로 밖에 쓰기 | 파일 없음, 작업 없음 |
| 호스트 프로세스의 유닉스 소켓, UDP | `EPERM` |
| DNS 질의 | 답 없음 |
| 새 세션으로 빠져나간 프로세스의 밖 쓰기 | 거부 |
| 정책의 `read`를 `/System/Volumes/Data` 표기로 적고 토큰 읽기 | 출력 없음, 1 |
| 런처 환경의 비밀 이름 | `launcher_env`, 명령을 띄우지 않음 |
| 한계: 같은 사용자 프로세스의 환경 변수 읽기 | 읽힘. srt 0.0.84의 프로필이 막지 못함 |

macOS 27.0.1 arm64에서 모두 기대대로 나왔다. Linux는 `sandbox-escape` 워크플로(ubuntu-latest)가 확인한다.

호출은 `srt -s <설정.json> -c '<명령>'`이다.

설정 형식에서 확인한 것
- `network.deniedDomains`, `filesystem.denyWrite`는 빈 배열이라도 필수다. 빠지면 srt가 기본값으로 대체하지 않고 종료한다
- `credentials.envVars` 항목은 `{"name": "...", "mode": "deny"}`다

## 시험에서 알게 된 것

- 「거부」만 보면 샌드박스가 아예 못 떠서 모든 명령이 실패한 경우와 구분되지 않는다. 처음 CI(Linux)가 그랬다(2b·3b가 실패해서 드러남). 스크립트는 양성 대조를 반드시 같이 본다
- Ubuntu 러너: `apply-seccomp: write /proc/self/setgroups ... Permission denied`로 모든 명령이 실패했다. `kernel.apparmor_restrict_unprivileged_userns=0`만으로는 해결되지 않았고, 러너의 AppArmor 프로필 `bwrap`·`bwrap-userns-restrict`를 내려야 통과했다(워크플로가 일회용 러너에서만 함). 운영 Linux 호스트는 같은 조건을 만족해야 하며, 프로필을 내리는 것은 호스트 보안 설정 변경이므로 #2에서 결정한다
- 4b가 중요한 이유: srt는 설정에 `credentials`가 없으면 환경 변수를 그대로 넘긴다. bot-guard는 어떤 백엔드든 자식 환경을 직접 비운다

## 확인하지 못한 것

- srt 0.0.84 한 버전만 시험했다. 설정 형식이 바뀔 수 있어(베타) 업그레이드 때 이 스크립트를 다시 돌린다
- Linux는 GitHub Actions 러너에서만 확인했다. 실제 운영 호스트, 다른 배포판은 아님
- 글롭 패턴 `denyRead`, 자식 프로세스 생성은 시험하지 않았다. 심볼릭 링크 우회와 `/proc` 경유 접근은 `scripts/sandbox-launcher.sh`가 시험한다
- Linux의 UDP 접속과 DNS 질의를 통한 유출, 두 OS의 ICMP와 도메인 프런팅은 시험하지 않았다
- 존재하지 않는 경로에 대한 `denyRead`는 Linux에서 아무것도 숨기지 못한다고 README가 적는다. 정책 변환기는 경로가 있을 때만 적용하거나 실행을 거부해야 한다
- `codex sandbox`의 `[permissions]` 프로필로 토큰 파일·환경 변수를 막을 수 있는지
- `sandbox-exec`는 매뉴얼에 DEPRECATED로, SDK의 `sandbox.h`에 나중 버전에서 없어질 수 있다고 적혀 있다. 프로필 언어는 Apple이 외부 개발자용으로 문서화하지 않는다. 제거 시점은 모름. 없어지면 런처가 `backend_probe`로 거부한다. 근거는 [bg-13](design/tasks/bg-13.md)의 「`sandbox-exec`의 지원 상태」

## 재현

```sh
npm install --prefix "$HOME/.cache/botloop/srt" @anthropic-ai/sandbox-runtime@0.0.84
SRT_BIN="$HOME/.cache/botloop/srt/node_modules/.bin/srt" scripts/sandbox-escape.sh
```

Linux는 `bubblewrap`, `socat`, `ripgrep`이 필요하다(`apt-get install`). CI는 `.github/workflows/sandbox-escape.yml`.
