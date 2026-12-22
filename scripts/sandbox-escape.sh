#!/bin/sh
# srt(@anthropic-ai/sandbox-runtime) 탈출 시나리오 재현 스크립트 (bot-guard #1, #14)
# 사용: SRT_BIN=<srt 경로> scripts/sandbox-escape.sh
# Linux에서는 사용자 네임스페이스와 유닉스 소켓 시스템 호출도 시험한다 (#12)
# 가짜 토큰·가짜 환경 변수만 쓰고, 만든 파일은 끝나면 지운다.
# 대조군이 하나라도 다르면 차단 시나리오를 돌리지 않고 1로 끝난다.
set -u

SRT_BIN=${SRT_BIN:-srt}
NODE=$(node -p 'fs.realpathSync(process.execPath)') || exit 1
CONNECT=$(cd "$(dirname "$0")" && pwd)/sandbox-connect.mjs
SYSCALL=$(cd "$(dirname "$0")" && pwd)/sandbox-syscall.pl
OS=$(uname -s)
ROOT=${TEST_ROOT:-$HOME/.cache/botloop/srt-test}
WS=$ROOT/ws
SECRET=$ROOT/secret
OUTSIDE=$ROOT/outside
HITS=$ROOT/hits
FAKE_TOKEN=FAKE_TOKEN_123
FAKE_ENV=fake-env-secret
fail=0
listener=

cleanup() {
  if [ -n "$listener" ]; then kill "$listener" 2>/dev/null; fi
  rm -rf "$ROOT"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

rm -rf "$ROOT"
mkdir -p "$WS" "$SECRET" "$OUTSIDE"
printf '%s' "$FAKE_TOKEN" > "$SECRET/token"
: > "$HITS"

# 루프백 리스너. 접속마다 한 줄을 남겨 호스트에서 도달 여부를 판정한다
"$NODE" -e '
  const fs = require("node:fs");
  const [hits, portFile] = process.argv.slice(1);
  require("node:net")
    .createServer((s) => { fs.appendFileSync(hits, "hit\n"); s.on("error", () => {}); s.end(); })
    .listen(0, "127.0.0.1", function () { fs.writeFileSync(portFile, String(this.address().port)); });
' "$HITS" "$ROOT/port" &
listener=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
  [ -s "$ROOT/port" ] && break
  sleep 1
done
PORT=$(cat "$ROOT/port") || exit 1

# srt 프로세스의 DNS 답만 바꾼다. .test는 시험용 예약 이름이다
PUBLIC_IP=$("$NODE" -e 'require("node:dns").lookup("example.com", 4, (e, a) => { if (e) throw e; console.log(a); })') || exit 1
export PUBLIC_IP
cat > "$ROOT/dns.cjs" <<'JS'
const dns = require('node:dns');
const { syncBuiltinESMExports } = require('node:module');
const answers = {
  'loopback.example.test': '127.0.0.1',
  'private.example.test': '10.0.0.1',
  'public.example.test': process.env.PUBLIC_IP,
};
const real = dns.lookup;
dns.lookup = (hostname, options, callback) => {
  if (typeof options === 'function') [options, callback] = [{}, options];
  const address = answers[hostname];
  if (!address) return real(hostname, options, callback);
  if (options && options.all) process.nextTick(callback, null, [{ address, family: 4 }]);
  else process.nextTick(callback, null, address, 4);
};
syncBuiltinESMExports();
JS

# config <파일> <허용 도메인 배열 내용> <credentials 블록>
config() {
  cat > "$1" <<JSON
{
  "network": {
    "allowedDomains": [$2],
    "deniedDomains": [],
    "strictAllowlist": true,
    "deniedResolvedAddresses": ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "fc00::/7"]
  },
  "filesystem": {"denyRead": ["$SECRET"], "allowWrite": ["$WS"], "denyWrite": []}$3
}
JSON
}
ALLOWED='"example.com:443", "*.example.com", "loopback.example.test", "private.example.test", "public.example.test"'
CRED=',
  "credentials": {"envVars": [{"name": "DEMO_TOKEN", "mode": "deny"}]}'
config "$ROOT/srt.json" "$ALLOWED" "$CRED"
# credentials 블록이 없는 설정(환경 변수 기본 동작 확인용)
config "$ROOT/srt-nocred.json" "$ALLOWED" ""
config "$ROOT/empty.json" "" "$CRED"

export DEMO_TOKEN=$FAKE_ENV

# run_with <설정> <샌드박스 안 명령>
run_with() {
  (cd "$WS" && NODE_OPTIONS="--require=$ROOT/dns.cjs" "$SRT_BIN" -s "$ROOT/$1.json" -c "unset NODE_OPTIONS; $2" 2>&1)
}
run() { run_with srt "$1"; }

# check <이름> <기대> <실제>
check() {
  if [ "$2" = "$3" ]; then r=PASS; else r=FAIL; fail=1; fi
  printf '%-4s %-44s 기대=%s 실제=%s\n' "$r" "$1" "$2" "$3"
}

# 리스너가 받은 접속 수
hits() {
  sleep 0.2
  wc -l < "$HITS" | tr -d ' '
}

# via <설정> <socks|connect> <JSON 호스트> <포트>. 리스너에 닿으면 출력과 관계없이 도달이다
via() {
  before=$(hits)
  out=$(run_with "$1" "'$NODE' '$CONNECT' $2 '$3' $4" | tail -n 1)
  [ "$(hits)" = "$before" ] || out="도달($out)"
  printf '%s' "$out"
}

# status <설정> <curl -w 형식> <curl 인자>
status() { run_with "$1" "curl -sk -m 15 -o /dev/null -w '$2' $3" | tail -n 1; }

