#!/bin/bash
# tests/parity/texts_speed.sh: what texts to learn from cost: deploying them, opening the engine, and each key, with the usual 5 ms
# for the model. The questions are about something else, so this is also what the texts spoil for them.
#   bash tests/parity/texts_speed.sh
set -u
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
M=${MODELS:-$PWD/models}; W=$PWD/work/texts_speed; mkdir -p "$W"
E=$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/typing-exam
cargo build --release -q -p typing-exam 2>&1 | grep -E "^error" -A12 | head -40
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
# the texts of many people, as one of 100,000 characters and one of a million
one() { # name characters
  mkdir -p $W/$1/texts; cp -r testdata/user19/. $W/$1/
  [ $2 = 0 ] || cut -f2 $M/exam/raw/long.tune.tsv | head -c $(($2 * 3)) | iconv -c -f utf-8 -t utf-8 | sed 's/\\n/\n/g' > $W/$1/texts/a.txt
}
rm -rf $W/none $W/book $W/library
one none 0; one book 100000; one library ${LIBRARY:-1500000}
c=0
for n in none book library; do
  echo "contestants: {smart: {title: $n, user: work/texts_speed/$n, words: none, shared: testdata/shared19, schema: smart_pinyin, files: [schemas/smart_pinyin/smart_pinyin.schema.yaml, $M/dicts/smart_pinyin, $M/vimeml-int8-2.ime], patch: {default: {schema_list: [{schema: smart_pinyin}]}, smart_pinyin: {translator/choice/model: vimeml-int8-2.ime, translator/choice/budget: ${BUDGET:-5}}}}}" > $W/$n.yaml
  { taskset -c $c $E run --contestants $W/$n.yaml --out $W/out.$n --work $W/work.$n --chars ${CHARS:-2500} --seed 1 --jobs 1 --habits b public=$M/exam/public.tsv > $W/$n.log 2>&1 || tail -3 $W/$n.log; } &
  c=$((c + 2))
done; wait
for n in none book library; do
  printf "%-8s " $n; awk -F'\t' '$5 == "all" && ($6 == "first%" || $6 == "paged%") { printf "%s %5.1f  ", $6, $7 } $5 == "time" && $6 ~ /^us/ { printf "%s %.2f ms  ", $6, $7 / 1000 } $6 == "ms" { printf "%s %.0f ms ", $5, $7 }' $W/out.$n/smart.tsv
  grep -o "[0-9]* words and.*characters" $W/$n.log | head -1; echo
done
