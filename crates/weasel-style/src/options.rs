// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Port of `_LoadAppOptions` and `_UpdateShowNotifications` from RimeWithWeasel.cpp.
use crate::Config;
use std::collections::{BTreeMap, BTreeSet};

/// Options to set when a session starts in a given program. The keys are lower case, like the
/// program names clients send, because the original compares them without regard to case.
pub type AppOptions = BTreeMap<String, BTreeMap<String, bool>>;

pub fn load_app_options(cfg: &Config) -> AppOptions {
    let mut all = AppOptions::new();
    let Some(apps) = cfg.get_map("app_options") else {
        return all;
    };
    for (app, _) in apps.iter() {
        let app: &str = app;
        // names that differ only in case share one entry; the later one wins option by option
        let options = all.entry(app.to_lowercase()).or_default();
        let path = format!("app_options/{app}");
        let Some(map) = cfg.get_map(&path) else { continue };
        for (option, _) in map.iter() {
            let option: &str = option;
            if let Some(v) = cfg.get_bool(&format!("{path}/{option}")) {
                options.insert(option.to_string(), v);
            }
        }
    }
    all
}

/// Which state changes pop up a tip. `show_notifications` is either a boolean or a list of
/// option names; "schema" in the list announces schema changes, "always" stands for everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notifications {
    current: BTreeSet<String>,
    /// What weasel.yaml says; a schema without a setting of its own falls back to it.
    base: BTreeSet<String>,
}

const ALWAYS: &str = "always";

impl Notifications {
    /// From weasel.yaml. Not configured, or of another type, means "always".
    pub fn load(weasel: &Config) -> Notifications {
        let mut n = Notifications::default();
        n.update(weasel, true);
        n
    }

    /// Call it with the configuration of every schema that becomes active.
    pub fn load_schema(&mut self, schema: &Config) {
        self.update(schema, false);
    }

    fn update(&mut self, cfg: &Config, initialize: bool) {
        self.current.clear();
        if initialize {
            self.base.clear();
        }
        if let Some(show) = cfg.get_bool("show_notifications") {
            if show {
                self.current.insert(ALWAYS.to_string());
            }
            if initialize {
                self.base = self.current.clone();
            }
            return;
        }
        for i in 0..cfg.list_size("show_notifications") {
            if let Some(name) = cfg.get_string(&format!("show_notifications/@{i}")) {
                self.current.insert(name);
            }
        }
        if initialize {
            self.base = self.current.clone();
        }
        // an empty list counts as "not configured": switching everything off takes `false`
        if self.current.is_empty() {
            if initialize {
                self.base.insert(ALWAYS.to_string());
            }
            self.current = self.base.clone();
        }
    }

    /// Whether a change of `option` is announced.
    pub fn shows(&self, option: &str) -> bool {
        self.current.contains(option) || self.current.contains(ALWAYS)
    }

    /// Whether the list itself names `name`. The original asks this way about "schema", so
    /// "always" alone does not announce a schema that was loaded without a user action.
    pub fn lists(&self, name: &str) -> bool {
        self.current.contains(name)
    }
}

/// How long a tip stays, in milliseconds; 0 disables tips.
pub fn show_notifications_time(weasel: &Config) -> i32 {
    weasel.get_int("show_notifications_time").unwrap_or(1200)
}

/// All sessions share one ascii_mode.
pub fn global_ascii(weasel: &Config) -> bool {
    weasel.get_bool("global_ascii").unwrap_or(false)
}
