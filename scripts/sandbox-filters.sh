#!/bin/sh
# srt의 seccomp 필터가 하나만 걸린 상태를 런처가 거부하는지 확인한다. Linux 전용 (bot-guard #50)
# 사용: SRT_PKG=... NODE_BIN=... BOT_GUARD=... scripts/sandbox-filters.sh
# srt 설정 allowNestedUserNamespaces를 켜면 네임스페이스용 필터가 빠지고 유닉스 소켓용 하나만 남는다.
# srt 버전을 올려 필터 수가 달라지면 대조가 실패한다. 그때 src/sandbox/srt.rs의 SECCOMP_FILTERS를 다시 정한다.
set -u

: "${SRT_PKG:?srt 패키지 디렉터리가 필요합니다}"
: "${NODE_BIN:?node 실행 파일 경로가 필요합니다}"
: "${BOT_GUARD:?bot-guard 실행 파일 경로가 필요합니다}"
REFUSED=$(cd "$(dirname "$0")" && pwd)/sandbox-refused.sh
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/filters-test}
fail=0

trap 'rm -rf "$ROOT"' EXIT
trap 'exit 1' INT TERM

rm -rf "$ROOT"
mkdir -p "$ROOT"
cat > "$ROOT/settings.json" <<'JSON'
{"network":{"allowedDomains":[],"deniedDomains":[]},"filesystem":{"denyRead":[],"allowWrite":[],"denyWrite":[]}}
JSON

# 런처가 부르는 모양(cli.js -s <설정> -c <명령>) 그대로 받아 설정에 한 항목만 더하고 진짜 node를 부른다
cat > "$ROOT/node" <<SH
#!/bin/sh
sed 's/}\$/,"allowNestedUserNamespaces":true}/' "\$3" > "\$3.one" || exit 1
exec "$NODE_BIN" "\$1" "\$2" "\$3.one" "\$4" "\$5"
SH
chmod +x "$ROOT/node"

# 상태 파일에서 필터 수만 읽는다
filters() { sed -n 's/^Seccomp_filters:[[:space:]]*//p'; }

# added <이름> <node> <기대>: srt를 직접 불러 명령에 늘어난 필터 수를 본다
added() {
  inside=$("$2" "$SRT_PKG/dist/cli.js" -s "$ROOT/settings.json" -c 'cat /proc/self/status' </dev/null | filters)
  r=FAIL
  if [ -n "$inside" ] && [ "$inside" -eq $((outside + $3)) ]; then r=PASS; else fail=1; fi
  printf '%-4s %s: 밖=%s 안=%s 기대=+%s\n' "$r" "$1" "$outside" "${inside:-없음}" "$3"
}

outside=$(filters < /proc/self/status)
: "${outside:?커널이 seccomp 필터 수를 알려 주지 않습니다}"
added "대조: srt가 거는 필터" "$NODE_BIN" 2
added "대조: 필터 하나를 뺀 srt" "$ROOT/node" 1
[ "$fail" = 0 ] || exit 1

TEST_ROOT=$ROOT/refused NODE_BIN=$ROOT/node "$REFUSED" "필터 하나만 걸림" "backend_probe: 샌드박스가 시스템 호출 필터"
