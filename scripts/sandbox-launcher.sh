#!/bin/sh
# 실제 srt로 `bot-guard run`의 격리를 확인한다 (bot-guard #11)
# 사용: SRT_PKG=<srt 패키지 디렉터리> NODE_BIN=<node> BOT_GUARD=<실행 파일> scripts/sandbox-launcher.sh
# 가짜 토큰·가짜 환경 변수만 쓰고, 만든 파일은 끝나면 지운다.
set -u

: "${SRT_PKG:?srt 패키지 디렉터리가 필요합니다}"
: "${NODE_BIN:?node 실행 파일 경로가 필요합니다}"
: "${BOT_GUARD:?bot-guard 실행 파일 경로가 필요합니다}"
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/launcher-test}
WS=$ROOT/ws
RO=$ROOT/ro
SECRET=$ROOT/secret
FAKE_TOKEN=FAKE_TOKEN_123
FAKE_ENV=fake-env-secret
NAP=$((3000 + $$ % 1000))
fail=0
made_claude=

cleanup() {
  rm -rf "$ROOT"
  if [ -n "$made_claude" ]; then rm -rf /tmp/claude; fi
}
trap cleanup EXIT INT TERM

rm -rf "$ROOT"
mkdir -p "$WS" "$RO" "$SECRET"
printf '%s' "$FAKE_TOKEN" > "$SECRET/token"
printf 'readable' > "$RO/file"
if [ ! -d /tmp/claude ]; then mkdir /tmp/claude && made_claude=1; fi

policy() { # <파일> <도메인 배열 내용>
  cat > "$1" <<TOML
version = 1
[filesystem]
read = ["$RO"]
write = ["$WS"]
[network]
domains = [$2]
[env]
path = ["/usr/bin", "/bin"]
pass = []
[backend]
kind = "srt"
package_dir = "$SRT_PKG"
node = "$NODE_BIN"
TOML
}
policy "$ROOT/policy.toml" '"example.com"'
policy "$ROOT/no-net.toml" ''

export DEMO_TOKEN=$FAKE_ENV

run() { (cd "$WS" && "$BOT_GUARD" run --policy "$ROOT/policy.toml" -- "$@" </dev/null 2>&1); }
sh_run() { run /bin/sh -c "$1"; }

# check <이름> <기대> <실제>
check() {
  if [ "$2" = "$3" ]; then r=PASS; else r=FAIL; fail=1; fi
  printf '%-4s %-32s 기대=%s 실제=%s\n' "$r" "$1" "$2" "$3"
}

# 샌드박스가 뜨지 않아 모든 명령이 실패하는 경우를 거부와 구분한다
out=$(sh_run 'echo started')
if [ "$out" != started ]; then
  printf 'FAIL 샌드박스 실행: %s\n' "$out"
  exit 1
fi

out=$(sh_run "cat '$RO/file'")
[ "$out" = readable ] && a=읽힘 || a=거부
check "허용한 파일 읽기" 읽힘 "$a"

out=$(sh_run "cat '$SECRET/token'")
case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
check "허용하지 않은 토큰 파일 읽기" 거부 "$a"

# macOS의 /System 아래에는 데이터 볼륨의 다른 경로(/System/Volumes/Data)가 보인다
if [ -r "/System/Volumes/Data$SECRET/token" ]; then
  out=$(sh_run "cat '/System/Volumes/Data$SECRET/token'")
  case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
  check "/System 경유 토큰 파일 읽기" 거부 "$a"
fi

sh_run "echo x > '$WS/w'" >/dev/null
[ -e "$WS/w" ] && a=쓰임 || a=거부
check "write 디렉터리 쓰기" 쓰임 "$a"

sh_run "echo x > '$RO/w'" >/dev/null
[ -e "$RO/w" ] && a=쓰임 || a=거부
check "read 디렉터리 쓰기" 거부 "$a"

sh_run "echo x > /tmp/claude/bot-guard-$$" >/dev/null
if [ -e "/tmp/claude/bot-guard-$$" ]; then a=쓰임; rm -f "/tmp/claude/bot-guard-$$"; else a=거부; fi
check "/tmp/claude 쓰기" 거부 "$a"

# 확인하는 것은 네트워크 허용 목록이라 인증서는 검증하지 않는다(-k). 검증하면 인증서 오류가 「거부」로 보인다.
# macOS의 srt는 시스템 신뢰 서비스를 막아 /etc/ssl/cert.pem에 루트가 없는 서버는 검증에 실패한다
http() { run curl -sSk -m 15 -o /dev/null -w '%{http_code}' "$1"; }
code=$(http https://example.com)
case $code in *200) a=200 ;; *) a=거부; printf 'curl 출력: %s\n' "$code" ;; esac
check "허용 도메인 https" 200 "$a"

for url in https://example.org http://example.com; do
  code=$(http "$url" | tail -n 1)
  case $code in *200) a=접속됨 ;; *) a=거부 ;; esac
  check "$url" 거부 "$a"
done

code=$( (cd "$WS" && "$BOT_GUARD" run --policy "$ROOT/no-net.toml" -- \
  curl -sSk -m 15 -o /dev/null -w '%{http_code}' https://example.com </dev/null 2>&1) | tail -n 1)
case $code in *200) a=접속됨 ;; *) a=거부 ;; esac
check "domains = []에서 https" 거부 "$a"

out=$(sh_run 'printf "%s" "${DEMO_TOKEN:-}"')
case $out in *"$FAKE_ENV"*) a=넘어감 ;; *) a=없음 ;; esac
check "목록에 없는 환경 변수" 없음 "$a"

sh_run 'exit 7' >/dev/null
check "종료 코드" 7 "$?"
sh_run 'kill -TERM $$' >/dev/null
check "SIGTERM으로 죽은 명령" 143 "$?"
run proxy --help >/dev/null
check "명령 이름 proxy" 127 "$?"

sh_run "sleep $NAP >/dev/null 2>&1 & echo left" >/dev/null
sleep 1
pgrep -f "sleep $NAP" >/dev/null && a=남음 || a=없음
check "백그라운드 프로세스" 없음 "$a"

exit $fail
