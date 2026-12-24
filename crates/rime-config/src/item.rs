// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The value tree (config_types.{h,cc}): null, scalar, list or map, shared by reference counting.

use std::sync::Arc;

/// Null = `None`. Cloning copies a pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item(pub Option<Arc<Node>>);

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Value(String),
    List(Vec<Item>),
    Map(Map),
}

/// A string-keyed map that iterates like `std::map<string, ...>`: sorted by key, bytewise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    entries: Vec<(Arc<str>, Item)>,
}

impl Map {
    pub const fn new() -> Map {
        Map { entries: Vec::new() }
    }

    /// Pairs in document order; a repeated key keeps the last value, as `std::map::operator[]` does.
    pub(crate) fn from_pairs(mut pairs: Vec<(Arc<str>, Item)>) -> Map {
        if !pairs.windows(2).all(|w| w[0].0 < w[1].0) {
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            // The sort is stable, so the last of a run of equal keys is the last one written.
            pairs.dedup_by(|later, kept| {
                let same = later.0 == kept.0;
                if same {
                    kept.1 = std::mem::take(&mut later.1);
                }
                same
            });
        }
        Map { entries: pairs }
    }

    fn position(&self, key: &str) -> Result<usize, usize> {
        self.entries.binary_search_by(|(k, _)| (**k).cmp(key))
    }

    pub fn get(&self, key: &str) -> Option<&Item> {
        self.position(key).ok().map(|i| &self.entries[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Item> {
        match self.position(key) {
            Ok(i) => Some(&mut self.entries[i].1),
            Err(_) => None,
        }
    }

    /// `ConfigMap::HasKey`: a key whose value is null does not count.
    pub fn has_key(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| !v.is_null())
    }

    /// `ConfigMap::Set`: adds or replaces.
    pub fn set(&mut self, key: impl AsRef<str>, item: Item) {
        *self.entry(key.as_ref()) = item;
    }

    /// Slot for `key`, created as null when absent (`std::map::operator[]`).
    pub fn entry(&mut self, key: &str) -> &mut Item {
        let i = match self.position(key) {
            Ok(i) => i,
            Err(i) => {
                self.entries.insert(i, (key.into(), Item::NULL));
                i
            }
        };
        &mut self.entries[i].1
    }

    pub fn remove(&mut self, key: &str) -> Option<Item> {
        self.position(key).ok().map(|i| self.entries.remove(i).1)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> MapIter<'_> {
        MapIter(self.entries.iter())
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.entries.iter().map(|(k, _)| &**k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Item> + '_ {
        self.entries.iter().map(|(_, v)| v)
    }
}

/// Iterates `(&str, &Item)` in key order.
#[derive(Clone, Debug)]
pub struct MapIter<'a>(std::slice::Iter<'a, (Arc<str>, Item)>);

impl<'a> Iterator for MapIter<'a> {
    type Item = (&'a str, &'a Item);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (&**k, v))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for MapIter<'_> {}

impl DoubleEndedIterator for MapIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(k, v)| (&**k, v))
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a str, &'a Item);
    type IntoIter = MapIter<'a>;
    fn into_iter(self) -> MapIter<'a> {
        self.iter()
    }
}

/// Iterates `(String, Item)` in key order.
#[derive(Debug)]
pub struct MapIntoIter(std::vec::IntoIter<(Arc<str>, Item)>);

impl Iterator for MapIntoIter {
    type Item = (String, Item);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (k.to_string(), v))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl IntoIterator for Map {
    type Item = (String, Item);
    type IntoIter = MapIntoIter;
    fn into_iter(self) -> MapIntoIter {
        MapIntoIter(self.entries.into_iter())
    }
}

impl<K: AsRef<str>> FromIterator<(K, Item)> for Map {
    fn from_iter<T: IntoIterator<Item = (K, Item)>>(iter: T) -> Map {
        Map::from_pairs(iter.into_iter().map(|(k, v)| (k.as_ref().into(), v)).collect())
    }
}

impl Item {
    pub const NULL: Item = Item(None);

    pub fn node(&self) -> Option<&Node> {
        self.0.as_deref()
    }

    pub fn is_null(&self) -> bool {
        self.0.is_none()
    }

    pub fn is_value(&self) -> bool {
        matches!(self.node(), Some(Node::Value(_)))
    }

    pub fn is_list(&self) -> bool {
        matches!(self.node(), Some(Node::List(_)))
    }

    pub fn is_map(&self) -> bool {
        matches!(self.node(), Some(Node::Map(_)))
    }

    /// `ConfigItem::empty()`: null, "", [] and {}.
    pub fn is_empty(&self) -> bool {
        match self.node() {
            None => true,
            Some(Node::Value(s)) => s.is_empty(),
            Some(Node::List(l)) => l.is_empty(),
            Some(Node::Map(m)) => m.is_empty(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.node() {
            Some(Node::Value(s)) => Some(s),
            _ => None,
        }
    }

    /// Only "true" and "false", in any letter case.
    pub fn as_bool(&self) -> Option<bool> {
        let s = self.as_str()?;
        if s.eq_ignore_ascii_case("true") {
            Some(true)
        } else if s.eq_ignore_ascii_case("false") {
            Some(false)
        } else {
            None
        }
    }

    pub fn as_int(&self) -> Option<i32> {
        crate::number::parse_int(self.as_str()?)
    }

    pub fn as_double(&self) -> Option<f64> {
        crate::number::parse_double(self.as_str()?)
    }

    pub fn as_list(&self) -> Option<&[Item]> {
        match self.node() {
            Some(Node::List(l)) => Some(l),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&Map> {
        match self.node() {
            Some(Node::Map(m)) => Some(m),
            _ => None,
        }
    }

    /// Map lookup by a literal key (no path syntax); null when this is not a map or the key is absent.
    pub fn get(&self, key: &str) -> Item {
        self.as_map().and_then(|m| m.get(key)).cloned().unwrap_or_default()
    }

    /// List element; null when this is not a list or the index is out of range.
    pub fn at(&self, i: usize) -> Item {
        self.as_list().and_then(|l| l.get(i)).cloned().unwrap_or_default()
    }

    /// Number of list elements, 0 for anything else.
    pub fn list_len(&self) -> usize {
        self.as_list().map_or(0, <[Item]>::len)
    }
}

impl From<Node> for Item {
    fn from(node: Node) -> Item {
        Item(Some(Arc::new(node)))
    }
}

impl From<String> for Item {
    fn from(s: String) -> Item {
        Node::Value(s).into()
    }
}

impl From<&String> for Item {
    fn from(s: &String) -> Item {
        Node::Value(s.clone()).into()
    }
}

impl From<&str> for Item {
    fn from(s: &str) -> Item {
        Node::Value(s.to_string()).into()
    }
}

impl From<bool> for Item {
    fn from(b: bool) -> Item {
        if b { "true" } else { "false" }.into()
    }
}

impl From<i32> for Item {
    fn from(i: i32) -> Item {
        i.to_string().into()
    }
}

impl From<f64> for Item {
    fn from(d: f64) -> Item {
        crate::number::format_double(d).into()
    }
}

impl From<Vec<Item>> for Item {
    fn from(l: Vec<Item>) -> Item {
        Node::List(l).into()
    }
}

impl From<Map> for Item {
    fn from(m: Map) -> Item {
        Node::Map(m).into()
    }
}
