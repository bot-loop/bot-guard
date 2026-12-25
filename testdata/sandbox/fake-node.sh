#!/bin/sh
# 테스트용 가짜 srt. 아무것도 격리하지 않는다.
# 인자: <package_dir>/dist/cli.js -s <설정> -c <명령>
pkg=${1%/dist/cli.js}
printf 'call\n' >> "$pkg/calls"
[ "$4" = -c ] || exit 99
case $5 in
  *bot-guard-*/canary*)
    printf '%s\n' "$5" > "$pkg/probe"
    if [ -e "$pkg/stuck" ]; then : > "$pkg/probing"; exec sleep 60; fi
    if [ -e "$pkg/unsandboxed" ]; then exec /bin/bash -c "$5"; fi
    # 시스템 호출 필터 없이 뜬 샌드박스: 셋째 부분(필터 수 확인)만 실행한다. 가짜 srt는 필터를 더하지 않는다
    if [ -e "$pkg/unfiltered" ]; then s=${5#*; }; s=${s#*; }; /bin/bash -c "${s%%; *}" || exit $?; exit 0; fi
    # 쓰기만 뚫린 샌드박스: 앞 절반(probe-write 만들기)만 실행하고 통과를 알린다
    if [ -e "$pkg/writable" ]; then /bin/bash -c "${5%%;*}"; exit 0; fi
    # 네트워크만 뚫린 샌드박스: 가운데(루프백 접속)만 실행하고 통과를 알린다
    if [ -e "$pkg/networked" ]; then s=${5#*; }; /bin/bash -c "${s%%; *}"; exit 0; fi
    # 읽기만 뚫린 샌드박스: 마지막(canary 읽기)만 실행한다
    if [ -e "$pkg/readable" ]; then exec /bin/bash -c "${5##*; }"; fi
    exit 0 ;;
esac
cp "$3" "$pkg/settings.json"
printf '%s' "$5" > "$pkg/script"
env > "$pkg/env"
exec /bin/bash -c "$5"
