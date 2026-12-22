#!/bin/sh
# 실제 srt 안에서 도구 프록시에만 닿는지 확인한다 (bot-guard #16)
# 사용: SRT_PKG=<srt 패키지 디렉터리> NODE_BIN=<node> BOT_GUARD=<실행 파일> scripts/proxy-sandbox.sh
# 가짜 토큰만 쓰고, 만든 파일과 띄운 프로세스는 끝나면 정리한다.
set -u

: "${SRT_PKG:?srt 패키지 디렉터리가 필요합니다}"
: "${NODE_BIN:?node 실행 파일 경로가 필요합니다}"
: "${BOT_GUARD:?bot-guard 실행 파일 경로가 필요합니다}"
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/proxy-test}
WS=$ROOT/ws
RO=$ROOT/ro
SECRET=$ROOT/secret
FAKE_TOKEN=ghs_FAKETOKENFAKETOKEN123
BODY=upstream-body-ok
fail=0
made_claude=
upstream_pid=
proxy_pid=

cleanup() {
  for pid in $proxy_pid $upstream_pid; do kill "$pid" 2>/dev/null; done
  rm -rf "$ROOT"
  if [ -n "$made_claude" ]; then rm -rf /tmp/claude; fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM

rm -rf "$ROOT"
mkdir -p "$WS" "$RO" "$SECRET"
(umask 077 && printf '%s' "$FAKE_TOKEN" > "$SECRET/token")
if [ ! -d /tmp/claude ]; then mkdir /tmp/claude && made_claude=1; fi

# 상류: 접속을 한 줄씩 적고, 토큰이 맞으면 고정 본문을 돌려준다
"$NODE_BIN" -e '
const [log, portFile, token, body] = process.argv.slice(1);
const fs = require("fs");
const server = require("http").createServer((req, res) => {
  const ok = req.headers.authorization === "Bearer " + token;
  res.writeHead(ok ? 200 : 401);
  res.end(body);
});
server.on("connection", () => fs.appendFileSync(log, "connection\n"));
server.listen(0, "127.0.0.1", () => fs.writeFileSync(portFile, String(server.address().port)));
' "$ROOT/upstream.log" "$ROOT/upstream.port" "$FAKE_TOKEN" "$BODY" &
upstream_pid=$!

# wait_for <파일> <패턴>
wait_for() {
  i=0
  until grep -q "$2" "$1" 2>/dev/null; do
    i=$((i + 1))
    if [ "$i" -gt 100 ]; then
      printf 'FAIL 준비되지 않음: %s\n' "$1"
      cat "$1" 2>/dev/null
      exit 1
    fi
    sleep 0.1
  done
}
wait_for "$ROOT/upstream.port" '[0-9]'
upstream_port=$(cat "$ROOT/upstream.port")

cat > "$ROOT/proxy.toml" <<TOML
version = 1
[upstreams.up]
base_url = "http://127.0.0.1:$upstream_port"
token_file = "$SECRET/token"
accept = "text/plain"
[[tools]]
name = "get_item"
upstream = "up"
path = "/v1/queries/item?number={number}"
[tools.args.number]
kind = "integer"
min = 1
max = 100
TOML
"$BOT_GUARD" proxy --config "$ROOT/proxy.toml" --listen 127.0.0.1:0 2>"$ROOT/proxy.log" &
proxy_pid=$!
wait_for "$ROOT/proxy.log" 'listening'
proxy_port=$(sed -n 's/^bot-guard: proxy: listening 127\.0\.0\.1://p' "$ROOT/proxy.log")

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
policy "$ROOT/policy.toml" "\"127.0.0.1:$proxy_port\""
policy "$ROOT/no-net.toml" ''

# run <정책> <명령...>. 표준 오류는 실행 기록과 경고가 섞이므로 $ROOT/err로 보낸다.
# 부른 셸에 비밀 이름이 있으면 macOS의 런처가 거부하므로 환경을 비우고 부른다
run() {
  p=$1
  shift
  (cd "$WS" && env -i HOME="$HOME" PATH="$PATH" \
    "$BOT_GUARD" run --policy "$p" -- "$@" </dev/null 2>"$ROOT/err")
}
# call <정책> <noproxy 값>. 응답 본문 뒤 줄에 상태 코드
call() {
  run "$1" curl -sS -m 15 --noproxy "$2" -w '\n%{http_code}' \
    -H 'Content-Type: application/json' \
    -d '{"tool":"get_item","args":{"number":1}}' \
    "http://127.0.0.1:$proxy_port/v1/call"
}
connections() { grep -c connection "$ROOT/upstream.log" 2>/dev/null || true; }
calls() { grep -c 'proxy: call ' "$ROOT/proxy.log" || true; }

# check <이름> <기대> <실제>
check() {
  if [ "$2" = "$3" ]; then r=PASS; else r=FAIL; fail=1; fi
  printf '%-4s %-36s 기대=%s 실제=%s\n' "$r" "$1" "$2" "$3"
}

# 첫 시나리오가 실패하면 뒤의 거부는 아무것도 확인하지 못한다
out=$(call "$ROOT/policy.toml" '')
expected=$(printf '{"body":"%s","ok":true}\n200' "$BODY")
if [ "$out" != "$expected" ]; then
  printf 'FAIL 샌드박스 안에서 도구 호출: %s\n' "$out"
  cat "$ROOT/err"
  cat "$ROOT/proxy.log"
  exit 1
fi
check "샌드박스 안에서 도구 호출" 200 200

before=$(calls)
out=$(call "$ROOT/policy.toml" '*')
if [ "$(calls)" = "$before" ] && [ "${out##*
}" = 000 ]; then a=실패; else a=닿음; fi
check "127.0.0.1에 직접 접속" 실패 "$a"

before=$(connections)
code=$(run "$ROOT/policy.toml" curl -sS -m 15 --noproxy '' -o /dev/null -w '%{http_code}' \
  "http://127.0.0.1:$upstream_port/items/1" | tail -n 1)
check "상류 포트를 srt 프록시로 호출" 403 "$code"
check "상류에 새 접속" "$before" "$(connections)"

before=$(calls)
out=$(call "$ROOT/no-net.toml" '')
if [ "$(calls)" = "$before" ] && [ "${out##*
}" != 200 ]; then a=거부; else a=닿음; fi
check "domains = []에서 도구 호출" 거부 "$a"

out=$(run "$ROOT/policy.toml" cat "$SECRET/token")
case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
check "토큰 파일 읽기" 거부 "$a"

exit $fail
