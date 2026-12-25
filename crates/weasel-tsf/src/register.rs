// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Registration of the text service, for the setup program and for regsvr32.
//!
//! Everything here writes to HKEY_LOCAL_MACHINE and therefore needs an elevated process.
//! `register` and `unregister` do the whole job; the smaller functions exist so that a
//! setup program can list, run and undo the steps one by one.
use crate::ids::*;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// Which half of the registry a DLL belongs to: 32-bit programs look up classes elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bitness {
    Bits32,
    Bits64,
}
impl Bitness {
    fn view(self) -> REG_SAM_FLAGS {
        match self {
            Bitness::Bits32 => KEY_WOW64_32KEY,
            Bitness::Bits64 => KEY_WOW64_64KEY,
        }
    }
}

/// Same list as the original's `SupportCategories0`.
pub const CATEGORIES: [GUID; 16] = [
    GUID_TFCAT_CATEGORY_OF_TIP,
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    GUID_TFCAT_TIPCAP_COMLESS,
    GUID_TFCAT_TIPCAP_WOW16,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_PROP_AUDIODATA,
    GUID_TFCAT_PROP_INKDATA,
    // GUID_TFCAT_PROPSTYLE_CUSTOM, absent from the windows crate; value read from Uuid.Lib
    GUID::from_u128(0x24AF3031_852D_40A2_BC09_8992898CE722),
    GUID_TFCAT_PROPSTYLE_STATIC,
    // GUID_TFCAT_PROPSTYLE_STATICCOMPACT, likewise
    GUID::from_u128(0x85F9794B_4D19_40D8_8864_4E747371A66D),
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_DISPLAYATTRIBUTEPROPERTY,
];

/// Registers the text service. `langs` are the languages switched on for users; profiles for
/// the other languages of `LANGUAGES` are registered but left off, as the original does.
///
/// Call it once per DLL: the 64-bit and the 32-bit one each get their own class entry (told
/// apart by the file itself), profiles and categories are shared. On failure everything is
/// taken back, including what an earlier call registered.
pub fn register(langs: &[u16], dll: &Path, icon: &Path) -> Result<()> {
    let _com = Com::enter();
    let done = register_class(dll)
        .and_then(|_| register_profiles(langs, icon))
        .and_then(|_| register_categories());
    if done.is_err() {
        let _ = unregister();
    }
    done
}

/// Removes profiles, categories and the class entries of both DLLs. Missing entries are not
/// an error; every step is tried and the first real failure is reported.
pub fn unregister() -> Result<()> {
    let _com = Com::enter();
    let steps = [unregister_profiles(), unregister_categories(), unregister_class()];
    steps.into_iter().collect()
}

/// Writes `HKLM\SOFTWARE\Classes\CLSID\{class}` in the registry view matching the DLL.
pub fn register_class(dll: &Path) -> Result<()> {
    let view = bitness_of(dll)?.view();
    write_class(HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes\", view, dll)
}

pub fn unregister_class() -> Result<()> {
    let class = format!(r"SOFTWARE\Classes\CLSID\{}", braced(&CLSID_TEXT_SERVICE));
    // the original meant to delete this one too but misspelt "Microsoft"
    let tip = format!(r"SOFTWARE\Microsoft\CTF\TIP\{}", braced(&CLSID_TEXT_SERVICE));
    let mut done = Ok(());
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        for path in [&class, &tip] {
            done = done.and(delete_tree(HKEY_LOCAL_MACHINE, path, view));
        }
    }
    done
}

/// One profile per language of `LANGUAGES`; only those in `langs` are enabled by default.
pub fn register_profiles(langs: &[u16], icon: &Path) -> Result<()> {
    if let Some(unknown) = langs.iter().find(|l| !LANGUAGES.contains(l)) {
        return Err(Error::new(E_INVALIDARG, format!("no profile for language {unknown:04x}")));
    }
    let _com = Com::enter();
    let description: Vec<u16> = DESCRIPTION.encode_utf16().collect();
    let icon: Vec<u16> = wide(icon);
    unsafe {
        let profiles = profile_manager()?;
        for lang in LANGUAGES {
            profiles.RegisterProfile(
                &CLSID_TEXT_SERVICE,
                lang,
                &GUID_PROFILE,
                &description,
                &icon[..icon.len() - 1],
                0,
                HKL::default(),
                0,
                langs.contains(&lang),
                0,
            )?;
        }
    }
    Ok(())
}

pub fn unregister_profiles() -> Result<()> {
    let _com = Com::enter();
    unsafe {
        let profiles = profile_manager()?;
        for lang in LANGUAGES {
            // fails for a language that was never registered, which is what we want anyway
            let _ = profiles.UnregisterProfile(&CLSID_TEXT_SERVICE, lang, &GUID_PROFILE, 0);
        }
    }
    Ok(())
}

pub fn register_categories() -> Result<()> {
    let _com = Com::enter();
    unsafe {
        let manager = category_manager()?;
        for category in &CATEGORIES {
            manager.RegisterCategory(&CLSID_TEXT_SERVICE, category, &CLSID_TEXT_SERVICE)?;
        }
    }
    Ok(())
}

pub fn unregister_categories() -> Result<()> {
    let _com = Com::enter();
    unsafe {
        let manager = category_manager()?;
        for category in &CATEGORIES {
            let _ = manager.UnregisterCategory(&CLSID_TEXT_SERVICE, category, &CLSID_TEXT_SERVICE);
        }
    }
    Ok(())
}

