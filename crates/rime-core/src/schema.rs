// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of schema.{h,cc}.
use rime_config::Config;

pub struct Schema {
    pub id: String,
    pub name: String,
    pub config: Config,
    pub page_size: usize,
    pub page_down_cycle: bool,
    pub select_keys: String,
    pub select_labels: Vec<String>,
}
impl Schema {
    pub fn new(id: &str, config: Option<Config>) -> Schema {
        let Some(config) = config else {
            return Schema {
                id: id.into(),
                name: id.into(),
                config: Config::default(),
                page_size: 5,
                page_down_cycle: false,
                select_keys: String::new(),
                select_labels: Vec::new(),
            };
        };
        let page_size = config.get_int("menu/page_size").filter(|n| *n >= 1).unwrap_or(5) as usize;
        Schema {
            id: id.into(),
            name: config.get_string("schema/name").unwrap_or_else(|| id.to_string()),
            page_size,
            page_down_cycle: config.get_bool("menu/page_down_cycle").unwrap_or(false),
            select_keys: config.get_string("menu/alternative_select_keys").unwrap_or_default(),
            select_labels: config
                .get_list("menu/alternative_select_labels")
                .unwrap_or_default()
                .iter()
                .map(|i| i.as_str().unwrap_or("").to_string())
                .collect(),
            config,
        }
    }
}
