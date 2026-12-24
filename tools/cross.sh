# source tools/cross.sh: a shell on Linux that builds for Windows and runs the programs under Wine. From the project folder.
# Needed: rustup with the targets x86_64-pc-windows-msvc and i686-pc-windows-msvc, lld-link and llvm-readobj (LLVM), Wine, and
# the libraries of Visual C++ and of the Windows SDK, in MSVC_LIBS/x64 and MSVC_LIBS/x86 with all names in lower case
# (https://github.com/Jake-Shadle/xwin fetches them: `xwin splat`; put the folders crt/lib, sdk/lib/ucrt and sdk/lib/um together).
: "${MSVC_LIBS:?set MSVC_LIBS to the folder with x64 and x86}"
export CARGO_BUILD_TARGET=x86_64-pc-windows-msvc CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target} MODELS=${MODELS:-$PWD/models}
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=lld-link CARGO_TARGET_I686_PC_WINDOWS_MSVC_LINKER=lld-link
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=wine CARGO_TARGET_I686_PC_WINDOWS_MSVC_RUNNER=wine
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-Lnative=$MSVC_LIBS/x64 -Ctarget-feature=+crt-static -Clink-arg=/ignore:4099"
export CARGO_TARGET_I686_PC_WINDOWS_MSVC_RUSTFLAGS="-Lnative=$MSVC_LIBS/x86 -Ctarget-feature=+crt-static -Clink-arg=/ignore:4099"
export WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml,winedbg.exe,winemenubuilder.exe="
mkdir -p work
# Without a display the windows of the tests are made all the same, and nobody sees them. Wine looks at this when it starts.
if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && ! wine reg query 'HKCU\Software\Wine\Drivers' /v Graphics > /dev/null 2>&1; then
  wine reg add 'HKCU\Software\Wine\Drivers' /v Graphics /d null /f > /dev/null; wineserver -k; wineserver -w
fi
