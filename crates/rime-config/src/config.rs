// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! A configuration tree with path access (config_data.{h,cc}, class Config of config_component.{h,cc}).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::number::strtoul10;
use crate::{ConfigError, Item, Map, Node, emit, yaml};

/// Writing to `@<index>` pads the list with nulls; librime would try to allocate any size asked for.
pub(crate) const MAX_LIST_INDEX: u32 = 1 << 20;
/// Deeper paths would overflow the stack of every recursive walk, in librime as well.
pub(crate) const MAX_PATH_DEPTH: usize = 100;

/// A tree plus "modified" flag and file path.
#[derive(Clone, Debug, Default)]
pub struct Config {
    root: Item,
    file_path: PathBuf,
    modified: bool,
}

impl Config {
    pub fn new() -> Config {
        Config::default()
    }

    pub fn from_item(root: Item) -> Config {
        Config { root, ..Config::default() }
    }

    pub fn from_yaml(text: &str) -> Result<Config, ConfigError> {
        yaml::parse(text).map(Config::from_item)
    }

    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = read_text(path)?;
        Ok(Config { root: yaml::parse(&text)?, file_path: path.to_path_buf(), modified: false })
    }

    /// The config stored at `path`, or an empty one that `save` will create there.
    pub fn open(path: &Path) -> Config {
        Config::load(path).unwrap_or_else(|_| Config { file_path: path.to_path_buf(), ..Config::default() })
    }

    /// Writes the tree back to the file it belongs to; false when nothing was modified or there is no file.
    pub fn save(&mut self) -> bool {
        if !self.modified || self.file_path.as_os_str().is_empty() {
            return false;
        }
        // Cleared even if writing fails, like ConfigData::SaveToFile.
        self.modified = false;
        self.save_to(&self.file_path)
    }

    pub fn save_to(&self, path: &Path) -> bool {
        !path.as_os_str().is_empty() && write_text(path, &self.to_yaml()).is_ok()
    }

    pub fn to_yaml(&self) -> String {
        emit::to_yaml(&self.root)
    }

    pub fn root(&self) -> Item {
        self.root.clone()
    }

    pub fn set_root(&mut self, root: Item) {
        self.root = root;
        self.modified = true;
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn set_file_path(&mut self, path: &Path) {
        self.file_path = path.to_path_buf();
    }

    pub fn modified(&self) -> bool {
        self.modified
    }

    pub fn set_modified(&mut self) {
        self.modified = true;
    }

    /// Node at `path` without touching its reference count.
    pub fn find(&self, path: &str) -> Option<&Item> {
        find(&self.root, path)
    }

    pub fn get_item(&self, path: &str) -> Item {
        self.find(path).cloned().unwrap_or_default()
    }

    pub fn get_bool(&self, path: &str) -> Option<bool> {
        self.find(path)?.as_bool()
    }

    pub fn get_int(&self, path: &str) -> Option<i32> {
        self.find(path)?.as_int()
    }

    pub fn get_double(&self, path: &str) -> Option<f64> {
        self.find(path)?.as_double()
    }

    pub fn get_string(&self, path: &str) -> Option<String> {
        self.get_str(path).map(str::to_string)
    }

    pub fn get_str(&self, path: &str) -> Option<&str> {
        self.find(path)?.as_str()
    }

    pub fn get_list(&self, path: &str) -> Option<Vec<Item>> {
        self.find(path)?.as_list().map(<[Item]>::to_vec)
    }

    pub fn get_map(&self, path: &str) -> Option<Map> {
        self.find(path)?.as_map().cloned()
    }

    pub fn list_size(&self, path: &str) -> usize {
        self.find(path).map_or(0, Item::list_len)
    }

    pub fn is_null(&self, path: &str) -> bool {
        self.find(path).is_none_or(Item::is_null)
    }

    /// Like librime's `Config::IsValue`, also true when there is nothing at `path`. The same goes for
    /// `is_list` and `is_map`.
    pub fn is_value(&self, path: &str) -> bool {
        self.find(path).is_none_or(|p| p.is_null() || p.is_value())
    }

    pub fn is_list(&self, path: &str) -> bool {
        self.find(path).is_none_or(|p| p.is_null() || p.is_list())
    }

    pub fn is_map(&self, path: &str) -> bool {
        self.find(path).is_none_or(|p| p.is_null() || p.is_map())
    }

    /// Adds or replaces the node at `path`, creating maps and lists on the way. False, and nothing changed,
    /// when an existing node on the way has the wrong type.
    pub fn set_item(&mut self, path: &str, item: Item) -> bool {
        // Empty segments address the node they follow when writing (but not when reading).
        let keys: Vec<&str> = split_path(path).filter(|k| !k.is_empty()).collect();
        if keys.len() > MAX_PATH_DEPTH || !can_write(&self.root, &keys) {
            return false;
        }
        write(&mut self.root, &keys, item);
        self.modified = true;
        true
    }

    pub fn set_bool(&mut self, path: &str, value: bool) -> bool {
        self.set_item(path, value.into())
    }

    pub fn set_int(&mut self, path: &str, value: i32) -> bool {
        self.set_item(path, value.into())
    }

    pub fn set_double(&mut self, path: &str, value: f64) -> bool {
        self.set_item(path, value.into())
    }

    pub fn set_string(&mut self, path: &str, value: &str) -> bool {
        self.set_item(path, value.into())
    }
}

