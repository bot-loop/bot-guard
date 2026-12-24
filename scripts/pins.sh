#!/bin/sh
# 다른 저장소의 고정 커밋에서 생성 파일을 만든다. --check는 저장소의 파일과 견주기만 한다.
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mode=${1-write}
case $mode in write | --check) ;; *) echo "사용: scripts/pins.sh [--check]" >&2; exit 2 ;; esac

# 포크의 커밋도 해시로 받아지므로 main에 있는 커밋인지 확인한다.
on_main() {
  printf '%s\n' "$2" | grep -Eqx '[0-9a-f]{40}' || { echo "커밋 형식이 아님: $2" >&2; exit 1; }
  git -C "$work/$1" merge-base --is-ancestor "$2" main || { echo "$1 main에 없는 커밋: $2" >&2; exit 1; }
}

emit() {
  if [ "$mode" = --check ]; then diff -u "$2" "$1"; else cp "$1" "$2"; fi
}

git clone -q --bare --single-branch --branch main https://github.com/bot-loop/ontology "$work/ontology"
: > "$work/lines"
# 마지막 줄에 개행이 없으면 read는 값을 채우고도 실패를 돌려준다.
while IFS= read -r commit || [ -n "$commit" ]; do
  on_main ontology "$commit"
  mkdir "$work/$commit"
  git -C "$work/ontology" archive -o "$work/$commit.tar" "$commit" actions
  tar -xf "$work/$commit.tar" -C "$work/$commit"
  for file in "$work/$commit"/actions/*.yaml; do
    yq -o=json -I0 '.' "$file" > "$work/one.json"
    # 버전은 ontology의 lint actions와 같이 파일 바이트의 SHA-256 앞 16자다.
    jq -ce --arg v "$(shasum -a 256 "$file" | cut -c1-16)" '.version = $v' "$work/one.json" >> "$work/lines"
  done
done < defs/ontology-commits.txt
jq -se 'if length == 0 then error("정의가 없음") else unique_by([.id, .version]) end' "$work/lines" > "$work/actions.json"
emit "$work/actions.json" defs/actions.json

git clone -q --bare --single-branch --branch main https://github.com/bot-loop/bot-record "$work/bot-record"
commit=$(cat testdata/bot-record/commit.txt)
on_main bot-record "$commit"
git -C "$work/bot-record" show "$commit:schema/bot-record.yaml" > "$work/schema.yaml"
yq -o=json -I0 '.span' "$work/schema.yaml" > "$work/schema.json"
jq -e '{required, keys: ([.[]] | add | sort)}' "$work/schema.json" > "$work/span-keys.json"
emit "$work/span-keys.json" testdata/bot-record/span-keys.json
