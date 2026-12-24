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
        Path::new("res/setup.ico"),
        Path::new("../weasel-deployer/res/app.manifest"),
        &winres::Version {
            description: "Rust 小狼毫安装程序",
            internal_name: "WeaselRsSetup",
            file_name: "WeaselRsSetup.exe",
            version: env!("CARGO_PKG_VERSION"),
        },
    );
}
