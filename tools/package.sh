#!/bin/bash
# On Linux, in the project folder: builds everything that gets installed and puts it into work/package, the way
# WeaselRsSetup.exe expects it, into work/package.tar, and into work/weasel-for-rust-<version>-x64.zip to give away.
# Nothing is installed, and nothing is deleted: an older package stays under another name.
#
#   bash tools/package.sh
#
# The debug information of the same build goes to work/symbols.tar.
set -euo pipefail
cd "$(dirname "$0")/.."
crates=${CARGO_HOME:-$HOME/.cargo}/registry/src
# What a program says when it fails names source files. In which folder they were is nobody's business.
for t in X86_64 I686; do
  flags=CARGO_TARGET_${t}_PC_WINDOWS_MSVC_RUSTFLAGS
  export "$flags=${!flags:-} --remap-path-prefix=$crates=crates --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=rust --remap-path-prefix=$PWD=."
done
official=oracle/weasel-0.18.0
ours=crates/weasel-setup/package
to=work/package
# the schema to begin with; its dictionary and its model are too big for the project folder
smart=schemas/smart_pinyin
models=${MODELS:-$PWD/models}
words=$models/dicts/smart_pinyin/smart_pinyin.dict.yaml
english=$models/dicts/smart_pinyin/smart_pinyin.english.txt
model=$models/vimeml-int8-2.ime
model_sum=fd7ce53a13db572a52598e96ca684bd42ffeed0ca31d9fa8cd6d56ecdc977117
model_papers=$models/vimeml/repo

missing=0
for f in $official/data/{default,weasel}.yaml $official/data/{luna_pinyin.dict.yaml,essay.txt,opencc/t2s.json} \
  upstream/weasel/LICENSE.txt upstream/librime/LICENSE $ours/README.txt $ours/licenses/{data,LGPL-3.0,OpenCC-Apache-2.0,smart_pinyin,ported}.txt \
  $smart/smart_pinyin.schema.yaml $smart/README.md "$words" "$english" "$model" "$model_papers"/{LICENSE,LICENSE-EXCEPTION,NOTICE.md}; do
  [ -s "$f" ] || { echo "MISSING: $f"; missing=1; }
done
[ $missing = 0 ] || exit 1

echo "== building"
cargo build --profile dist -p weasel-server -p weasel-deployer -p weasel-setup 2>&1 | grep -E "^error|^warning: unused|Finished"
# this profile is known in this folder only
(cd crates/weasel-tsf && for target in x86_64 i686; do
  cargo build --profile tsf --target $target-pc-windows-msvc 2>&1 | grep -E "^error|^warning: unused|Finished"
done)

for old in $to work/symbols; do
  [ ! -e "$old" ] || mv "$old" "$old-until-$(date +%Y%m%d-%H%M%S)"
done
mkdir -p $to/data/opencc $to/licenses work/symbols/x64 work/symbols/x86
x64=$CARGO_TARGET_DIR/x86_64-pc-windows-msvc x86=$CARGO_TARGET_DIR/i686-pc-windows-msvc