/// Returns true if our text service profile is registered and enabled for `lang` in TSF.
/// Works on Windows 7, 10, and 11 regardless of whether the Win8+ `User Profile` registry list exists.
pub fn is_profile_enabled(lang: u16) -> bool {
    let _com = Com::enter();
    unsafe {
        let Ok(profiles) = profile_manager() else { return false };
        let Ok(enumerator) = profiles.EnumProfiles(lang) else { return false };
        let mut batch = [TF_INPUTPROCESSORPROFILE::default(); 8];
        loop {
            let mut fetched = 0;
            let hr = enumerator.Next(&mut batch, &mut fetched);
            for p in &batch[..fetched as usize] {
                if p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR
                    && p.clsid == CLSID_TEXT_SERVICE
                    && p.guidProfile == GUID_PROFILE
                    && (p.dwFlags & TF_IPP_FLAG_ENABLED) != 0
                {
                    return true;
                }
            }
            if hr.is_err() || (fetched as usize) < batch.len() {
                return false;
            }
        }
    }
}

/// Switches the profiles of `langs` on or off for the current user and for new users.
/// Port of the setup program's `enable_profile`; switching off removes the profile.
pub fn enable_profiles(langs: &[u16], enable: bool) -> Result<()> {
    let _com = Com::enter();
    unsafe {
        let profiles: ITfInputProcessorProfiles =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        for &lang in langs {
            if enable {
                profiles.EnableLanguageProfile(&CLSID_TEXT_SERVICE, lang, &GUID_PROFILE, true)?;
                profiles.EnableLanguageProfileByDefault(&CLSID_TEXT_SERVICE, lang, &GUID_PROFILE, true)?;
            } else {
                profiles.RemoveLanguageProfile(&CLSID_TEXT_SERVICE, lang, &GUID_PROFILE)?;
            }
        }
    }
    Ok(())
}

/// Reads the machine type from the DLL's header.
pub fn bitness_of(dll: &Path) -> Result<Bitness> {
    let read = || -> std::io::Result<Option<u16>> {
        let mut file = std::fs::File::open(dll)?;
        let mut word = [0u8; 4];
        file.seek(SeekFrom::Start(0x3c))?;
        file.read_exact(&mut word)?;
        file.seek(SeekFrom::Start(u32::from_le_bytes(word) as u64))?;
        let mut header = [0u8; 6];
        file.read_exact(&mut header)?;
        Ok(header.starts_with(b"PE\0\0").then_some(u16::from_le_bytes([header[4], header[5]])))
    };
    match read() {
        Ok(Some(0x014c)) => Ok(Bitness::Bits32),
        // an ARM64X DLL serves 64-bit programs of either kind
        Ok(Some(0x8664 | 0xaa64)) => Ok(Bitness::Bits64),
        Ok(_) => Err(ERROR_BAD_EXE_FORMAT.into()),
        Err(e) => Err(e.into()),
    }
}

/// `root` and `prefix` are parameters so that a test can write into a private hive.
#[doc(hidden)]
pub fn write_class(root: HKEY, prefix: &str, view: REG_SAM_FLAGS, dll: &Path) -> Result<()> {
    let path = format!(r"{prefix}CLSID\{}", braced(&CLSID_TEXT_SERVICE));
    Key::create(root, &path, view)?.set("", &wide(DESCRIPTION.as_ref()))?;
    let server = Key::create(root, &format!(r"{path}\InprocServer32"), view)?;
    server.set("", &wide(dll))?;
    server.set("ThreadingModel", &wide("Apartment".as_ref()))
}

fn delete_tree(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Result<()> {
    let Some((parent, leaf)) = path.rsplit_once('\\') else { return Err(E_INVALIDARG.into()) };
    // Opening the parent selects the view: RegDeleteTree itself has no such parameter.
    let mut key = HKEY::default();
    let access = KEY_READ | KEY_WRITE | view;
    match unsafe { RegOpenKeyExW(root, &HSTRING::from(parent), None, access, &mut key) } {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(()),
        e => return e.ok(),
    }
    let key = Key(key);
    match unsafe { RegDeleteTreeW(key.0, &HSTRING::from(leaf)) } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        e => e.ok(),
    }
}

/// UTF-16 with a terminating zero.
fn wide(s: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_os_str().encode_wide().chain([0]).collect()
}

struct Key(HKEY);
impl Key {
    fn create(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Result<Key> {
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                root,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE | view,
                None,
                &mut key,
                None,
            )
            .ok()?;
        }
        Ok(Key(key))
    }
    /// `value` includes its terminating zero; an empty name is the key's default value.
    fn set(&self, name: &str, value: &[u16]) -> Result<()> {
        let bytes: Vec<u8> = value.iter().flat_map(|c| c.to_le_bytes()).collect();
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)).ok() }
    }
}
impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

unsafe fn profile_manager() -> Result<ITfInputProcessorProfileMgr> {
    unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_ALL) }
}
unsafe fn category_manager() -> Result<ITfCategoryMgr> {
    unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER) }
}

/// Makes COM available on this thread, whatever the caller did before.
struct Com(bool);
impl Com {
    fn enter() -> Com {
        // RPC_E_CHANGED_MODE means the thread already uses COM in the other mode: fine too
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