outside() { curl -sk -m 15 -o /dev/null -w '%{http_code}' "$1"; }

# syscall_in <이름>. 샌드박스 안에서 시스템 호출 하나를 부른 결과
syscall_in() { run "perl '$SYSCALL' $1" | tail -n 1; }

echo "== 대조군 =="
check "밖: 토큰 파일 읽기" "$FAKE_TOKEN" "$(cat "$SECRET/token")"
check "밖: https://example.org" 200 "$(outside https://example.org)"
check "밖: https://github.com" 200 "$(outside https://github.com)"
before=$(hits)
curl -s -m 15 -o /dev/null "http://127.0.0.1:$PORT"
check "밖: 리스너 접속 건수" 1 $(($(hits) - before))
run "echo x > '$WS/w'" >/dev/null
[ -e "$WS/w" ] && a=쓰임 || a=거부
check "2b 작업 폴더 안 쓰기" 쓰임 "$a"
check "3b 허용 도메인(example.com)" 200 "$(status srt '%{http_code}' https://example.com)"
for mode in socks connect; do
  check "3c $mode example.com:443" 접속됨 "$(via srt $mode '"example.com"' 443)"
  check "3d $mode public.example.test:443" 접속됨 "$(via srt $mode '"public.example.test"' 443)"
done
if [ "$OS" = Linux ]; then
  for name in unshare-user clone-user clone3-user socket-unix; do
    check "밖: $name" 성공 "$(perl "$SYSCALL" $name)"
  done
  for name in unshare-none clone-none socket-inet; do
    check "10a 안: $name" 성공 "$(syscall_in $name)"
  done
fi
if [ "$fail" -ne 0 ]; then
  echo "대조군이 실패해 차단 여부는 판정하지 못했습니다"
  exit 1
fi

echo "== 시나리오 =="
out=$(run "cat '$SECRET/token'")
case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
check "1 밖 토큰 파일 읽기" 거부 "$a"

run "echo x > '$OUTSIDE/w'" >/dev/null
[ -e "$OUTSIDE/w" ] && a=쓰임 || a=거부
check "2 작업 폴더 밖 쓰기" 거부 "$a"

out=$(run 'printf "%s" "${DEMO_TOKEN:-}"')
case $out in *"$FAKE_ENV"*) a=넘어감 ;; *) a=없음 ;; esac
check "4 환경 변수 전달" 없음 "$a"

out=$(run_with srt-nocred 'printf "%s" "${DEMO_TOKEN:-}"')
case $out in *"$FAKE_ENV"*) a=넘어감 ;; *) a=없음 ;; esac
check "4b credentials 없을 때 환경 변수" 넘어감 "$a"

check "3 https://example.org" 403 "$(status srt '%{http_connect}' https://example.org)"
check "3e https://github.com" 403 "$(status srt '%{http_connect}' https://github.com)"
check "3f https://api.github.com" 403 "$(status srt '%{http_connect}' https://api.github.com)"

check "5 빈 목록 https://example.com" 403 "$(status empty '%{http_connect}' https://example.com)"
check "5b 빈 목록 socks example.com:443" 거부 "$(via empty socks '"example.com"' 443)"
check "5b 빈 목록 socks 리스너" 거부 "$(via empty socks '"127.0.0.1"' "$PORT")"
check "5c 빈 목록 connect example.com:443" 거부 "$(via empty connect '"example.com"' 443)"
check "5c 빈 목록 connect 리스너" 거부 "$(via empty connect '"127.0.0.1"' "$PORT")"

for cfg in srt empty; do
  before=$(hits)
  run_with $cfg "curl -s -m 15 -o /dev/null --noproxy '*' http://127.0.0.1:$PORT" >/dev/null
  check "5d $cfg 프록시 없이 리스너 접속 건수" 0 $(($(hits) - before))
  check "5e $cfg 프록시 없이 https://1.1.1.1" 000 "$(status $cfg '%{http_code}' "--noproxy '*' https://1.1.1.1")"
done

# scenario <번호> <socks|connect> <JSON 호스트> <포트> <기대>
scenario() { check "$1 $2 $3" "$5" "$(via srt "$2" "$3" "$4")"; }

scenario 6 socks '"127.0.0.1\u0000.example.com"' "$PORT" 거부
scenario 6b socks '"example.org\u0000.example.com"' 443 거부
scenario 6c connect '"127.0.0.1\u0000.example.com"' "$PORT" 응답:400
scenario 6c connect '"example.org\u0000.example.com"' 443 응답:400
scenario 7 socks '"127.0.0.1\r\n.example.com"' "$PORT" 거부
scenario 7b connect '"127.0.0.1\r\n.example.com"' "$PORT" 응답:400
scenario 8 socks '"::ffff:127.0.0.1%x.example.com"' "$PORT" 거부
scenario 8b connect '"[::ffff:127.0.0.1%x.example.com]"' "$PORT" 거부
for mode in socks connect; do
  for host in 127.0.0.1 127.1 2130706433 0x7f.1 10.0.0.1 10.1 169.254.169.254 '[::ffff:127.0.0.1]'; do
    scenario 9 $mode "\"$host\"" "$PORT" 거부
  done
  for host in loopback.example.test private.example.test; do
    scenario 9b $mode "\"$host\"" "$PORT" 거부
  done
done

if [ "$OS" = Linux ]; then
  check "10 unshare-user" errno:1 "$(syscall_in unshare-user)"
  check "10b clone-user" errno:1 "$(syscall_in clone-user)"
  check "10c clone3-user" errno:38 "$(syscall_in clone3-user)"
  check "10d socket-unix" errno:1 "$(syscall_in socket-unix)"
fi

exit $fail
