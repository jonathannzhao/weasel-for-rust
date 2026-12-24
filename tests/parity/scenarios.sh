#!/bin/bash
# tests/parity/scenarios.sh: what has to come first after what was typed before: errors, English words, and learning from both.
#   bash tests/parity/scenarios.sh
# The answers are in tests/keys/learn_*.txt; the files that the engine has written are shown afterwards.
cd "$(dirname "$0")/../.."; code=0
for f in tests/keys/learn_errors.txt tests/keys/learn_words.txt; do
  U=work/smart/user.scenario; rm -f $U/typing_errors.tsv $U/english_words.txt
  PATCH="translator/choice/words: smart_pinyin.english.txt" DIR=scenario bash tests/parity/smart.sh $f 5 > work/scenario.txt 2>&1
  grep "^WRONG\|^error\|panicked" work/scenario.txt; grep "answers were known" work/scenario.txt || code=1; grep -q "known, 0 came" work/scenario.txt || code=1
  for x in $U/typing_errors.tsv $U/english_words.txt; do [ -s $x ] && { echo "$(basename $x):"; cut -c1-90 $x; }; done
done
exit $code
