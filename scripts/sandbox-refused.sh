#!/bin/sh
# 샌드박스를 띄울 수 없는 상태에서 런처가 거부하는지 확인한다 (bot-guard #12, #13)
# 사용: SRT_PKG=... NODE_BIN=... BOT_GUARD=... scripts/sandbox-refused.sh <이름> <실행 | 거부 줄에서 "refused: " 뒤의 앞부분>
# 호스트 설정은 바꾸지 않고 지금 상태에서 한 번 부른다.
set -u

: "${SRT_PKG:?srt 패키지 디렉터리가 필요합니다}"
: "${NODE_BIN:?node 실행 파일 경로가 필요합니다}"
: "${BOT_GUARD:?bot-guard 실행 파일 경로가 필요합니다}"
name=${1:?이름이 필요합니다}
want=${2:?기대 결과가 필요합니다}
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/refused-test}
WS=$ROOT/ws

trap 'rm -rf "$ROOT"' EXIT
trap 'exit 1' INT TERM

rm -rf "$ROOT"
mkdir -p "$WS"
cat > "$ROOT/policy.toml" <<TOML
version = 1
[filesystem]
read = []
write = ["$WS"]
[network]
domains = []
[env]
path = ["/usr/bin", "/bin"]
pass = []
[backend]
kind = "srt"
package_dir = "$SRT_PKG"
node = "$NODE_BIN"
TOML

# 부른 셸에 비밀 이름이 있으면 macOS의 런처가 다른 이유로 거부하므로 환경을 비우고 부른다
(cd "$WS" && env -i HOME="$HOME" PATH="$PATH" \
  "$BOT_GUARD" run --policy "$ROOT/policy.toml" -- /usr/bin/touch "$WS/ran" </dev/null 2>"$ROOT/err")
status=$?
last=$(tail -n 1 "$ROOT/err")
if [ -e "$WS/ran" ]; then ran=실행됨; else ran=실행안됨; fi

r=FAIL
if [ "$want" = 실행 ]; then
  if [ "$status" = 0 ] && [ "$ran" = 실행됨 ]; then r=PASS; fi
elif [ "$status" = 125 ] && [ "$ran" = 실행안됨 ]; then
  case $last in "bot-guard: refused: $want"*) r=PASS ;; esac
fi
printf '%-4s %s: 종료=%s 명령=%s 마지막 줄=%s\n' "$r" "$name" "$status" "$ran" "$last"
if [ "$r" != PASS ]; then
  cat "$ROOT/err"
  exit 1
fi
