#!/bin/bash
# On Linux, in the project folder, after tools/package.sh: installs the package in a Wine of its own next to the
# official Weasel, uses it, updates it and removes it again. Every step says whether it passed.
#
#   bash tools/whole.sh
#
# "time" measures instead: from starting setup to the first word, and the space on the disk. A folder after it
# is a copy of your own user folder of the official Weasel, whose data are taken over.
#
#   bash tools/whole.sh time [folder]
#
# "keys" measures what a key costs with such a copy, and with other builds of the server in turns with the
# packaged one. Sentences as people write them, 1 to 12 syllables, and the words of tests/keys/bench.tsv.
#
#   bash tools/whole.sh keys <folder> [other WeaselRsServer.exe ...]
set -euo pipefail
cd "$(dirname "$0")/.."
[ -s work/package/WeaselRsSetup.exe ] || { echo "work/package is missing: run tools/package.sh first"; exit 1; }
test=(cargo test -p weasel-setup --test whole)
name=the_whole_package
if [ "${1:-}" = time ] || [ "${1:-}" = keys ]; then
  name=how_long_it_takes
  test+=(--release)
  [ -z "${2:-}" ] || export WEASEL_REAL_USER=$(realpath "$2")
fi
if [ "${1:-}" = keys ]; then
  name=how_fast_it_answers
  export WEASEL_KEYS=$PWD/work/keys.tsv
  others=""
  for other in "${@:3}"; do others="$others${others:+;}Z:$(realpath "$other")"; done
  export WEASEL_OTHER_SERVERS=$others
  # the questions of the typing exam, see INSTALL.md
  perl -ne '
    chomp; my @f = split /\t/;
    for my $run (split / \| /, $f[-1]) {
      my @s = map { m{/(.*)} ? split(/\x27/, $1) : () } split / /, $run;
      next unless @s; @s = @s[0 .. 11] if @s > 12;
      my $g = @s <= 2 ? "1-2" : @s <= 6 ? "3-6" : "7-12";
      print "$g\t", join("", @s), "{space}{space}{space}\n";
    }' "${MODELS:-$PWD/models}/exam/public.tsv" | awk -v s="${SKIP:-0}" -v n="${INPUTS:-90}" 'NR > s && NR <= s + n' > "$WEASEL_KEYS"
  grep -E '^(char|word|sentence|abbr)' tests/keys/bench.tsv >> "$WEASEL_KEYS"
fi
"${test[@]}" --no-run 2>&1 | grep -E "^(error|warning)|^ +-->|^ +\||Finished"
# The computer takes 1 GB, so it is used again. The test leaves it as it was; for a new one rename the folder.
export WINEPREFIX=$PWD/work/computer
if [ ! -d "$WINEPREFIX" ]; then
  wineboot --init > /dev/null 2>&1
  # There is no display here. The original and our server need windows, but nobody has to see them. Wine
  # looks at this only when a session begins, so this one ends.
  wine reg add 'HKCU\Software\Wine\Drivers' /v Graphics /d null /f > /dev/null
  wineserver -k; wineserver -w
fi
code=0
timeout -k 5 "${SECONDS_ALLOWED:-600}" "${test[@]}" -- --ignored --nocapture $name || code=$?

# The computer restarts. What was in use has to be gone then.
in_use() { find "$WINEPREFIX/drive_c" -name 'WeaselRS*.old' | wc -l; }
before=$(in_use)
wineserver -k || true; wineserver -w
wineboot > /dev/null 2>&1
after=$(in_use)
wineserver -k || true
if [ "$after" = 0 ]; then
  echo "STEP passed a restart: $before files that were in use, none afterwards"
else
  echo "STEP FAILED a restart: $after of $before files are still there"; code=1
fi
exit $code
