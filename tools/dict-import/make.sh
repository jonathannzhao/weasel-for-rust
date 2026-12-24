#!/bin/bash
# Fetches the Wanxiang tables and makes the dictionary of smart_pinyin out of them, in models/dicts.
#   bash tools/dict-import/make.sh
# The release `dict-nightly` changes every few days. If the check fails: look at what is new, then update version
# and checksum here and in schemas/smart_pinyin/README.md.
set -eu
VERSION=2026-12-22
SHA=e71a1639b159b881b8b5aacd121a892c87f2cac631aa1628336d81c9e4227c32
URL=https://github.com/amzxyz/rime-wanxiang-data/releases/download/dict-nightly/dicts.zip
D=${MODELS:-$PWD/models}/dicts; mkdir -p $D/wanxiang $D/smart_pinyin
Z=$D/wanxiang/dicts-$VERSION.zip
[ -f $Z ] || { curl -fsSL -o $Z.part $URL && mv $Z.part $Z; }
echo "$SHA  $Z" | sha256sum -c --quiet
rm -rf $D/wanxiang/dicts && unzip -q $Z -d $D/wanxiang
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
cargo run -q --release -p dict-import -- $D/wanxiang/dicts $VERSION $D/smart_pinyin/smart_pinyin.dict.yaml
cd $D/smart_pinyin && sha256sum smart_pinyin.dict.yaml