echo "== collecting"
cp "$x64"/dist/WeaselRs{Server,Deployer,Setup}.exe $to/
cp "$x64/tsf/weasel_tsf.dll" $to/WeaselRs.dll
cp "$x86/tsf/weasel_tsf.dll" $to/WeaselRs32.dll
cp "$x64"/dist/WeaselRs{Server,Deployer,Setup}.pdb "$x64/tsf/weasel_tsf.pdb" work/symbols/x64/
cp "$x86/tsf/weasel_tsf.pdb" work/symbols/x86/
cp $official/data/*.{yaml,txt} $to/data/
cp $official/data/opencc/* $to/data/opencc/
cp $smart/smart_pinyin.schema.yaml "$words" "$english" $to/data/
# our look: the file of the original with our colors in it, made by tools/look.pl
perl tools/look.pl < $official/data/weasel.yaml | cmp - $smart/weasel.yaml || { echo "make $smart/weasel.yaml again: perl tools/look.pl < $official/data/weasel.yaml"; exit 1; }
cp $smart/weasel.yaml $to/data/
cp "$model" $to/data/smart_pinyin.model
sed -i 's/^schema_list:\(\r*\)$/&\n  - schema: smart_pinyin\1/' $to/data/default.yaml
# The list of the original also names quick5, which does not come with it. For the engine that is a failed
# deployment, each time.
schemas() { sed -n 's/^  - schema: *\([A-Za-z0-9_]*\)\r*$/\1/p' $to/data/default.yaml; }
for id in $(schemas); do
  [ -f "$to/data/$id.schema.yaml" ] || { sed -i "/^  - schema: *$id\r*\$/d" $to/data/default.yaml; echo "left out of the list of schemas, there are no files for it: $id"; }
done
# what the button "get more schemas" needs
cp $official/{rime-install.bat,7z.exe,7z.dll,7-zip-license.txt,curl.exe,curl-ca-bundle.crt,COPYING-curl.txt} $to/
cp upstream/weasel/LICENSE.txt $to/LICENSE.txt
sed 's/\r*$/\r/' $ours/README.txt > $to/README.txt
cp upstream/librime/LICENSE $to/licenses/librime.txt
cp $ours/licenses/*.txt $to/licenses/
for f in LICENSE LICENSE-EXCEPTION NOTICE.md; do cp "$model_papers/$f" "$to/licenses/smart_pinyin.model-${f%.md}.txt"; done
# The libraries linked in: which, and once each of their licence texts, those of the fonts and tables in them as well.
{
  echo "The programs contain these Rust libraries. The texts of their licences follow."
  echo
  cargo tree -p weasel-server -p weasel-deployer -p weasel-setup -p weasel-tsf -e normal --prefix none -f '{p} | {l} | {r}' |
    grep -v '(/' | sed 's/ (\*)$//' | sort -u | tee work/crates.txt
  while read -r name version _; do
    for f in "$crates"/*/"$name-${version#v}"/{LICENSE,LICENCE,COPYING,license}* "$crates"/*/"$name-${version#v}"/assets/*LICENSE*; do
      [ ! -f "$f" ] || sha256sum "$f"
    done
  done < work/crates.txt | sort | awk '{ sum = $1; sub(/^[^ ]+ +/, ""); names[sum] = names[sum] "\n" $0; file[sum] = $0 }
    END { for (s in file) print file[s] }' | sort | while read -r f; do
      printf '\n\n======== %s\n\n' "${f#"$crates"/*/}"
      cat "$f"
    done
} | sed 's/\r*$/\r/' > $to/licenses/rust-libraries.txt
rm work/crates.txt

echo "== checking"
bad=0
for f in $to/WeaselRs*.{exe,dll}; do
  imports=$(llvm-readobj --coff-imports "$f" | sed -n 's/^ *Name: //p' | sort -fu | tr '\n' ' ')
  symbols=$(llvm-readobj --coff-imports "$f" | awk '/Name:/ { d=tolower($2); next } /Symbol:/ { print d "!" $2 }')
  machine=$(llvm-readobj --file-headers "$f" | sed -n 's/^ *Machine: \([A-Z0-9_]*\).*/\1/p')
  subsys=$(llvm-readobj --file-headers "$f" | sed -n 's/^ *MajorSubsystemVersion: \([0-9]*\).*/\1/p')
  echo "$(basename "$f") $machine (subsystem $subsys): $imports"
  # the C runtime has to be inside, and nothing of the original may be needed
  if grep -qiE 'vcruntime|msvcp|api-ms-win-crt|ucrtbase|rime\.dll|\.so' <<< "$imports"; then echo "  WRONG: needs a library that may be missing"; bad=1; fi
  # Windows 7 SP1 compatibility gate: no Win8/Win10+ DLLs or entry points in the static IAT
  if grep -qiE 'api-ms-win-|ext-ms-|combase\.dll|shcore\.dll|bcryptprimitives\.dll|icu\.dll' <<< "$imports"; then
    echo "  WRONG: imports a DLL missing on Windows 7"
    bad=1
  fi
  bad_syms=$(grep -iE '!(WaitOnAddress|WakeByAddress|ProcessPrng|GetSystemTimePreciseAsFileTime|SetThreadInformation|SetProcessInformation|GetDpiFor|SetProcessDpiAwareness|SetThreadDpiAwareness|RoOriginate|RoGetActivation|CreateRandomAccessStream|CoIncrementMTA|GetCurrentPackage|PrefetchVirtualMemory|CopyFile2|CreateFile2|VirtualAlloc2)' <<< "$symbols" || true)
  if [ -n "$bad_syms" ]; then
    echo "  WRONG: imports Win8/Win10+ symbol(s) missing on Windows 7:"
    echo "$bad_syms" | sed 's/^/    /'
    bad=1
  fi
  [ "${subsys:-99}" -le 6 ] || { echo "  WRONG: MajorSubsystemVersion $subsys > 6 (not Win7 compatible)"; bad=1; }
  case $f in *32.dll) want=IMAGE_FILE_MACHINE_I386 ;; *) want=IMAGE_FILE_MACHINE_AMD64 ;; esac
  [ "$machine" = $want ] || { echo "  WRONG: not $want"; bad=1; }
