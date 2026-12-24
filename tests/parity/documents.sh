#!/bin/bash
# Somebody writes a long text; the engine learns from the first part, and the exam is about the rest.
#   bash tests/parity/documents.sh make                the questions, from models/exam/raw/long.*.tsv
#   bash tests/parity/documents.sh run tune|final [options of `typing-exam documents`]
# BUDGET=<ms for the model>: more than the usual 5 when the computer is busy with other things as well.
# V=<file>: more contestants, "name key=value ..." in each line, keys below translator/choice, or anywhere with a / before them.
set -u
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu RAYON_NUM_THREADS=2
M=${MODELS:-$PWD/models}; W=$PWD/work/exam; mkdir -p "$W"
E=$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/typing-exam
cargo build --release -q -p typing-exam 2>&1 | grep -E "^error" -A12 | head -40
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
command=$1; shift
case $command in
  make)
    for n in tune final; do $E bank --dicts $M/dicts --out $M/exam/long.$n.tsv long=$M/exam/raw/long.$n.tsv & done; wait;;
  run)
    bank=$1; shift
    Y=$W/documents.$$.yaml
    one() { # name settings
      local more=; for kv in $2; do
        case $kv in /*) more="$more, ${kv%%=*}: ${kv#*=}"; more="${more/, \//, }";; *) more="$more, translator/choice/${kv%%=*}: ${kv#*=}";; esac
      done
      echo "  $1: {title: $1, user: testdata/user19, words: none, shared: testdata/shared19, schema: smart_pinyin, files: [schemas/smart_pinyin/smart_pinyin.schema.yaml, $M/dicts/smart_pinyin, $M/vimeml-int8-2.ime], patch: {default: {schema_list: [{schema: smart_pinyin}]}, smart_pinyin: {translator/choice/model: vimeml-int8-2.ime, translator/choice/budget: ${BUDGET:-5}$more}}}"
    }
    { echo "contestants:"; if [ -n "${V:-}" ]; then while read -r name rest; do [ -n "$name" ] && one "$name" "$rest"; done < "$V"; else one now ""; fi; } > $Y
    $E documents --contestants $Y --work $W --other $M/exam/public.tsv "$@" $M/exam/long.$bank.tsv
    rm -f $Y;;
esac
