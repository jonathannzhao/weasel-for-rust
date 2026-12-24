// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! lever/switcher_settings.{h,cc}
use crate::Deployer;
use rime_config::{Config, CustomSettings, DataDirs, Item, Map};
use std::path::{Path, PathBuf};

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

/// Which schemas there are and which of them the user has selected. Edits default.custom.yaml.
pub struct SwitcherSettings {
    dirs: DataDirs,
    settings: CustomSettings,
    available: Vec<SchemaInfo>,
    selection: Vec<String>,
    hotkeys: String,
}

impl SwitcherSettings {
    pub fn new(deployer: &Deployer) -> SwitcherSettings {
        SwitcherSettings {
            dirs: deployer.dirs.clone(),
            settings: CustomSettings::new(&deployer.dirs, &deployer.distribution, "default", "Rime::SwitcherSettings"),
            available: Vec::new(),
            selection: Vec::new(),
            hotkeys: String::new(),
        }
    }

    /// False when there is no default.custom.yaml yet; everything else is loaded all the same.
    pub fn load(&mut self) -> bool {
        let loaded = self.settings.load();
        self.available.clear();
        let dirs = self.dirs.clone();
        self.add_schemas_from(&dirs.shared);
        self.add_schemas_from(&dirs.user);
        self.selection = selected_schemas(self.settings.config());
        let hotkeys = self.settings.get_list("switcher/hotkeys").unwrap_or_default();
        let hotkeys: Vec<&str> = hotkeys.iter().filter_map(Item::as_str).filter(|h| !h.is_empty()).collect();
        self.hotkeys = hotkeys.join(", ");
        loaded
    }

    /// The first schema with an id counts, so the shared copy hides one in the user's folder.
    fn add_schemas_from(&mut self, dir: &Path) {
        for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if !file.file_name().to_string_lossy().ends_with(".schema.yaml") {
                continue;
            }
            let Ok(config) = Config::load(&file.path()) else { continue };
            let string = |key: &str| config.get_string(key);
            let (Some(schema_id), Some(name)) = (string("schema/schema_id"), string("schema/name")) else { continue };
            if self.available.iter().any(|s| s.schema_id == schema_id) {
                continue;
            }
            let authors = config.get_list("schema/author").unwrap_or_default();
            let authors: Vec<&str> = authors.iter().filter_map(Item::as_str).filter(|a| !a.is_empty()).collect();
            self.available.push(SchemaInfo {
                schema_id,
                name,
                version: string("schema/version").unwrap_or_default(),
                author: authors.join("\n"),
                description: string("schema/description").unwrap_or_default(),
                file_path: file.path(),
            });
        }
    }

    pub fn available(&self) -> &[SchemaInfo] {
        &self.available
    }

    /// Ids in the user's order.
    pub fn selection(&self) -> &[String] {
        &self.selection
    }

    /// The keys that open the switcher: "Control+grave, F4".
    pub fn hotkeys(&self) -> &str {
        &self.hotkeys
    }

    pub fn select(&mut self, ids: Vec<String>) -> bool {
        let entry = |id: &String| -> Item { [("schema", Item::from(id))].into_iter().collect::<Map>().into() };
        let list: Vec<Item> = ids.iter().map(entry).collect();
        self.selection = ids;
        self.settings.customize("schema_list", list.into())
    }

    /// librime has never implemented this.
    pub fn set_hotkeys(&mut self, _hotkeys: &str) -> bool {
        false
    }

    /// Writes default.custom.yaml; false when nothing was changed. The next deployment applies it.
    pub fn save(&mut self) -> bool {
        self.settings.save()
    }

    pub fn is_first_run(&self) -> bool {
        self.settings.is_first_run()
    }

    pub fn modified(&self) -> bool {
        self.settings.modified()
    }

    pub fn settings(&mut self) -> &mut CustomSettings {
        &mut self.settings
    }
}

/// `schema_list` of default.yaml.
pub(crate) fn selected_schemas(config: &Config) -> Vec<String> {
    let list = config.get_list("schema_list").unwrap_or_default();
    list.iter().filter_map(|item| item.get("schema").as_str().map(str::to_string)).collect()
}
