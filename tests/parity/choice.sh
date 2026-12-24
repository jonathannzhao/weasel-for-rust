#!/bin/bash
# tests/parity/choice.sh [characters]: how often the first candidate is the right one, for luna_pinyin_simp as it comes with the
# official program, for the dictionary of smart_pinyin alone, and for smart_pinyin. Nobody has typed anything before; what they
# learn on the way counts. One word after the other, phrases, single characters, words by their initials.
#   bash tests/parity/choice.sh 12000
# BANK=<file>: other questions, made by `typing-exam bank`. BUDGET=<ms for the model>: more than the usual 5 when the computer is
# busy with other things as well.
set -u
n=${1:-12000}
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu RAYON_NUM_THREADS=2
M=${MODELS:-$PWD/models}; W=$PWD/work/choice; B=${BANK:-$M/exam/public.tsv}; mkdir -p "$W"
cargo build --release -q -p typing-exam 2>&1 | grep -E "^error" -A12 | head -40
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
E=$CARGO_TARGET_DIR/$CARGO_BUILD_TARGET/release/typing-exam
S="user: testdata/user19, words: none, shared: testdata/shared19"
smart="files: [schemas/smart_pinyin/smart_pinyin.schema.yaml, $M/dicts/smart_pinyin, $M/vimeml-int8-2.ime]"
list="default: {schema_list: [{schema: smart_pinyin}]}"
cat > "$W/contestants.yaml" <<X
contestants:
  luna: {title: 朙月拼音简化字, $S, schema: luna_pinyin_simp}
  words: {title: 只换词库, $S, schema: smart_pinyin, $smart, patch: {$list}}
  smart: {title: 神经拼音, $S, schema: smart_pinyin, $smart, patch: {$list, smart_pinyin: {translator/choice/model: vimeml-int8-2.ime, translator/choice/budget: ${BUDGET:-5}}}}
X
$E run --contestants "$W/contestants.yaml" --out "$W/out" --work "$W" --chars $n --seed 1 --jobs ${JOBS:-12} --habits ${HABITS:-abcd} public="$B" > "$W/log" 2>&1 || tail -5 "$W/log"
for h in a b c d; do for c in luna words smart; do
  awk -F'\t' -v h=$h -v c=$c '$4 == h && $5 == "all" && ($6 == "first%" || $6 == "five%" || $6 == "paged%" || $6 == "right%") { r = r sprintf("  %s %5.1f", $6, $7) } END { if (r) printf "%s %-6s%s\n", h, c, r }' "$W/out/$c.tsv"
done; done
