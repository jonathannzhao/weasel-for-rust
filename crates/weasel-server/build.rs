// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
#[path = "../weasel-deployer/res/winres.rs"]
mod winres;
use std::path::Path;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../weasel-deployer/res/winres.rs");
    winres::embed(
        Path::new("res/weasel.ico"),
        Path::new("res/app.manifest"),
        &winres::Version {
            description: "Rust 小狼毫算法服务",
            internal_name: "WeaselRsServer",
            file_name: "WeaselRsServer.exe",
            version: env!("CARGO_PKG_VERSION"),
        },
    );
}
