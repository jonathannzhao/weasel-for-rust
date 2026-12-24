#!/bin/bash
# On Linux, in the project folder: builds everything `on_windows.cmd` needs and puts it into work/tsf-windows.
#
#   bash crates/weasel-tsf/tests/collect.sh
set -eu
to=$PWD/work/tsf-windows
rm -rf "$to" "$to.tar"
for pair in x64:x86_64-pc-windows-msvc x86:i686-pc-windows-msvc; do
  short=${pair%%:*} target=${pair#*:}
  mkdir -p "$to/$short"
  # the DLL as it would be installed
  (cd crates/weasel-tsf && cargo build --profile tsf --target "$target" 2>&1 | grep "^error\|Finished" || true)
  cp "$CARGO_TARGET_DIR/$target/tsf/weasel_tsf.dll" "$to/$short/"
  cargo test -p weasel-tsf -p weasel-ipc --target "$target" --no-run --message-format=json 2>/dev/null |
    sed -n 's/.*"kind":\["test"\].*"name":"\([a-z_]*\)".*"executable":"\([^"]*\)".*/\1 \2/p' |
    while read -r name file; do cp "$file" "$to/$short/$name.exe"; done
done
cp crates/weasel-tsf/tests/on_windows.cmd "$to/"
tar -C "$to/.." -cf "$to.tar" tsf-windows
ls -la "$to"/x64 "$to"/x86
