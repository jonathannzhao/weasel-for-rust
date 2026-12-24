// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the settings program asks of the engine.
use rime_config::{Config, CustomSettings, DataDirs, DistributionInfo, Item, Map};
use rime_levers::Learned;
use std::path::{Path, PathBuf};

/// Everything that needs the engine itself. Counterpart of the C functions `deploy`,
/// `sync_user_data` and of the dictionary half of `rime_levers_api.h`.
pub trait Levers {
    /// Task "installation_update": makes sure installation.yaml exists and names the folder
    /// for synchronized data.
    fn installation_update(&mut self) -> bool;
    /// Rebuilds default.yaml, all selected schemas and their dictionaries.
    fn deploy(&mut self) -> bool;
    /// Rebuilds one more configuration file, here weasel.yaml.
    fn deploy_config_file(&mut self, file_name: &str, version_key: &str) -> bool;
    /// Merges and writes the snapshots of all user dictionaries; returns when it is done.
    fn sync_user_data(&mut self) -> bool;
    /// `<sync dir>/<installation id>`
    fn user_data_sync_dir(&self) -> PathBuf;

    fn user_dict_list(&mut self) -> Vec<String>;
    /// Writes `<user_data_sync_dir>/<dict>.userdb.txt`.
    fn backup_user_dict(&mut self, dict: &str) -> bool;
    /// Merges a snapshot into the dictionary it was made from.
    fn restore_user_dict(&mut self, snapshot: &Path) -> bool;
    /// Number of entries written, `None` on failure.
    fn export_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize>;
    /// Number of entries read, `None` on failure.
    fn import_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize>;

    /// The folder for texts to learn from, if a selected schema has any.
    fn texts_folder(&self) -> Option<PathBuf>;
    /// Learns what is in there, and forgets what is not any more. `None` on failure.
    fn learn_texts(&mut self) -> Option<Learned>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemaInfo {
    pub schema_id: String,
    pub name: String,
    pub version: String,
    /// One per line.
    pub author: String,
    pub description: String,
    pub file_path: PathBuf,
}

/// Port of lever/switcher_settings: the schema list in default.custom.yaml. It needs only
/// configuration files, no engine.
pub struct SwitcherSettings {
    dirs: DataDirs,
    settings: CustomSettings,
    pub available: Vec<SchemaInfo>,
    /// Ids in the user's order.
    pub selection: Vec<String>,
    pub hotkeys: String,
}

impl SwitcherSettings {
    pub fn new(dirs: &DataDirs, info: &DistributionInfo) -> SwitcherSettings {
        SwitcherSettings {
            dirs: dirs.clone(),
            settings: CustomSettings::new(dirs, info, "default", "Rime::SwitcherSettings"),
            available: Vec::new(),
            selection: Vec::new(),
            hotkeys: String::new(),
        }
    }

    pub fn load(&mut self) -> bool {
        let loaded = self.settings.load();
        self.available.clear();
        for dir in [self.dirs.shared.clone(), self.dirs.user.clone()] {
            self.add_schemas_from(&dir);
        }
        let config = self.settings.config();
        self.selection = config
            .get_list("schema_list")
            .unwrap_or_default()
            .iter()
            .filter_map(|item| item.get("schema").as_str().map(str::to_string))
            .collect();
        let hotkeys = config.get_list("switcher/hotkeys").unwrap_or_default();
        let hotkeys: Vec<&str> = hotkeys.iter().filter_map(Item::as_str).filter(|h| !h.is_empty()).collect();
        self.hotkeys = hotkeys.join(", ");
        loaded
    }

    /// The shared copy of a schema hides one with the same id in the user's folder.
    fn add_schemas_from(&mut self, dir: &Path) {
        let Ok(files) = std::fs::read_dir(dir) else { return };
        for file in files.flatten() {
            let path = file.path();
            if !file.file_name().to_string_lossy().ends_with(".schema.yaml") {
                continue;
            }
            let Ok(config) = Config::load(&path) else { continue };
            let (Some(schema_id), Some(name)) =
                (config.get_string("schema/schema_id"), config.get_string("schema/name"))
            else {
                continue;
            };
            if self.available.iter().any(|s| s.schema_id == schema_id) {
                continue;
            }
            let authors = config.get_list("schema/author").unwrap_or_default();
            let authors: Vec<&str> = authors.iter().filter_map(Item::as_str).filter(|a| !a.is_empty()).collect();
            self.available.push(SchemaInfo {
                schema_id,
                name,
                version: config.get_string("schema/version").unwrap_or_default(),
                author: authors.join("\n"),
                description: config.get_string("schema/description").unwrap_or_default(),
                file_path: path,
            });
        }
    }

    /// The schemas to list, selected ones first and in the user's order, and which are on.
    pub fn ordered(&self) -> Vec<(&SchemaInfo, bool)> {
        let mut rows: Vec<(&SchemaInfo, bool)> = Vec::new();
        for id in &self.selection {
            if let Some(s) = self.available.iter().find(|s| s.schema_id == *id)
                && !rows.iter().any(|(r, _)| r.schema_id == *id)
            {
                rows.push((s, true));
            }
        }
        for s in &self.available {
            if !rows.iter().any(|(r, _)| r.schema_id == s.schema_id) {
                rows.push((s, false));
            }
        }
        rows
    }

    pub fn select(&mut self, ids: Vec<String>) -> bool {
        let entry = |id: &String| -> Item { [("schema", Item::from(id))].into_iter().collect::<Map>().into() };
        let list: Vec<Item> = ids.iter().map(entry).collect();
        self.selection = ids;
        self.settings.customize("schema_list", list.into())
    }

    /// False when nothing was changed.
    pub fn save(&mut self) -> bool {
        self.settings.save()
    }
    pub fn is_first_run(&self) -> bool {
        self.settings.is_first_run()
    }
}
