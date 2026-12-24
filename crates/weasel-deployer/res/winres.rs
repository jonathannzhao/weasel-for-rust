// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
// Shared by build scripts: turns an icon and a version into a .res file for the linker, so
// that no resource compiler is needed. Format: a 32-byte empty entry, then one header plus
// data per resource, everything aligned to four bytes.

pub struct Version<'a> {
    pub description: &'a str,
    pub internal_name: &'a str,
    pub file_name: &'a str,
    /// "major.minor.patch"
    pub version: &'a str,
}

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_NEUTRAL: u16 = 0;
const LANG_CHINESE_SIMPLIFIED: u16 = 0x0804;

fn align(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
fn add(out: &mut Vec<u8>, ty: u16, id: u16, lang: u16, data: &[u8]) {
    const HEADER_SIZE: u32 = 32;
    const MOVEABLE_PURE: u16 = 0x30;
    for v in [data.len() as u32, HEADER_SIZE, 0xffff | (ty as u32) << 16, 0xffff | (id as u32) << 16, 0] {
        out.extend(v.to_le_bytes());
    }
    for v in [MOVEABLE_PURE, lang, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    out.extend(data);
    align(out);
}

/// Splits an .ico file into its images and the directory that refers to them.
fn add_icon(out: &mut Vec<u8>, ico: &[u8]) {
    let word = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]);
    let dword = |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    let count = word(4);
    let mut directory = ico[..6].to_vec();
    for i in 0..count {
        let entry = 6 + 16 * i as usize;
        directory.extend(&ico[entry..entry + 12]);
        directory.extend((i + 1).to_le_bytes());
        let (size, offset) = (dword(entry + 8), dword(entry + 12));
        add(out, RT_ICON, i + 1, LANG_NEUTRAL, &ico[offset..offset + size]);
    }
    add(out, RT_GROUP_ICON, 1, LANG_NEUTRAL, &directory);
}

/// One node of the version tree: length, value length, type, key, value, children.
fn block(key: &str, text: bool, value: &[u8], value_len: usize, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend((value_len as u16).to_le_bytes());
    out.extend((text as u16).to_le_bytes());
    out.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    align(&mut out);
    out.extend(value);
    for child in children {
        align(&mut out);
        out.extend(child);
    }
    let len = (out.len() as u16).to_le_bytes();
    out[..2].copy_from_slice(&len);
    out
}

fn add_version(out: &mut Vec<u8>, v: &Version) {
    let mut parts = v.version.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let mut part = || parts.next().unwrap_or(0) as u32;
    let (major, minor, patch) = (part(), part(), part());
    let (high, low) = (major << 16 | minor, patch << 16);
    const VOS_NT_WINDOWS32: u32 = 0x40004;
    const VFT_APP: u32 = 1;
    let fixed: Vec<u8> = [0xfeef04bd, 0x10000, high, low, high, low, 0x3f, 0, VOS_NT_WINDOWS32, VFT_APP, 0, 0, 0]
        .iter()
        .flat_map(|d: &u32| d.to_le_bytes())
        .collect();
    let string = |key: &str, value: &str| {
        let text: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let bytes: Vec<u8> = text.iter().flat_map(|c| c.to_le_bytes()).collect();
        block(key, true, &bytes, text.len(), &[])
    };
    let strings = [
        string("Comments", "Powered by RIME"),
        string("CompanyName", "WeaselRS"),
        string("FileDescription", v.description),
        string("FileVersion", v.version),
        string("InternalName", v.internal_name),
        string("LegalCopyright", "GPL-3.0-only"),
        string("OriginalFilename", v.file_name),
        string("ProductName", "Rust 小狼毫"),
        string("ProductVersion", v.version),
    ];
    let table = block("080404B0", true, &[], 0, &strings);
    let info = block("StringFileInfo", true, &[], 0, &[table]);
    let translation = block("Translation", false, &[0x04, 0x08, 0xb0, 0x04], 4, &[]);
    let var = block("VarFileInfo", true, &[], 0, &[translation]);
    let root = block("VS_VERSION_INFO", false, &fixed, fixed.len(), &[info, var]);
    add(out, RT_VERSION, 1, LANG_CHINESE_SIMPLIFIED, &root);
}

/// Links icon, version and application manifest into the programs of the calling package.
/// Integration tests get the manifest, too: without it their controls look like 1995.
///
/// The manifest travels as a resource like the others. Letting the linker embed it would need
/// `mt.exe`, which a build on another system does not have.
pub fn embed(ico: &std::path::Path, manifest: &std::path::Path, version: &Version) {
    println!("cargo::rerun-if-changed={}", ico.display());
    println!("cargo::rerun-if-changed={}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let ico = std::fs::read(ico).expect("icon file");
    let manifest = std::fs::read(manifest).expect("manifest file");
    let with_manifest = || {
        let mut res = Vec::new();
        res.extend([0u8, 0, 0, 0, 32, 0, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0]);
        res.extend([0u8; 16]);
        add(&mut res, RT_MANIFEST, 1, LANG_NEUTRAL, &manifest);
        res
    };
    let mut program = with_manifest();
    add_icon(&mut program, &ico);
    add_version(&mut program, version);
    link("bins", &program);
    link("tests", &with_manifest());
}

/// Hands a resource file to the linker for one kind of target.
fn link(kind: &str, res: &[u8]) {
    let folder = std::env::var("OUT_DIR").expect("OUT_DIR");
    let file = std::path::Path::new(&folder).join(format!("{kind}.res"));
    std::fs::write(&file, res).expect("writing the resource file");
    println!("cargo::rustc-link-arg-{kind}={}", file.display());
    // the linker would add a second one of its own
    println!("cargo::rustc-link-arg-{kind}=/MANIFEST:NO");
}
