// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Warns about the one build setting that must not be wrong.
fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_PANIC");
    if std::env::var("CARGO_CFG_PANIC").as_deref() == Ok("abort") {
        println!(
            "cargo:warning=weasel-tsf is being built with panic=abort. That is fine for a program that only uses \
             `register`, but a DLL built like this must not be installed: a panic would end the user's program. \
             See crates/weasel-tsf/.cargo/config.toml."
        );
    }
}
