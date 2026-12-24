// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Identity of this product. Every GUID is new, so that it can be installed next to the
//! official Weasel without either of them noticing the other.
use windows::core::GUID;

pub const CLSID_TEXT_SERVICE: GUID = GUID::from_u128(0x6B1E0C52_3F0D_4C7E_9B0B_5A1F6D0E7A31);
pub const GUID_PROFILE: GUID = GUID::from_u128(0x0B7D2A64_8E35_4F1B_A8C9_2D4E9F3B6C15);
/// Reserved for a second language bar button. Like the original, the mode button itself is
/// published under the system-defined `GUID_LBI_INPUTMODE`: since Windows 8 the taskbar shows
/// only the item with that id.
pub const GUID_LANG_BAR_ITEM: GUID = GUID::from_u128(0xC3F95D18_7A42_49D6_B1E7_08A6C4D2F593);
pub const GUID_DISPLAY_ATTRIBUTE: GUID = GUID::from_u128(0xE84A1B07_52C6_4D39_8F7A_91B3D5E0C264);

/// Shown in the keyboard list, the same for simplified and traditional profiles.
pub const DESCRIPTION: &str = "Rust 小狼毫";

pub const LANG_HANS: u16 = 0x0804;
pub const LANG_HANT: u16 = 0x0404;
pub const LANG_HONGKONG: u16 = 0x0c04;
pub const LANG_MACAU: u16 = 0x1404;
pub const LANG_SINGAPORE: u16 = 0x1004;
/// Every language a profile is registered for, in the order of the original.
pub const LANGUAGES: [u16; 5] = [LANG_HANS, LANG_HANT, LANG_HONGKONG, LANG_MACAU, LANG_SINGAPORE];

/// Below HKEY_LOCAL_MACHINE for the installation, below HKEY_CURRENT_USER for settings.
pub const REG_KEY: &str = r"SOFTWARE\WeaselRS";
pub const REG_ROOT: &str = "WeaselRoot";
pub const REG_SERVER: &str = "ServerExecutable";
pub const SERVER_EXE: &str = "WeaselRsServer.exe";

/// Menu commands, numbered as in the original's `resource.h`. The ones the text service does
/// not handle itself travel to the server as `Request::TrayCommand`.
pub mod menu {
    pub const QUIT: u32 = 40001;
    pub const DEPLOY: u32 = 40002;
    pub const CHECK_UPDATE: u32 = 40003;
    pub const FORUM: u32 = 40004;
    pub const HOMEPAGE: u32 = 40005;
    pub const INSTALL_DIR: u32 = 40006;
    pub const USER_CONFIG: u32 = 40007;
    pub const SETTINGS: u32 = 40008;
    pub const WIKI: u32 = 40009;
    pub const DICT_MANAGEMENT: u32 = 40010;
    pub const SYNC: u32 = 40012;
    pub const ENABLE_ASCII: u32 = 40013;
    pub const DISABLE_ASCII: u32 = 40014;
    pub const RERUN_SERVICE: u32 = 40015;
    pub const LOG_DIR: u32 = 40016;
    /// Not in the original: what the user has typed wrong.
    pub const TYPING_ERRORS: u32 = 40101;
    /// Nor is this: texts of the user to learn from.
    pub const LEARN_TEXTS: u32 = 40102;
}

/// "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}", the form the registry uses.
pub fn braced(guid: &GUID) -> String {
    format!("{{{guid:?}}}")
}

/// "0804:{class}{profile}", the form `InstallLayoutOrTip` and the language list use.
pub fn tip_string(lang: u16) -> String {
    format!("{lang:04X}:{}{}", braced(&CLSID_TEXT_SERVICE), braced(&GUID_PROFILE))
}

/// Where this product writes its logs; expanded with `ExpandEnvironmentStrings`.
pub const LOG_DIR: &str = r"%TEMP%\rime.weasel-rs";
/// Used when the user has not chosen a folder of his own (`RimeUserDir`).
pub const DEFAULT_USER_DIR: &str = r"%APPDATA%\RimeRS";
/// Held by the deployer while it works; the server must not be started meanwhile.
pub const DEPLOYER_MUTEX: &str = "WeaselRsDeployerExclusiveMutex";
