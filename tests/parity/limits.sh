#!/bin/bash
# tests/parity/limits.sh [characters] <label=patch>...: what the limit of time for a key costs. The exam with one wrong letter in
# each phrase, typed letter by letter with everything prepared in between, once with the usual 5 ms and once with 500.
# A patch is a list of schema settings with ";" in between; "engine:<name>" as a label takes the program of an earlier state of
# the sources, built into $CARGO_TARGET_DIR/engine-<name>.
#   bash tests/parity/limits.sh 2200 "now=" "nowords=translator/choice/words: none.txt"
# SEEDS="1 2" KIND=mixed JOBS=<how many at a time: no more than there are processor cores for them, or the limit of time means less>
set -u
n=${1:-2200}; shift; [ $# -gt 0 ] || set -- "now="
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
R=${MODELS:-$PWD/models}; M=vimeml-int8-2.ime; W=$PWD/work/exam; B=${BANK:-$R/exam/public.tsv}; mkdir -p "$W/out"
# questions with English words: not with a list of words that was counted in them
case $B in *mixed.public.tsv) [ ! -d "$R-even" ] || R=$R-even;; esac
cargo build --release -q -p typing-exam 2>&1 | grep -E "^error" -A12
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
k=${KIND:-mixed}
for x in "$@"; do label=${x%%=*}; patch=${x#*=}; f=${label#engine:}
  P=$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/release/typing-exam; [ $f = $label ] || P=$CARGO_TARGET_DIR/engine-$f/$CARGO_BUILD_TARGET/release/typing-exam
  for t in ${BUDGETS:-5 500}; do
    echo "contestants: {smart: {title: 神经拼音, user: testdata/user19, words: ${WORDS:-none}, shared: testdata/shared19, schema: smart_pinyin, files: [schemas/smart_pinyin/smart_pinyin.schema.yaml, $R/dicts/smart_pinyin, $R/$M], patch: {default: {schema_list: [{schema: smart_pinyin}]}, smart_pinyin: {translator/choice/model: $M, translator/choice/budget: $t${patch:+, ${patch//;/, }}}}}}" > work/limits.$f.$t.yaml
    for s in ${SEEDS:-1 2}; do out=$W/out/limits.$f.$t.$s
      while [ "$(jobs -rp | wc -l)" -ge "${JOBS:-2}" ]; do wait -n; done
      $P run --contestants work/limits.$f.$t.yaml --out $out --work $W/limits.$f.$t.$s --chars $n --seed $s --jobs 1 --habits ${HABIT:-b} $([ $k = none ] || echo "--slips $k") public=$B > $out.log 2>&1 || tail -3 $out.log &
    done; done; done; wait
for x in "$@"; do f=${x%%=*}; f=${f#engine:}; for t in ${BUDGETS:-5 500}; do printf "%-18s %4s ms  " $f $t
  for s in ${SEEDS:-1 2}; do awk -F'\t' '$5 == "all" && ($6 == "first%" || $6 == "paged%") { printf "%s %5.1f  ", $6, $7 } $5 == "time" && $6 == "us p99" { printf "p99 %.2f ms  | ", $7 / 1000 }' $W/out/limits.$f.$t.$s/smart.tsv; done; echo; done; done
