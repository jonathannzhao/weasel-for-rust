#!/bin/bash
# tests/parity/speed.sh [mine]: time per key of the official engine in Weasel 0.17.4 (librime 1.13.1), of the current official
# one (1.19.0) and of this one, one after the other, same machine, same dictionary, same calls.
#   bash tests/parity/speed.sh
# DLL=<file>: that one instead of a new build of this engine.
# DIST=1: as it will be installed, in a build folder of its own; CPU=x86-64-v3: for newer processors.
set -u
flags=(--release); profile=release
if [ "${DIST:-}" ]; then
  export CARGO_TARGET_DIR=$CARGO_TARGET_DIR/dist${CPU:-}
  flags=(--profile dist); profile=dist
  [ "${CPU:-}" ] && export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="$CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -Ctarget-cpu=$CPU"
fi
B=${CARGO_TARGET_DIR}/x86_64-pc-windows-msvc/$profile
cargo build "${flags[@]}" -q -p rime-capi -p oracle || exit 1
mkdir -p work/speed
# with a user's dictionary if there is one (testdata/user13 and testdata/user19 may be copies of your own folders), else with none
if [ ! -d work/speed/older ]; then
  from=testdata/user13; [ -d $from ] || from=testdata/user19
  cp -r $from work/speed/older
  sed -i '/sync_dir/d' work/speed/older/installation.yaml
fi
if [ ! -d work/speed/default ]; then
  mkdir work/speed/default; cp testdata/user19/*.yaml work/speed/default/; [ ! -d testdata/user19/luna_pinyin.userdb ] || cp -r testdata/user19/luna_pinyin.userdb work/speed/default/
  sed -i '/sync_dir/d' work/speed/default/installation.yaml
fi
[ -d work/speed/official ] || cp -r work/speed/default work/speed/official
bench() { echo "== $1"; wine $B/oracle.exe bench --dll "$2" --shared testdata/$3 --user work/speed/$4 --keys ${KEYS:-tests/keys/bench.tsv} --repeat $5 --log work/speed/log 2>&1 | grep -v "^\[rime-rs\]" | cut -f1-7; }
[ "${1:-}" = mine ] || bench "1.13.1, official" oracle/weasel-0.17.4/rime.dll shared13 older 3
[ "${1:-}" = mine ] || bench "1.19.0, official" oracle/librime-1.19.0-x64/dist/lib/rime.dll shared19 official 3
bench "this engine${DIST:+, as installed}${CPU:+, $CPU}" ${DLL:-$B/rime_rs.dll} shared19 default 60