done
wrong() { echo "  WRONG: $*"; bad=1; }
if grep -rlaF "$HOME/" $to; then wrong "these name a folder of this computer"; fi
grep -A1 '^schema_list:' $to/data/default.yaml | grep -q -- '- schema: smart_pinyin' || wrong "smart_pinyin is not the first schema in data/default.yaml"
echo "schemas to choose from at first: $(schemas | tr '\n' ' ')"
# licenses/smart_pinyin.txt names a version, which has to be the one that is packed
grep -q "$(sha256sum < "$words" | cut -d' ' -f1)" $smart/README.md || wrong "$words is not the dictionary described in $smart/README.md"
[ "$(sha256sum < $to/data/smart_pinyin.model | cut -d' ' -f1)" = $model_sum ] || wrong "$model is not the model that was chosen"
grep -q 'model: *smart_pinyin\.model' $to/data/smart_pinyin.schema.yaml || wrong "the schema does not name smart_pinyin.model, so the model is not used"
grep -q 'words: *smart_pinyin\.english\.txt' $to/data/smart_pinyin.schema.yaml || wrong "the schema does not name smart_pinyin.english.txt, so there are no English words"
# setup itself says whether something is missing, and it has to take every file along
plan=$(wine $to/WeaselRsSetup.exe /s --dry-run | tr -d '\r') || { echo "WRONG: setup refuses the package: $plan"; bad=1; }
planned=$(grep -c '^  copy file' <<< "$plan" || true)
files=$(find $to -type f | wc -l)
echo "setup copies $planned of $files files"
[ "$planned" = "$files" ] || bad=1

echo "== files: size, SHA-256, name"
(cd $to && find . -type f -printf '%P\n' | LC_ALL=C sort | while read -r f; do
  printf '%9d  %s  %s\n' "$(stat -c %s "$f")" "$(sha256sum < "$f" | cut -d' ' -f1)" "$f"
done) | tee work/package-files.txt
echo "$files files, $(du -sb $to | cut -f1) bytes; as .tar.xz $(tar -C work -c package | xz -T0 -6 | wc -c) bytes"
tar -C work -cf work/package.tar package
tar -C work -cf work/symbols.tar symbols
# as it is given away
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name=weasel-for-rust-$version zip=$PWD/work/weasel-for-rust-$version-x64.zip
rm -rf work/zip "$zip"; mkdir -p work/zip; cp -r $to work/zip/$name
(cd work/zip && 7z a -bso0 -bsp0 -tzip -mx=9 "$zip" $name) || bad=1
rm -rf work/zip
echo "$zip: $(stat -c %s "$zip") bytes, SHA-256 $(sha256sum < "$zip" | cut -d' ' -f1)"
echo "work/package.tar: $(stat -c %s work/package.tar) bytes, SHA-256 $(sha256sum < work/package.tar | cut -d' ' -f1)"
[ $bad = 0 ] && echo "PACKAGE COMPLETE: work/package, work/package.tar" || { echo "PACKAGE NOT USABLE, see WRONG above"; exit 1; }
