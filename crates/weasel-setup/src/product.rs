// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Every name this product uses. None of them occurs in the official Weasel, which may be
//! installed on the same machine and must not notice us.
use weasel_style::Label;

pub const PRODUCT: &str = "WeaselRS";
/// Below HKEY_LOCAL_MACHINE for the installation, below HKEY_CURRENT_USER for settings.
pub const REG_KEY: &str = r"SOFTWARE\WeaselRS";
/// Below HKEY_CURRENT_USER.
pub const UPDATES_KEY: &str = r"SOFTWARE\WeaselRS\Updates";
pub const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "WeaselRsServer";
pub const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\WeaselRS";
/// Crash dumps of the server.
pub const DUMPS_KEY: &str = r"SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\WeaselRsServer.exe";
/// Its mere existence makes Windows keep crash dumps of every program, so it has to go again
/// when we were the ones who created it.
pub const DUMPS_PARENT: &str = r"SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps";
pub const CREATED_DUMPS_PARENT: &str = "CreatedLocalDumps";
/// Logs and dumps, below the user's temporary folder.
pub const LOG_FOLDER: &str = "rime.weasel-rs";
pub const USER_FOLDER: &str = "RimeRS";

/// The official Weasel, which we only read. Its installer is a 32-bit program.
pub const OFFICIAL_MACHINE_KEY: &str = r"SOFTWARE\WOW6432Node\Rime\Weasel";
pub const OFFICIAL_USER_KEY: &str = r"SOFTWARE\Rime\Weasel";
pub const OFFICIAL_SERVER_EXE: &str = "WeaselServer.exe";
/// While somebody holds this mutex, the official text service does not start its server.
pub const OFFICIAL_EXCLUSIVE_MUTEX: &str = "WeaselDeployerExclusiveMutex";
pub const OFFICIAL_USER_FOLDER: &str = "Rime";

pub const SERVER_EXE: &str = "WeaselRsServer.exe";
pub const DEPLOYER_EXE: &str = "WeaselRsDeployer.exe";
pub const SETUP_EXE: &str = "WeaselRsSetup.exe";
/// The text service, for 64-bit and for 32-bit programs.
pub const DLL_64: &str = "WeaselRs.dll";
pub const DLL_32: &str = "WeaselRs32.dll";
/// List of installed files, written by setup: what it names is what uninstalling removes.
pub const MANIFEST: &str = "installed-files.txt";
/// Tells the Rime package installer which folder is ours.
pub const PACKAGE_CONFIG: &str = "rime-install-config.bat";

/// The schema that the official Weasel does not have. It is the one to begin with.
pub const OWN_SCHEMA: &str = "smart_pinyin";

/// Files that must be next to the setup program.
pub const REQUIRED: &[&str] =
    &[SERVER_EXE, DEPLOYER_EXE, SETUP_EXE, DLL_64, DLL_32, r"data\default.yaml", r"data\weasel.yaml"];
/// Files taken along when present: papers and what the Rime package installer needs.
pub const OPTIONAL: &[&str] = &[
    "LICENSE.txt",
    "README.txt",
    "rime-install.bat",
    "7-zip-license.txt",
    "7z.dll",
    "7z.exe",
    "COPYING-curl.txt",
    "curl.exe",
    "curl-ca-bundle.crt",
];
/// Folders below the setup program and the file types copied from them.
pub const DATA_FOLDERS: &[(&str, &[&str])] =
    &[("data", &[".yaml", ".txt", ".gram", ".model"]), (r"data\opencc", &[".json", ".ocd", ".ocd2", ".txt"]), ("licenses", &[".txt"])];

/// Where new versions are. Nobody looks there but the user, with "check for updates" in the menu.
pub const RELEASES: &str = "https://github.com/jonathannzhao/weasel-for-rust/releases";

pub const DISPLAY_NAME: Label = Label::new("Rust 小狼毫输入法", "Rust 小狼毫輸入法", "Weasel for Rust");
/// The folders in the start menu that may be ours: the present name in each language, and the two that came before it.
pub const MENU_FOLDERS: [&str; 9] = [
    DISPLAY_NAME.hans,
    DISPLAY_NAME.hant,
    DISPLAY_NAME.en,
    "智能小狼毫输入法",
    "智能小狼毫輸入法",
    "Smart Weasel",
    "小狼毫 RS 输入法",
    "小狼毫 RS 輸入法",
    "Weasel RS",
];

/// One entry of the language list in the options dialog. Its value is stored under "Profile".
pub struct Profile {
    pub value: &'static str,
    pub lang: u16,
    pub label: Label,
}
const fn profile(value: &'static str, lang: u16, hans: &'static str, hant: &'static str, en: &'static str) -> Profile {
    Profile { value, lang, label: Label::new(hans, hant, en) }
}
pub const PROFILES: &[Profile] = &[
    profile("hans", 0x0804, "中文（简体，中国大陆）", "中文（簡體，中國大陸）", "Chinese (Simplified, China)"),
    profile("hant", 0x0404, "中文（繁体，中国台湾）", "中文（繁體，中國臺灣）", "Chinese (Traditional, Taiwan)"),
    profile("hongkong", 0x0c04, "中文（繁体，中国香港）", "中文（繁體，中國香港）", "Chinese (Traditional, Hong Kong)"),
    profile("macau", 0x1404, "中文（繁体，中国澳门）", "中文（繁體，中國澳門）", "Chinese (Traditional, Macao)"),
    profile("singapore", 0x1004, "中文（简体，新加坡）", "中文（簡體，新加坡）", "Chinese (Simplified, Singapore)"),
];
/// An unknown name means simplified Chinese, as in the original.
pub fn find_profile(value: &str) -> &'static Profile {
    PROFILES.iter().find(|p| p.value == value).unwrap_or(&PROFILES[0])
}
