#!/bin/bash
# tests/parity/versus.sh [characters]: luna_pinyin_simp as it comes with the official program against smart_pinyin, on questions
# with one wrong letter in everything that is typed at once, and on sentences with English words. How often the first candidate is
# right, for words and for phrases. Both type letter by letter; the model has the usual 5 ms for a key.
#   bash tests/parity/versus.sh 2500
# README, the lower half of the picture with the bars.
# SEEDS="1 2 3". ENGLISH=<bank of sentences with English words>, WORDS_FROM=<models folder whose English words are not from there>
set -u
n=${1:-2500}; seeds=${SEEDS:-1 2 3}
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu RAYON_NUM_THREADS=1
M=${MODELS:-$PWD/models}
# the shipped list of English words was counted in the pages from which our own sentences are; see tools/typing-exam/even.sh
E=${WORDS_FROM:-$M}; [ "${WORDS_FROM:-}${ENGLISH:-}" ] || [ ! -d "$M-even" ] || E=$M-even
W=$PWD/work/versus; mkdir -p "$W/out"
cargo build --release -q -p typing-exam 2>&1 | grep -E "^error" -A12 | head -40
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
P=$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/release/typing-exam; model=vimeml-int8-2.ime
write() { # file, folder of models
  cat > "$1" <<X
contestants:
  luna: {title: 朙月拼音简化字, user: testdata/user19, words: none, shared: testdata/shared19, schema: luna_pinyin_simp}
  smart: {title: 神经拼音, user: testdata/user19, words: none, shared: testdata/shared19, schema: smart_pinyin, files: [schemas/smart_pinyin/smart_pinyin.schema.yaml, $2/dicts/smart_pinyin, $2/$model], patch: {default: {schema_list: [{schema: smart_pinyin}]}, smart_pinyin: {translator/choice/model: $model, translator/choice/budget: 5}}}
X
}
write "$W/slips.yaml" "$M"; write "$W/english.yaml" "$E"
for s in $seeds; do for kind in slips english; do
  while [ "$(jobs -rp | wc -l)" -ge "${JOBS:-2}" ]; do wait -n; done
  if [ $kind = slips ]; then more="--slips mixed"; bank=$M/exam/public.tsv; else more=; bank=${ENGLISH:-$M/english/mixed.public.tsv}; fi
  "$P" run --contestants "$W/$kind.yaml" --out "$W/out/$kind.$s" --work "$W/$kind.$s" --chars $n --seed $s --jobs 1 --habits ab $more public="$bank" > "$W/out/$kind.$s.log" 2>&1 || tail -3 "$W/out/$kind.$s.log" &
done; done; wait
for kind in slips english; do for h in a b; do for c in luna smart; do
  for s in $seeds; do awk -F'\t' -v h=$h '$4 == h && $5 == "all" && ($6 == "first%" || $6 == "paged%") { print $6, $7 }' "$W/out/$kind.$s/$c.tsv"; done |
    awk -v t="$kind $h $c" '{ s[$1] += $2; k[$1]++; all[$1] = all[$1] " " $2 } END { printf "%-16s first %5.1f  (%s )  paged %5.1f\n", t, s["first%"] / k["first%"], all["first%"], s["paged%"] / k["paged%"] }'
done; done; done
