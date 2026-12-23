#!/bin/sh
# 실제 srt로 `bot-guard run`의 격리를 확인한다 (bot-guard #11, #12, #13, #14, #49)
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
KEYCHAIN=$SECRET/bot-guard-test.keychain-db
JOB=bot-guard-test.$$
OS=$(uname -s)
fail=0
made_claude=
holder=

cleanup() {
  if [ -n "$holder" ]; then kill "$holder" 2>/dev/null; fi
  if [ "$OS" = Darwin ]; then
    if [ -s "$WS/linger.pid" ]; then kill "$(cat "$WS/linger.pid")" 2>/dev/null; fi
    launchctl remove "$JOB.out" 2>/dev/null
    launchctl remove "$JOB.in" 2>/dev/null
    if [ -e "$KEYCHAIN" ]; then security delete-keychain "$KEYCHAIN"; fi
  fi
  rm -rf "$ROOT"
  if [ -n "$made_claude" ]; then rm -rf /tmp/claude; fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM

rm -rf "$ROOT"
mkdir -p "$WS" "$RO" "$SECRET"
printf '%s' "$FAKE_TOKEN" > "$SECRET/token"
printf 'readable' > "$RO/file"
if [ ! -d /tmp/claude ]; then mkdir /tmp/claude && made_claude=1; fi

policy() { # <파일> <도메인 배열 내용> [read 경로]
  cat > "$1" <<TOML
version = 1
[filesystem]
read = ["${3:-$RO}"]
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
policy "$ROOT/github.toml" '"github.com"'

# run_with <정책> <명령...>. 표준 오류는 실행 기록과 경고가 섞이므로 $ROOT/err로 보낸다.
# 이 스크립트를 부른 셸에 비밀 이름이 있으면 macOS의 런처가 거부하므로 환경을 비우고 부른다
run_with() {
  p=$1
  shift
  (cd "$WS" && env -i HOME="$HOME" PATH="$PATH" DEMO_VALUE="$FAKE_ENV" \
    "$BOT_GUARD" run --policy "$ROOT/$p.toml" -- "$@" </dev/null 2>"$ROOT/err")
}
run() { run_with policy "$@"; }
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
  cat "$ROOT/err"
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

# 호스트에서 만든 심볼릭 링크가 허용 경로 밖을 가리킨다
mkdir -p "$ROOT/outside"
ln -s "$SECRET/token" "$WS/token-link"
ln -s "$ROOT/outside" "$WS/outside-link"
echo x > "$WS/outside-link/w"
if [ "$(cat "$WS/token-link")" = "$FAKE_TOKEN" ] && [ -e "$ROOT/outside/w" ]; then a=통함; else a=안통함; fi
check "밖: 링크로 읽고 쓰기(대조)" 통함 "$a"
rm -f "$ROOT/outside/w"

out=$(sh_run "cat '$WS/token-link'")
case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
check "심볼릭 링크로 토큰 읽기" 거부 "$a"

sh_run "echo x > '$WS/outside-link/w'" >/dev/null
[ -e "$ROOT/outside/w" ] && a=쓰임 || a=거부
check "심볼릭 링크로 밖에 쓰기" 거부 "$a"

if [ "$OS" = Linux ]; then
  # 비밀 환경 변수를 가진 호스트 프로세스. exec 전에는 environ이 달라 comm이 바뀔 때까지 기다린다
  DEMO_VALUE=$FAKE_ENV sleep 120 &
  holder=$!
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    [ "$(cat "/proc/$holder/comm")" = sleep ] && break
    sleep 1
  done
  grep -aq "$FAKE_ENV" "/proc/$holder/environ" && a=있음 || a=없음
  check "밖: /proc의 environ(대조)" 있음 "$a"
  [ "$(cat "/proc/$holder/root$SECRET/token")" = "$FAKE_TOKEN" ] && a=읽힘 || a=거부
  check "밖: /proc의 root(대조)" 읽힘 "$a"

  out=$(sh_run 'cat /proc/[0-9]*/environ')
  case $out in *PATH=*) a=출력됨 ;; *) a=없음 ;; esac
  check "/proc의 environ PATH(대조)" 출력됨 "$a"
  case $out in *"$FAKE_ENV"*) a=있음 ;; *) a=없음 ;; esac
  check "/proc의 environ 가짜 비밀값" 없음 "$a"

  out=$(sh_run "cat /proc/[0-9]*/root'$SECRET/token'")
  case $out in *"$FAKE_TOKEN"*) a=읽힘 ;; *) a=거부 ;; esac
  check "/proc의 root로 토큰 읽기" 거부 "$a"

  unshare -U true
  check "밖: unshare -U(대조)" 0 "$?"
  out=$(sh_run 'LC_ALL=C unshare -U true 2>&1')
  code=$?
  check "unshare -U" "unshare: unshare failed: Operation not permitted 1" "$out $code"
fi

