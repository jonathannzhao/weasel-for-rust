// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! librime's configuration system as a stand-alone crate.
//!
//! * [`Item`], [`Config`]: YAML trees with `a/b/@0/@last` path access.
//! * [`build_config`], [`deploy_config_file`]: the compiler behind `build/*.yaml` with `__include`, `__patch`,
//!   `__append`, `__merge` and the plugins librime installs (auto patch, default config, legacy presets, build
//!   info, save output).
//! * [`load_deployed`], [`load_user`]: reading compiled files and the user's state files.
//! * [`CustomSettings`]: editing `*.custom.yaml`.
//!
//! Nothing in here panics on malformed files, and there is no global state.
//!
//! ```no_run
//! use rime_config::Config;
//!
//! let mut config = Config::from_yaml("menu: {page_size: 5}").unwrap();
//! assert_eq!(config.get_int("menu/page_size"), Some(5));
//! assert!(config.set_string("schema_list/@next/schema", "luna_pinyin"));
//! for entry in config.get_list("schema_list").unwrap_or_default() {
//!     assert_eq!(entry.get("schema").as_str(), Some("luna_pinyin"));
//! }
//! assert_eq!(config.to_yaml(), "menu:\n  page_size: 5\nschema_list:\n  - schema: luna_pinyin");
//! ```

mod compile;
mod config;
mod custom;
mod emit;
mod error;
mod intern;
mod item;
mod number;
mod resource;
mod yaml;

pub use compile::{
    BuildReport, build_config, compile_config, deploy_config_file, load_deployed, load_user, open_user,
};
pub use config::Config;
pub use custom::{time_stamp, 
    CustomSettings, DistributionInfo, compare_version_string, file_checksum, sign, update_config_file,
    update_signature,
};
pub use error::ConfigError;
pub use item::{Item, Map, MapIntoIter, MapIter, Node};
pub use resource::{CONFIG, DataDirs, ResourceType, resolve, resolve_with_fallback};
pub use yaml::parse_header;

/// The librime version this crate reproduces; written to `__build_info/rime_version` and signatures.
pub const RIME_VERSION: &str = "1.19.0";
