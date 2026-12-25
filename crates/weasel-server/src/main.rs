// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
#![windows_subsystem = "windows"]

/// A key press consists of many small allocations; the heap of Windows is slow at that.
#[global_allocator]
static ALLOCATOR: fast_alloc::FastAlloc = fast_alloc::FastAlloc;
win7_compat::install!();

fn main() -> std::process::ExitCode {
    weasel_server::main()
}
