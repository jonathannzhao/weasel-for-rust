// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Editing the user's customizations (lever/custom_settings, lever/customizer, signature).

use std::path::{Path, PathBuf};

use crate::compile::is_same_file;
use crate::{CONFIG, Config, DataDirs, Item, Map, RIME_VERSION};

/// Who is signing: what the frontend passes to librime in `RimeTraits`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DistributionInfo {
    pub name: String,
    pub code_name: String,
    pub version: String,
}

/// Local time as `ctime` prints it, without the newline: "Thu Jan  1 12:00:00 2026".
fn local_time_string() -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t = local_time();
    let day = DAYS.get(usize::from(t.day_of_week)).copied().unwrap_or("Sun");
    let month = MONTHS.get(usize::from(t.month).wrapping_sub(1)).copied().unwrap_or("Jan");
    format!("{day} {month} {:2} {:02}:{:02}:{:02} {}", t.day, t.hour, t.minute, t.second, t.year)
}

/// Local time as "2026-12-24 01:02:03".
pub fn time_stamp() -> String {
    let t = local_time();
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// SYSTEMTIME
#[repr(C)]
#[derive(Default)]
struct LocalTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[cfg(windows)]
fn local_time() -> LocalTime {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut LocalTime);
    }
    let mut t = LocalTime::default();
    // SAFETY: LocalTime has the layout of SYSTEMTIME, which is all that GetLocalTime writes.
    unsafe { GetLocalTime(&mut t) };
    t
}

#[cfg(not(windows))]
fn local_time() -> LocalTime {
    LocalTime::default()
}

/// `Signature::Sign` with the section name librime's `config_update_signature` uses.
pub fn update_signature(config: &mut Config, generator: &str, info: &DistributionInfo) {
    sign(config, "signature", generator, info);
}

/// `Signature::Sign` under any section; `*.custom.yaml` files use "customization".
pub fn sign(config: &mut Config, key: &str, generator: &str, info: &DistributionInfo) {
    config.set_string(&format!("{key}/generator"), generator);
    config.set_string(&format!("{key}/modified_time"), &local_time_string());
    config.set_string(&format!("{key}/distribution_code_name"), &info.code_name);
    config.set_string(&format!("{key}/distribution_version"), &info.version);
    config.set_string(&format!("{key}/rime_version"), RIME_VERSION);
}

fn custom_config_file(config_id: &str) -> String {
    format!("{}.custom.yaml", config_id.strip_suffix(".schema").unwrap_or(config_id))
}

/// Reads a compiled config and edits the `patch` section of the matching `*.custom.yaml`.
#[derive(Clone, Debug)]
pub struct CustomSettings {
    dirs: DataDirs,
    info: DistributionInfo,
    config_id: String,
    generator_id: String,
    modified: bool,
    config: Config,
    custom_config: Config,
}

impl CustomSettings {
    pub fn new(dirs: &DataDirs, info: &DistributionInfo, config_id: &str, generator_id: &str) -> CustomSettings {
        CustomSettings {
            dirs: dirs.clone(),
            info: info.clone(),
            config_id: config_id.to_string(),
            generator_id: generator_id.to_string(),
            modified: false,
            config: Config::new(),
            custom_config: Config::new(),
        }
    }

    fn custom_config_path(&self) -> PathBuf {
        self.dirs.user.join(custom_config_file(&self.config_id))
    }

    /// False when there is no usable `*.custom.yaml` yet; the settings can be edited and saved all the same.
    pub fn load(&mut self) -> bool {
        let file = format!("{}{}", self.config_id, CONFIG.suffix);
        self.config = Config::load(&self.dirs.staging.join(&file))
            .or_else(|_| Config::load(&self.dirs.prebuilt.join(&file)))
            .unwrap_or_default();
        self.modified = false;
        match Config::load(&self.custom_config_path()) {
            Ok(custom) => {
                self.custom_config = custom;
                true
            }
            Err(_) => {
                self.custom_config = Config::new();
                false
            }
        }
    }

    /// Signs and writes the `*.custom.yaml`; false when nothing was customized since `load`. As in librime a
    /// failure to write is not reported here.
    pub fn save(&mut self) -> bool {
        if !self.modified {
            return false;
        }
        sign(&mut self.custom_config, "customization", &self.generator_id, &self.info);
        self.custom_config.save_to(&self.custom_config_path());
        self.modified = false;
        true
    }

