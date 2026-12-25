#!/bin/bash
# tests/parity/typing.sh <seed> <inputs> [schema...]: somebody types, chooses, corrects and commits; the whole
# engine against the official one, with everything both learn on the way. One process per schema and engine.
#   bash tests/parity/typing.sh 1 300
# OWN=1: with the user dictionary in testdata/user19; then no text is shown, only where the first difference is.
set -u
seed=$1; inputs=$2; shift 2
[ $# -gt 0 ] || set -- luna_pinyin_simp luna_pinyin
B=${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-msvc/release
O=oracle/librime-1.19.0-x64/dist/lib/rime.dll
cargo build --release -q -p rime-capi -p oracle 2>&1 | grep -E "^error" -A9
[ "${PIPESTATUS[0]}" = 0 ] || exit 1
T=work/typing; mkdir -p $T
wine $B/oracle.exe typist --seed $seed --inputs $inputs --out $T/keys.$seed.tsv --dll x
# compiled once by each engine
for w in official mine; do
  d=$T/base.$w
  [ -d $d/build ] && continue
  mkdir -p $d; cp testdata/user19/*.yaml $d/; sed -i '/sync_dir/d' $d/installation.yaml
  if [ $w = mine ]; then dll=$B/rime_rs.dll; else dll=$O; fi
  printf 'patch:\n  schema_list:\n    - schema: luna_pinyin_simp\n    - schema: luna_pinyin\n    - schema: luna_pinyin_fluency\n    - schema: luna_quanpin\n    - schema: double_pinyin_mspy\n    - schema: bopomofo\n' > $d/default.custom.yaml
  [ $w = mine ] && printf '  user_dict/discard_aged: true\n' >> $d/default.custom.yaml
  wine $B/oracle.exe deploy --dll $dll --shared testdata/shared19 --user $d --log $d/log > $d.log 2>&1 &
done
wait
one() { # schema engine
  d=$T/$1.$seed.$2
  rm -rf $d; mkdir -p $d; cp -a $T/base.$2/. $d/
  [ "${OWN:-}" ] && cp -r testdata/user19/luna_pinyin.userdb $d/
  if [ $2 = mine ]; then dll=$B/rime_rs.dll; else dll=$O; fi
  wine $B/oracle.exe record --dll $dll --shared testdata/shared19 --user $d --schema $1 --keys $T/keys.$seed.tsv --out $d.txt --log $d/log > $d.log 2>&1
  rm -rf $d
}
for s in "$@"; do one $s official & one $s mine & done
wait
for s in "$@"; do
  a=$T/$s.$seed.official.txt; b=$T/$s.$seed.mine.txt
  n=$(diff $a $b | grep -c '^<')
  echo "$s seed $seed: $(wc -l < $a) steps, $n different"
  [ "$n" = 0 ] && [ "$(wc -l < $a)" = "$(wc -l < $b)" ] && { rm -f $a $b; continue; }
  at=$(cmp $a $b | sed 's/.*line //')
  echo "  first at line $at: $(head -n $at $a | grep '^##' | tail -1 | cut -c1-300)"
  if [ -z "${OWN:-}" ]; then sed -n "$((at-1)),${at}p" $a | cut -c1-600; echo "  mine:"; sed -n "${at}p" $b | cut -c1-600; fi
done
