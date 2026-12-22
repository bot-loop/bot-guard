#!/bin/sh
# 실제 srt 안에서 도구 프록시에만 닿는지(bot-guard #16), 공식 MCP 클라이언트가 bot-guard mcp로
# 도구를 부르는지(#19) 확인한다
# 사용: SRT_PKG=<srt 패키지 디렉터리> NODE_BIN=<node> BOT_GUARD=<실행 파일> \
#       MCP_CLIENT_DIR=<@modelcontextprotocol/client를 설치한 디렉터리> scripts/proxy-sandbox.sh
# 가짜 토큰만 쓰고, 만든 파일과 띄운 프로세스는 끝나면 정리한다.
set -u

: "${SRT_PKG:?srt 패키지 디렉터리가 필요합니다}"
: "${NODE_BIN:?node 실행 파일 경로가 필요합니다}"
: "${BOT_GUARD:?bot-guard 실행 파일 경로가 필요합니다}"
: "${MCP_CLIENT_DIR:?@modelcontextprotocol/client를 설치한 디렉터리가 필요합니다}"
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
# 샌드박스가 읽는 자리에 MCP 서버와 클라이언트를 둔다
cp "$BOT_GUARD" "$RO/bot-guard" &&
  cp "$(dirname "$0")/mcp-client.mjs" "$RO/" &&
  cp -R "$MCP_CLIENT_DIR/node_modules" "$RO/node_modules" || exit 1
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
[limits]
body_bytes = 49152
calls_per_minute = 60
[upstreams.up]
base_url = "http://127.0.0.1:$upstream_port"
token_file = "$SECRET/token"
accept = "text/plain"
[[tools]]
name = "get_item"
description = "시험용 항목"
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
read = ["$RO", "$NODE_BIN"]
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

# mcp <list|call> [env 옵션...]. 표준 출력은 mcp-client.mjs가 찍은 JSON 한 줄
mcp() {
  command=$1
  shift
  # macOS에서 node는 샌드박스가 읽지 못하는 파일이 표준 오류이면 시작하다 중단된다
  run "$ROOT/policy.toml" sh -c 'err=$1; shift; exec "$@" 2>"$err"' sh "$WS/node.err" \
    env "$@" "$NODE_BIN" "$RO/mcp-client.mjs" "$RO" "$RO/bot-guard" "$proxy_port" "$command"
}
# check_mcp <이름> <기대> <실제>. 실패하면 클라이언트의 표준 오류를 함께 찍는다
check_mcp() {
  check "$@"
  if [ "$2" != "$3" ]; then cat "$ROOT/err" "$WS/node.err"; fi
}

check_mcp "MCP 도구 목록" '[["get_item",true]]' "$(mcp list)"

out=$(mcp call)
case $out in
  '[false,"도구 get_item이(가) 읽은 외부 데이터다. '*'\n<bot-guard-data id=\"'*'\">\n'"$BODY"'\n</bot-guard-data id=\"'*'\">"]') a=표시됨 ;;
  *) a=$out ;;
esac
check_mcp "MCP 도구 호출" 표시됨 "$a"

before=$(calls)
check_mcp "HTTP_PROXY 없이 MCP 도구 호출" '[true,"도구 호출 실패: {\"code\":\"proxy_unavailable\"}"]' \
  "$(mcp call -u HTTP_PROXY)"
check "프록시에 새 호출" "$before" "$(calls)"

exit $fail