    /// Sets `patch/<key>`; `key` may contain slashes. The value read by `get_*` changes after the next deployment.
    pub fn customize(&mut self, key: &str, item: Item) -> bool {
        let mut patch = self.custom_config.get_map("patch").unwrap_or_default();
        patch.set(key, item);
        self.custom_config.set_item("patch", patch.into());
        self.modified = true;
        true
    }

    /// True until the `*.custom.yaml` was once written by a settings tool.
    pub fn is_first_run(&self) -> bool {
        Config::load(&self.custom_config_path()).map_or(true, |c| c.get_map("customization").is_none())
    }

    pub fn modified(&self) -> bool {
        self.modified
    }

    pub fn get_value(&self, key: &str) -> Option<String> {
        self.config.get_string(key)
    }

    pub fn get_item(&self, key: &str) -> Item {
        self.config.get_item(key)
    }

    pub fn get_list(&self, key: &str) -> Option<Vec<Item>> {
        self.config.get_list(key)
    }

    pub fn get_map(&self, key: &str) -> Option<Map> {
        self.config.get_map(key)
    }

    /// The compiled config the settings are based on.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The `*.custom.yaml` including edits that are not saved yet.
    pub fn custom_config(&self) -> &Config {
        &self.custom_config
    }
}

/// `CompareVersionString`: 1, 0 or -1. Digits are not checked, so "1.0.minimal" is just a large third part.
pub fn compare_version_string(x: &str, y: &str) -> i32 {
    let (x, y) = (x.as_bytes(), y.as_bytes());
    let (mut i, mut j) = (0, 0);
    let part = |s: &[u8], i: &mut usize| {
        let mut v = 0i32;
        while let Some(&c) = s.get(*i).filter(|&&c| c != b'.') {
            // `char` is signed in the reference build, and so is the overflow it relies on.
            v = v.wrapping_mul(10).wrapping_add(i32::from(c as i8) - i32::from(b'0'));
            *i += 1;
        }
        *i += 1;
        v
    };
    while i < x.len() || j < y.len() {
        let (a, b) = (part(x, &mut i), part(y, &mut j));
        if a != b {
            return if a > b { 1 } else { -1 };
        }
    }
    0
}

/// `Checksum`: CRC-32 of a file, 0 when it cannot be read.
pub fn file_checksum(path: &Path) -> u32 {
    let Ok(bytes) = std::fs::read(path) else { return 0 };
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = crc >> 1 ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// `Customizer::UpdateConfigFile`, how configs were customized before the compiler existed: copies `source` over
/// `dest` if it has a newer version, and applies the patch of `<dest>.custom.yaml` if that is new. The version in
/// `dest` then reads "<version>.custom.<checksum>". True if `dest` was updated.
pub fn update_config_file(source: &Path, dest: &Path, version_key: &str) -> bool {
    let dest_config = Config::load(dest).unwrap_or_default();
    let mut dest_version = dest_config.get_string(version_key).unwrap_or_default();
    let applied_customization = dest_config.get_string("customization").unwrap_or_default();
    // Without a shared original there is nothing to copy from.
    let missing_original = is_same_file(source, dest);
    let mut redistribute = false;
    if !missing_original {
        let Ok(source_config) = Config::load(source) else { return false };
        let source_version = source_config.get_string(version_key).unwrap_or_default();
        redistribute = compare_version_string(&source_version, &dest_version) > 0;
    }

    let custom_path = dest
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(CONFIG.suffix))
        .map(|id| dest.with_file_name(custom_config_file(id)))
        .filter(|path| path.exists());
    let customization = custom_path.as_deref().map(|p| file_checksum(p).to_string()).unwrap_or_default();
    if !redistribute && applied_customization == customization {
        return false;
    }

    let is_dirty = !applied_customization.is_empty();
    if (redistribute || is_dirty && !missing_original) && std::fs::copy(source, dest).is_err() {
        return false;
    }
    if let Some(custom_path) = custom_path {
        let (Ok(mut dest_config), Ok(custom_config)) = (Config::load(dest), Config::load(&custom_path)) else {
            return false;
        };
        if let Some(patch) = custom_config.get_map("patch") {
            for (key, value) in &patch {
                if !dest_config.set_item(key, value.clone()) {
                    return false;
                }
            }
        }
        if let Some(version) = dest_config.get_string(version_key) {
            dest_version = version;
        }
        if let Some(i) = dest_version.find(".custom.") {
            dest_version.truncate(i);
        }
        dest_version.push_str(".custom.");
        dest_version.push_str(&customization);
        dest_config.set_string(version_key, &dest_version);
        dest_config.set_string("customization", &customization);
        return dest_config.save_to(dest);
    }
    true
}