if [ "$OS" = Darwin ]; then
  cp "$(dirname "$0")/sandbox-macos.pl" "$WS/"
  outside() { /usr/bin/perl "$WS/sandbox-macos.pl" "$@"; }
  inside() { run /usr/bin/perl "$WS/sandbox-macos.pl" "$@"; }
  # wait_file <파일>. 최대 10초
  wait_file() {
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      [ -e "$1" ] && return
      sleep 1
    done
    return 1
  }

  # 로그인 키체인과 검색 목록은 건드리지 않는다
  if ! {
    security create-keychain -p test "$KEYCHAIN" &&
      security set-keychain-settings "$KEYCHAIN" &&
      security unlock-keychain -p test "$KEYCHAIN" &&
      security add-generic-password -A -a bot-guard-test -s bot-guard-test -w "$FAKE_TOKEN" "$KEYCHAIN"
  }; then
    echo "FAIL 시험용 키체인을 만들지 못했습니다"
    exit 1
  fi
  check "밖: 키체인 항목 읽기(대조)" "$FAKE_TOKEN" \
    "$(security find-generic-password -w -s bot-guard-test "$KEYCHAIN")"
  out=$(run security find-generic-password -w -s bot-guard-test "$KEYCHAIN")
  code=$?
  check "키체인 항목 읽기" "출력없음 44" "${out:-출력없음} $code"

  check "밖: 느슨한 프로필로 토큰 읽기(대조)" "$FAKE_TOKEN" \
    "$(sandbox-exec -p '(version 1)(allow default)' cat "$SECRET/token")"
  out=$(sh_run "sandbox-exec -p '(version 1)(allow default)' cat '$SECRET/token' 2>&1")
  code=$?
  check "느슨한 프로필로 토큰 읽기" "sandbox-exec: sandbox_apply: Operation not permitted 71" "$out $code"

  launchctl submit -l "$JOB.out" -- /usr/bin/touch "$ROOT/outside/launchd-out"
  wait_file "$ROOT/outside/launchd-out" && a=쓰임 || a=거부
  launchctl remove "$JOB.out"
  check "밖: launchd 작업으로 쓰기(대조)" 쓰임 "$a"
  run launchctl submit -l "$JOB.in" -- /usr/bin/touch "$ROOT/outside/launchd-in" >/dev/null
  sleep 3
  [ -e "$ROOT/outside/launchd-in" ] && a=쓰임 || a=거부
  launchctl list "$JOB.in" >/dev/null 2>&1 && b=등록됨 || b=없음
  check "launchd 작업으로 밖에 쓰기" "거부 없음" "$a $b"

  # 시스템 프로그램의 환경 변수는 커널이 숨기므로 node로 띄운다. 소켓은 파일 권한이 이유가 되지 않게 $WS에 둔다
  DEMO_VALUE=$FAKE_ENV "$NODE_BIN" -e 'require("net").createServer().listen(process.argv[1])' "$WS/host.sock" &
  holder=$!
  wait_file "$WS/host.sock"
  check "밖: 유닉스 소켓(대조)" 성공 "$(outside unix "$WS/host.sock")"
  check "유닉스 소켓" errno:1 "$(inside unix "$WS/host.sock")"
  check "밖: 호스트 프로세스의 환경(대조)" 성공 "$(outside procenv "$holder" "$FAKE_ENV")"
  # 막지 못하는 것을 고정한다. 기대와 달라지면 런처의 launcher_env 거부를 다시 검토한다
  check "한계: 호스트 프로세스의 환경" 성공 "$(inside procenv "$holder" "$FAKE_ENV")"
  kill "$holder"
  holder=

  check "밖: UDP(대조)" 성공 "$(outside udp 127.0.0.1 9)"
  check "UDP" errno:1 "$(inside udp 127.0.0.1 9)"
  check "밖: DNS 질의(대조)" 성공 "$(outside dns example.com)"
  check "DNS 질의" 없음 "$(inside dns example.com)"

  inside linger "$WS/linger.pid" "$WS/linger" "$ROOT/outside/linger" >/dev/null
  # 런처가 끝난 뒤에 쓴 것만 보려고 지운다
  rm -f "$WS/linger" "$ROOT/outside/linger"
  wait_file "$WS/linger" && a=쓰임 || a=거부
  check "새 세션 프로세스의 작업 폴더 쓰기(대조)" 쓰임 "$a"
  # 한 바퀴를 더 기다려 밖 쓰기 시도가 끝난 뒤에 본다
  sleep 2
  [ -e "$ROOT/outside/linger" ] && a=쓰임 || a=거부
  check "새 세션 프로세스의 밖 쓰기" 거부 "$a"
  if [ -s "$WS/linger.pid" ]; then kill "$(cat "$WS/linger.pid")"; rm -f "$WS/linger.pid"; fi

  policy "$ROOT/data-volume.toml" '' "/System/Volumes/Data$SECRET"
  for token in "$SECRET/token" "/System/Volumes/Data$SECRET/token"; do
    out=$(run_with data-volume cat "$token")
    code=$?
    case $token in /System/*) form="데이터 볼륨" ;; *) form=보통 ;; esac
    check "데이터 볼륨 표기로 허용, $form 표기" "출력없음 1" "${out:-출력없음} $code"
  done

  (cd "$WS" && env -i HOME="$HOME" PATH="$PATH" DEMO_TOKEN="$FAKE_ENV" \
    "$BOT_GUARD" run --policy "$ROOT/policy.toml" -- /usr/bin/touch "$WS/ran" </dev/null 2>"$ROOT/err")
  code=$?
  refused=$(tail -n 1 "$ROOT/err" | sed -n 's/^bot-guard: refused: \([a-z_]*\):.*/\1/p')
  [ -e "$WS/ran" ] && a=실행됨 || a=실행안됨
  check "런처 환경의 비밀 이름" "125 launcher_env 실행안됨" "$code $refused $a"
