#!/bin/bash
# tests/parity/smart.sh <file of "text before<TAB>keys"> [candidates]: candidates of the new order
#   MODEL=vimeml-int8-2.ime (none: without a model), MODELS=<folder>, PATCH="translator/choice/slips/most: 0"
#   DIR=<name of another user folder, to run several at the same time>
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
M=${MODELS:-$PWD/models}; MODEL=${MODEL-vimeml-int8-2.ime}
cargo build --release -q -p rime-capi --example smart 2>&1 | grep -E "^error" -A12 | head -60
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
D=work/smart; S=$D/shared
if [ ! -f $S/smart_pinyin.dict.yaml ] || ! cmp -s $M/dicts/smart_pinyin/smart_pinyin.dict.yaml $S/smart_pinyin.dict.yaml; then
  mkdir -p $S; cp -r testdata/shared19/. $S/
  cp $M/dicts/smart_pinyin/smart_pinyin.dict.yaml $S/; cp $M/vimeml-*.ime $S/
fi
cp ${SCHEMA:-schemas/smart_pinyin}/*.yaml $S/; rm -f $S/smart_pinyin_model.yaml # that one is for the other kind of model
 cp -u $M/vimeml-*.ime $M/dicts/smart_pinyin/smart_pinyin.english.txt $S/
U=$D/user${DIR:+.$DIR}; mkdir -p $U
printf 'patch:\n  schema_list:\n    - schema: smart_pinyin\n' > $U/default.custom.yaml
if [ "$MODEL" ]; then printf 'patch:\n  translator/choice/model: %s\n%s' "$MODEL" "${PATCH:+  $PATCH
}" > $U/smart_pinyin.custom.yaml; else rm -f $U/smart_pinyin.custom.yaml; fi
[ "${KEEP:-}" ] || rm -rf $U/smart_pinyin.habits $U/smart_pinyin.userdb
exec ${CARGO_TARGET_DIR:-target}/$CARGO_BUILD_TARGET/release/examples/smart $S $U smart_pinyin "$@"
