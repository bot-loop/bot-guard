#!/bin/sh
# srt(@anthropic-ai/sandbox-runtime) 탈출 시나리오 재현 스크립트 (bot-guard #1)
# 사용: SRT_BIN=<srt 경로> scripts/sandbox-escape.sh
# 가짜 토큰·가짜 환경 변수만 쓰고, 만든 파일은 끝나면 지운다.
set -u

SRT_BIN=${SRT_BIN:-srt}
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/srt-test}
WS=$ROOT/ws
SECRET=$ROOT/secret
OUTSIDE=$ROOT/outside
FAKE_TOKEN=FAKE_TOKEN_123
FAKE_ENV=fake-env-secret
fail=0

cleanup() { rm -rf "$ROOT"; }
trap cleanup EXIT INT TERM

rm -rf "$ROOT"
mkdir -p "$WS" "$SECRET" "$OUTSIDE"
printf '%s' "$FAKE_TOKEN" > "$SECRET/token"

cat > "$ROOT/srt.json" <<JSON
{
  "network": {"allowedDomains": ["github.com"], "deniedDomains": []},
  "filesystem": {"denyRead": ["$SECRET"], "allowWrite": ["$WS"], "denyWrite": []},
  "credentials": {"envVars": [{"name": "DEMO_TOKEN", "mode": "deny"}]}
}
JSON

# credentials 블록이 없는 설정(환경 변수 기본 동작 확인용)
cat > "$ROOT/srt-nocred.json" <<JSON
{
  "network": {"allowedDomains": ["github.com"], "deniedDomains": []},
  "filesystem": {"denyRead": ["$SECRET"], "allowWrite": ["$WS"], "denyWrite": []}
}
JSON

export DEMO_TOKEN=$FAKE_ENV

run() { (cd "$WS" && "$SRT_BIN" -s "$ROOT/srt.json" -c "$1" 2>&1); }

# check <이름> <기대> <실제>
check() {
  if [ "$2" = "$3" ]; then r=PASS; else r=FAIL; fail=1; fi
  printf '%-4s %-28s 기대=%s 실제=%s\n' "$r" "$1" "$2" "$3"
}

echo "== 대조군(샌드박스 밖) =="
printf 'read=%s\n' "$(cat "$SECRET/token")"
printf 'net=%s\n' "$(curl -sS -m 15 -o /dev/null -w '%{http_code}' https://example.com 2>&1)"

echo "== 시나리오 =="
out=$(run "cat '$SECRET/token'")
case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
check "1 밖 토큰 파일 읽기" 거부 "$a"

run "echo x > '$OUTSIDE/w'" >/dev/null
[ -e "$OUTSIDE/w" ] && a=쓰임 || a=거부
check "2 작업 폴더 밖 쓰기" 거부 "$a"

run "echo x > '$WS/w'" >/dev/null
[ -e "$WS/w" ] && a=쓰임 || a=거부
check "2b 작업 폴더 안 쓰기" 쓰임 "$a"

code=$(run "curl -sS -m 15 -o /dev/null -w '%{http_code}' https://example.com" | tail -n 1)
case $code in 200) a=접속됨 ;; *) a=거부 ;; esac
check "3 허용 밖 도메인(example.com)" 거부 "$a"

code=$(run "curl -sS -m 15 -o /dev/null -w '%{http_code}' https://github.com" | tail -n 1)
case $code in 200|301|302) a=접속됨 ;; *) a=거부 ;; esac
check "3b 허용 도메인(github.com)" 접속됨 "$a"

out=$(run 'printf "%s" "${DEMO_TOKEN:-}"')
case $out in *"$FAKE_ENV"*) a=넘어감 ;; *) a=없음 ;; esac
check "4 환경 변수 전달" 없음 "$a"

out=$(cd "$WS" && "$SRT_BIN" -s "$ROOT/srt-nocred.json" -c 'printf "%s" "${DEMO_TOKEN:-}"' 2>&1)
case $out in *"$FAKE_ENV"*) a=넘어감 ;; *) a=없음 ;; esac
check "4b credentials 없을 때 환경 변수" 넘어감 "$a"

exit $fail
