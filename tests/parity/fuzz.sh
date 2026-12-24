#!/bin/bash
# tests/parity/fuzz.sh <seconds> <seed> [processes]: random typing with the new order of candidates; see fuzz_smart.rs
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
M=${MODELS:-$PWD/models}; D=work/smart; S=$D/shared
cmp -s $M/dicts/smart_pinyin/smart_pinyin.dict.yaml $S/smart_pinyin.dict.yaml || { mkdir -p $S; cp -r testdata/shared19/. $S/; cp $M/dicts/smart_pinyin/smart_pinyin.dict.yaml $S/; }
cp -u $M/vimeml-*.ime $M/dicts/smart_pinyin/smart_pinyin.english.txt $S/; cp schemas/smart_pinyin/*.yaml $S/
cargo build --release -q -p rime-capi --example fuzz_smart 2>&1 | grep -E "^error" -A12 | head -60
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
one() {
  U=$D/fuzz.$1; mkdir -p $U; rm -rf $U/*.userdb $U/*.habits
  printf 'patch:\n  schema_list:\n    - schema: smart_pinyin\n' > $U/default.custom.yaml
  # with enough time, and with too little
  printf 'patch:\n  translator/choice/model: vimeml-int8-2.ime\n  translator/choice/budget: %s\n' "$2" > $U/smart_pinyin.custom.yaml
  ${CARGO_TARGET_DIR:-target}/$CARGO_BUILD_TARGET/release/examples/fuzz_smart $S $U smart_pinyin $3 $1 2>&1 | grep -v "grammar database\|^stack\|^ *[0-9]*:\|^ *at " | tail -${LINES_SHOWN:-12}
}
i=0
while [ $i -lt ${3:-8} ]; do
  case $((i % 4)) in 0) b=0;; 1) b=1;; *) b=6;; esac; b=${BUDGET:-$b}
  one $(($2 + i)) $b $1 &
  i=$((i + 1))
done
wait
