// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
pub mod client;
pub mod codec;
pub mod proto;
pub mod server;
pub mod types;

pub use client::Client;
pub use proto::*;
pub use types::*;

/// Identifiers that keep this product apart from the official Weasel, so both can be
/// installed side by side.
pub const PIPE_BASE_NAME: &str = "WeaselRsNamedPipe";

pub fn user_name() -> String {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetUserNameW(buffer: *mut u16, size: *mut u32) -> i32;
    }
    let mut buf = [0u16; 257];
    let mut n = buf.len() as u32;
    if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut n) } == 0 || n == 0 {
        return String::new();
    }
    from_w(&buf[..n as usize - 1])
}

pub fn pipe_name() -> String {
    format!(r"\\.\pipe\{}\{}", user_name(), PIPE_BASE_NAME)
}

/// A copy of the programs in a folder of its own, for tests, uses this in the names of its pipe and its mutexes, so that every
/// folder has its own ones. FNV-1a of the path.
pub fn sandbox_id(root: &std::path::Path) -> u64 {
    let step = |h: u64, b: u8| (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    root.to_string_lossy().to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325, step)
}
