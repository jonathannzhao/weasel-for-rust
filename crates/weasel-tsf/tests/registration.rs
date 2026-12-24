// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Checks what registration writes without registering anything: the class entry goes into a
//! private hive file that only this process can see.
use std::path::{Path, PathBuf};
use weasel_tsf::ids::*;
use weasel_tsf::register::*;
use windows::Win32::System::Registry::*;
use windows::core::*;

fn read(hive: HKEY, path: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(
            hive,
            &HSTRING::from(path),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..size as usize / 2 - 1]))
}

#[test]
#[ignore = "needs private registry hives, see on_windows.cmd"]
fn class_entry_in_a_private_hive() {
    let dir = match std::env::var_os("WEASEL_RS_ROOT") {
        Some(root) => PathBuf::from(root).join("target").join("weasel-tsf").join("tmp"),
        None => PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
    };
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("class-{}.hiv", std::process::id()));
    let mut hive = HKEY::default();
    unsafe {
        RegLoadAppKeyW(&HSTRING::from(file.as_path()), &mut hive, KEY_ALL_ACCESS.0, 0, None).ok().unwrap();
        let dll = Path::new(r"C:\Program Files\WeaselRS\小狼毫.dll");
        write_class(hive, "", REG_SAM_FLAGS(0), dll).unwrap();
        let class = r"CLSID\{6B1E0C52-3F0D-4C7E-9B0B-5A1F6D0E7A31}";
        let server = format!(r"{class}\InprocServer32");
        assert_eq!(read(hive, class, "").as_deref(), Some("Rust 小狼毫"));
        assert_eq!(read(hive, &server, "").as_deref(), Some(r"C:\Program Files\WeaselRS\小狼毫.dll"));
        assert_eq!(read(hive, &server, "ThreadingModel").as_deref(), Some("Apartment"));
        let _ = RegCloseKey(hive);
    }
}

#[test]
fn the_dll_tells_which_view_it_belongs_to() {
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    assert_eq!(bitness_of(&system.join(r"SysWOW64\kernel32.dll")).unwrap(), Bitness::Bits32);
    let native = if cfg!(target_pointer_width = "64") { "System32" } else { "Sysnative" };
    assert_eq!(bitness_of(&system.join(native).join("kernel32.dll")).unwrap(), Bitness::Bits64);
    assert!(bitness_of(&system.join("win.ini")).is_err());
    assert!(bitness_of(&system.join("no such file")).is_err());
}

#[test]
fn identity_is_not_the_official_one() {
    assert_eq!(tip_string(LANG_HANS), "0804:{6B1E0C52-3F0D-4C7E-9B0B-5A1F6D0E7A31}{0B7D2A64-8E35-4F1B-A8C9-2D4E9F3B6C15}");
    let official = [
        GUID::from_u128(0xA3F4CDED_B1E9_41EE_9CA6_7B4D0DE6CB0A),
        GUID::from_u128(0x3D02CAB6_2B8E_4781_BA20_1C9267529467),
        GUID::from_u128(0x341F9E3A_B8AD_499D_936C_48701E329FB2),
        GUID::from_u128(0x2AC87E79_3260_4B32_9DEA_F8390976C20B),
    ];
    for ours in [CLSID_TEXT_SERVICE, GUID_PROFILE, GUID_LANG_BAR_ITEM, GUID_DISPLAY_ATTRIBUTE] {
        assert!(!official.contains(&ours));
    }
    // sixteen different categories, as in the original
    for (i, a) in CATEGORIES.iter().enumerate() {
        assert!(!CATEGORIES[..i].contains(a), "{a:?} is listed twice");
    }
}

#[test]
fn unknown_languages_are_refused_before_anything_is_written() {
    assert!(register_profiles(&[0x0409], Path::new("x.ico")).is_err());
}
