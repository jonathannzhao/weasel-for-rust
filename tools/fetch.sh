#!/bin/bash
# tools/fetch.sh [data] [official] [older] [exam]: gets what is not in the repository, checks it and puts it where the scripts look.
#
#   data      models/        the dictionary and the language model of smart_pinyin, from our release: for tools/package.sh
#   official  oracle/        the official programs, librime 1.19.0 and Weasel 0.18.0: to compare with
#             upstream/      their sources: some tests look up numbers in them, and the package contains their licences
#             testdata/      the official data files, and a user folder with nothing in it
#   older     Weasel 0.17.4, for tests/parity/speed.sh
#   exam      models/dicts/  the words of rime-ice and of jieba, with which tools/typing-exam makes questions out of texts
#
# Without a word: data and official. Needs bash, curl, git, 7z, xz and sha256sum.
set -euo pipefail
cd "$(dirname "$0")/.."
release=https://github.com/jonathannzhao/weasel-for-rust/releases/download/0.1.0
rime=https://github.com/rime
[ $# -gt 0 ] || set -- data official

get() { # file sha256 url
  mkdir -p "$(dirname "$1")"
  [ -f "$1" ] || { echo "fetching $3"; curl -fL --retry 3 -o "$1.part" "$3"; mv "$1.part" "$1"; }
  echo "$2  $1" | sha256sum -c --quiet || { echo "$1 is not what it should be; delete it and try again"; exit 1; }
}
# The installers have the programs for 32 and for 64 bits under the same names; those for 64 are wanted.
unpack() { # folder archive
  [ ! -d "$1" ] || return 0
  rm -rf "$1.part"; 7z x -bso0 -aou "-o$1.part" "$2"
  local second first
  for second in "$1.part"/*_1.dll "$1.part"/*_1.exe; do
    [ -f "$second" ] || continue
    first=${second%_1.*}.${second##*.}
    if is_64 "$second" && ! is_64 "$first"; then mv "$second" "$first"; else rm "$second"; fi
  done
  mv "$1.part" "$1"
}
is_64() {
  local header; header=$(od -An -tu4 -j60 -N4 "$1")
  [ "$(od -An -tx2 -j$((header + 4)) -N2 "$1" | tr -d ' ')" = 8664 ]
}
source_of() { # folder repository tag
  [ -e "$1" ] || git clone -q --depth 1 --branch "$3" "$2" "$1"
}
for part in "$@"; do
  case $part in
    data)
      get models/dl/models-0.1.0.tar.xz b5887c094762662cf445faeffe4c422978706c0fa7dbb4c64481da03a0f6f3ba $release/models-0.1.0.tar.xz
      tar -C models -xJf models/dl/models-0.1.0.tar.xz;;
    official)
      get oracle/dl/weasel-0.18.0.exe f2eebdc008df4516a3392fb581885974a1af4a66aef8609bbdc9f7910b9943a8 \
        $rime/weasel/releases/download/0.18.0/weasel-0.18.0.0-installer.exe
      get oracle/dl/librime-1.19.0.7z bbe49f598d85f6877637ddc912eb2915cc9e0d3901cf0853d64296ae6606e124 \
        $rime/librime/releases/download/1.19.0/rime-1.19.0-Windows-msvc-x64.7z
      unpack oracle/weasel-0.18.0 oracle/dl/weasel-0.18.0.exe
      unpack oracle/librime-1.19.0-x64 oracle/dl/librime-1.19.0.7z
      source_of upstream/weasel $rime/weasel.git 0.18.0
      source_of upstream/librime $rime/librime.git 1.19.0
      mkdir -p testdata/user19
      [ -e testdata/shared19 ] || cp -r oracle/weasel-0.18.0/data testdata/shared19
      [ -e testdata/user19/default.custom.yaml ] || printf 'patch:\n  schema_list:\n    - schema: luna_pinyin_simp\n    - schema: luna_pinyin\n' > testdata/user19/default.custom.yaml
      [ -e testdata/user19/installation.yaml ] || printf 'installation_id: "test"\n' > testdata/user19/installation.yaml;;
    older)
      get oracle/dl/weasel-0.17.4.exe cf509534a8f5f8af9c98ed7cbb8f135439f145a8cbe7e50ede42bb5b5ab45c29 $rime/weasel/releases/download/0.17.4/weasel-0.17.4.0-installer.exe
      unpack oracle/weasel-0.17.4 oracle/dl/weasel-0.17.4.exe
      mkdir -p testdata
      [ -e testdata/shared13 ] || cp -r oracle/weasel-0.17.4/data testdata/shared13;;
    exam)
      ice=https://raw.githubusercontent.com/iDvel/rime-ice/1b6b7d8f02889df9a7fb17e6597bcb4b3835c8f9/cn_dicts
      get models/dicts/rime-ice/cn_dicts/8105.dict.yaml 1f9a42b91dea6982baee2551981780271aeffd78876662b9c9f324e56b37b120 $ice/8105.dict.yaml
      get models/dicts/rime-ice/cn_dicts/base.dict.yaml 1de30492140ebe050d221f29af612f8ec3c1e8045487c8777c89c131c8e715cb $ice/base.dict.yaml
      get models/dicts/rime-ice/cn_dicts/ext.dict.yaml 028f95be1ebfbbcb7984d5bd8db593e47b754623a35371172e46e36f2d12da27 $ice/ext.dict.yaml
      get models/dicts/jieba/dict.txt 7197c3211ddd98962b036cdf40324d1ea2bfaa12bd028e68faa70111a88e12a8 \
        https://raw.githubusercontent.com/fxsjy/jieba/67fa2e36e72f69d9134b8a1037b83fbb070b9775/jieba/dict.txt
      mkdir -p models/exam/raw;;
    *) echo "data, official, older or exam?"; exit 2;;
  esac
done
echo "there"