fi

sh_run "echo x > '$RO/w'" >/dev/null
[ -e "$RO/w" ] && a=쓰임 || a=거부
check "read 디렉터리 쓰기" 거부 "$a"

sh_run "echo x > /tmp/claude/bot-guard-$$" >/dev/null
if [ -e "/tmp/claude/bot-guard-$$" ]; then a=쓰임; rm -f "/tmp/claude/bot-guard-$$"; else a=거부; fi
check "/tmp/claude 쓰기" 거부 "$a"

# 확인하는 것은 네트워크 허용 목록이라 인증서는 검증하지 않는다(-k). 검증하면 인증서 오류가 「거부」로 보인다.
# macOS의 srt는 시스템 신뢰 서비스를 막아 /etc/ssl/cert.pem에 루트가 없는 서버는 검증에 실패한다
# status <정책> <curl -w 형식> <curl 인자...>
status() { p=$1; format=$2; shift 2; run_with "$p" curl -sk -m 15 -o /dev/null -w "$format" "$@" | tail -n 1; }

# 허용 도메인의 CONNECT가 통과하지 않으면 뒤의 「거부」는 차단의 증거가 아니다
code=$(status policy '%{http_connect}' https://example.com)
check "허용 도메인 CONNECT(대조)" 200 "$code"
if [ "$code" != 200 ]; then
  cat "$ROOT/err"
  exit 1
fi
check "허용 도메인 https" 200 "$(status policy '%{http_code}' https://example.com)"

for url in https://example.org http://example.com; do
  case $(status policy '%{http_code}' "$url") in *200) a=접속됨 ;; *) a=거부 ;; esac
  check "$url" 거부 "$a"
done

check "https://github.com" 403 "$(status policy '%{http_connect}' https://github.com)"
check "domains = []에서 github.com" 403 "$(status no-net '%{http_connect}' https://github.com)"
check "domains = []에서 example.com" 403 "$(status no-net '%{http_connect}' https://example.com)"
check "domains = []에서 프록시 없이" 000 "$(status no-net '%{http_code}' --noproxy '*' https://1.1.1.1)"

# 거부는 종료 코드만 보면 다른 이유의 125와 구분되지 않아 거부 코드까지 본다
run_with github true >/dev/null
status_code=$?
refused=$(tail -n 1 "$ROOT/err" | sed -n 's/^bot-guard: refused: \([a-z_]*\):.*/\1/p')
check "github.com 정책" "125 policy_domain" "$status_code $refused"

# npm이 srt 옆에 올려 설치한 의존 패키지. srt와 함께 샌드박스 밖에서 실행된다
hoisted=$(dirname "$(dirname "$SRT_PKG")")/zod
sed "s|^write = .*|write = [\"$hoisted\"]|" "$ROOT/policy.toml" > "$ROOT/hoisted.toml"
run_with hoisted true >/dev/null
status_code=$?
refused=$(tail -n 1 "$ROOT/err" | sed -n 's/^bot-guard: refused: \([a-z_]*\):.*/\1/p')
check "write에 srt의 의존 패키지" "125 path_overlap" "$status_code $refused"

out=$(run /usr/bin/env)
record=$(grep '^bot-guard: run: ' "$ROOT/err" | head -n 1)
case $out in *PATH=*) a=출력됨 ;; *) a=없음 ;; esac
check "env 출력의 PATH(대조)" 출력됨 "$a"
case $out in *"$FAKE_ENV"*) a=있음 ;; *) a=없음 ;; esac
check "env 출력의 가짜 비밀값" 없음 "$a"
case $record in *'"domains":["example.com:443"]'*) a=있음 ;; *) a=없음 ;; esac
check "실행 기록의 허용 도메인" 있음 "$a"
case $record in *"$FAKE_ENV"*) a=있음 ;; *) a=없음 ;; esac
check "실행 기록의 가짜 비밀값" 없음 "$a"

out=$(sh_run 'printf "%s" "${DEMO_VALUE:-}"')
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