/// `ConfigData::SplitPath`: leading slashes are ignored, empty segments elsewhere are kept.
pub(crate) fn split_path(path: &str) -> std::str::Split<'_, char> {
    path.trim_start_matches('/').split('/')
}

/// `ConfigData::IsListItemReference`
pub(crate) fn is_list_item_reference(key: &str) -> bool {
    let b = key.as_bytes();
    b.len() > 1 && b[0] == b'@' && b[1].is_ascii_alphanumeric()
}

/// `ConfigData::ResolveListIndex` for a list of `len` elements: the index, and whether a write inserts a new
/// element there ("before", "after") instead of replacing one.
pub(crate) fn resolve_list_index(len: usize, key: &str) -> (u32, bool) {
    if !is_list_item_reference(key) {
        return (0, false);
    }
    let len = u32::try_from(len).unwrap_or(u32::MAX);
    let mut rest = &key[1..];
    let mut index = 0u32;
    let mut will_insert = false;
    if let Some(r) = rest.strip_prefix("next") {
        rest = r;
        index = len;
    } else if let Some(r) = rest.strip_prefix("before") {
        rest = r;
        will_insert = true;
    } else if let Some(r) = rest.strip_prefix("after") {
        rest = r;
        index = 1; // after i == before i+1
        will_insert = true;
    }
    rest = rest.strip_prefix(' ').unwrap_or(rest);
    if rest.starts_with("last") {
        // When the list is empty, both "before last" and "after last" are 0 or 1 minus nothing.
        index = index.wrapping_add(len);
        index = index.saturating_sub(1);
    } else {
        index = index.wrapping_add(strtoul10(rest));
    }
    (index, will_insert)
}

/// `ConfigData::Traverse`
pub(crate) fn find<'a>(root: &'a Item, path: &str) -> Option<&'a Item> {
    if path.is_empty() || path == "/" {
        return Some(root);
    }
    let mut p = root;
    for key in split_path(path) {
        p = match p.node()? {
            Node::List(l) if is_list_item_reference(key) => l.get(resolve_list_index(l.len(), key).0 as usize)?,
            Node::Map(m) if !is_list_item_reference(key) => m.get(key)?,
            _ => return None,
        };
    }
    Some(p)
}

/// The type checks of TraverseCopyOnWrite, all done before anything is written.
fn can_write(root: &Item, keys: &[&str]) -> bool {
    let mut p = Some(root);
    for key in keys {
        let is_list = is_list_item_reference(key);
        p = match p.and_then(Item::node) {
            None => {
                if is_list && resolve_list_index(0, key).0 > MAX_LIST_INDEX {
                    return false;
                }
                None
            }
            Some(Node::List(l)) if is_list => {
                let index = resolve_list_index(l.len(), key).0;
                if index > MAX_LIST_INDEX {
                    return false;
                }
                l.get(index as usize)
            }
            Some(Node::Map(m)) if !is_list => m.get(key),
            _ => return false,
        };
    }
    true
}

/// Copies shared nodes on the way down, so other owners of the tree never see the change.
fn write(slot: &mut Item, keys: &[&str], item: Item) {
    let Some((key, rest)) = keys.split_first() else {
        *slot = item;
        return;
    };
    if is_list_item_reference(key) {
        let node = slot.0.get_or_insert_with(|| Arc::new(Node::List(Vec::new())));
        let Node::List(list) = Arc::make_mut(node) else { return };
        let (index, will_insert) = resolve_list_index(list.len(), key);
        let index = index as usize;
        if will_insert {
            // "@before 0/key" starts from a copy of the element that is there now, an oddity of ConfigCowRef.
            let mut child = if rest.is_empty() { Item::NULL } else { list.get(index).cloned().unwrap_or_default() };
            write(&mut child, rest, item);
            if index > list.len() {
                list.resize(index, Item::NULL);
            }
            list.insert(index, child);
        } else {
            if index >= list.len() {
                list.resize(index + 1, Item::NULL);
            }
            write(&mut list[index], rest, item);
        }
    } else {
        let node = slot.0.get_or_insert_with(|| Arc::new(Node::Map(Map::new())));
        let Node::Map(map) = Arc::make_mut(node) else { return };
        write(map.entry(key), rest, item);
    }
}

/// What a text-mode `std::ifstream` hands to yaml-cpp, decoded to UTF-8.
pub(crate) fn read_text(path: &Path) -> Result<String, ConfigError> {
    let bytes = std::fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ConfigError::NotFound(path.display().to_string()),
        _ => ConfigError::Io(format!("cannot read {}: {e}", path.display())),
    })?;
    Ok(yaml::decode_file(bytes))
}

/// What a text-mode `std::ofstream` writes: "\n" becomes "\r\n" on Windows.
pub(crate) fn write_text(path: &Path, text: &str) -> std::io::Result<()> {
    if cfg!(windows) { std::fs::write(path, text.replace('\n', "\r\n")) } else { std::fs::write(path, text) }
}
