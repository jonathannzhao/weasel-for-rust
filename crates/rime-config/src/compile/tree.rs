// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The tree while the compiler works on it. Containers have identity: librime records "the node in this slot of
//! that container" for every `__include` and `__patch`, and shares included nodes until one of the owners
//! changes them. Both matter for the result, so this keeps the reference semantics of config_types.h and
//! config_cow_ref.h instead of using the immutable [`Item`].

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::Arc;

use super::Resource;
use crate::config::{MAX_LIST_INDEX, is_list_item_reference, resolve_list_index, split_path};
use crate::{Item, Map};

#[derive(Clone)]
pub(super) enum Tree {
    Value(Item),
    List(ListNode),
    Map(MapNode),
}

/// Null, or a node.
pub(super) type Slot = Option<Tree>;
pub(super) type ListNode = Rc<RefCell<Elements>>;
pub(super) type MapNode = Rc<RefCell<Entries>>;

/// A `Vec` and a `BTreeMap` that are freed in a loop. Nodes that include each other add up to trees of any depth,
/// and the recursion Rust generates for them would overflow the stack.
#[derive(Default)]
pub(super) struct Elements(Vec<Slot>);

#[derive(Default)]
pub(super) struct Entries(BTreeMap<Arc<str>, Slot>);

impl Deref for Elements {
    type Target = Vec<Slot>;
    fn deref(&self) -> &Vec<Slot> {
        &self.0
    }
}

impl DerefMut for Elements {
    fn deref_mut(&mut self) -> &mut Vec<Slot> {
        &mut self.0
    }
}

impl Deref for Entries {
    type Target = BTreeMap<Arc<str>, Slot>;
    fn deref(&self) -> &BTreeMap<Arc<str>, Slot> {
        &self.0
    }
}

impl DerefMut for Entries {
    fn deref_mut(&mut self) -> &mut BTreeMap<Arc<str>, Slot> {
        &mut self.0
    }
}

impl Drop for Elements {
    fn drop(&mut self) {
        free(std::mem::take(&mut self.0));
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        free(std::mem::take(&mut self.0).into_values().collect());
    }
}

fn free(mut nodes: Vec<Slot>) {
    while let Some(node) = nodes.pop() {
        // Only the last owner of a container gets at its content, which leaves an empty one to drop.
        match node {
            Some(Tree::List(list)) => {
                if let Some(list) = Rc::into_inner(list) {
                    nodes.append(&mut list.into_inner().0);
                }
            }
            Some(Tree::Map(map)) => {
                if let Some(map) = Rc::into_inner(map) {
                    nodes.extend(std::mem::take(&mut map.into_inner().0).into_values());
                }
            }
            Some(Tree::Value(_)) | None => {}
        }
    }
}

pub(super) fn new_list(elements: Vec<Slot>) -> ListNode {
    Rc::new(RefCell::new(Elements(elements)))
}

impl Tree {
    pub fn value(&self) -> Option<&str> {
        match self {
            Tree::Value(item) => item.as_str(),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Tree::Value(item) => item.is_empty(),
            Tree::List(list) => list.borrow().is_empty(),
            Tree::Map(map) => map.borrow().is_empty(),
        }
    }
}

/// Looks up without inserting.
fn child(node: &Slot, key: &str) -> Slot {
    match node {
        Some(Tree::List(list)) if is_list_item_reference(key) => {
            let list = list.borrow();
            list.get(resolve_list_index(list.len(), key).0 as usize)?.clone()
        }
        Some(Tree::Map(map)) if !is_list_item_reference(key) => map.borrow().get(key)?.clone(),
        _ => None,
    }
}

/// `ConfigData::Traverse`
pub(super) fn traverse(root: &Slot, path: &str) -> Slot {
    split_path(path).try_fold(root.clone(), |node, key| child(&node, key).map(Some)).flatten()
}

/// A finished subtree.
#[derive(Clone, Default)]
pub(super) struct Frozen {
    pub item: Item,
    /// Number of nodes when written out, that is, counting shared ones as often as they appear.
    pub nodes: usize,
    depth: usize,
}

/// Converts to the immutable form. Shared nodes stay shared; `done` has those converted already by their address.
/// `None` if the tree is deeper than `max_depth`.
pub(super) fn freeze(node: &Slot, done: &mut HashMap<usize, Frozen>, max_depth: usize) -> Option<Frozen> {
    let address = match node {
        None => return Some(Frozen { nodes: 1, ..Frozen::default() }),
        Some(Tree::Value(item)) => return Some(Frozen { item: item.clone(), nodes: 1, depth: 0 }),
        Some(Tree::List(list)) => Rc::as_ptr(list) as usize,
        Some(Tree::Map(map)) => Rc::as_ptr(map) as usize,
    };
    if let Some(finished) = done.get(&address) {
        return (finished.depth <= max_depth).then(|| finished.clone());
    }
    let max_depth = max_depth.checked_sub(1)?;
    let (mut nodes, mut depth) = (1usize, 0);
    let mut child = |slot: &Slot| {
        let child = freeze(slot, done, max_depth)?;
        nodes = nodes.saturating_add(child.nodes);
        depth = depth.max(child.depth);
        Some(child.item)
    };
    let item: Item = match node {
        Some(Tree::Map(map)) => {
            let map = map.borrow();
            let entries = map.iter().map(|(k, v)| Some((k.clone(), child(v)?)));
            Map::from_pairs(entries.collect::<Option<_>>()?).into()
        }
        Some(Tree::List(list)) => list.borrow().iter().map(child).collect::<Option<Vec<_>>>()?.into(),
        _ => Item::NULL,
    };
    let frozen = Frozen { item, nodes, depth: depth + 1 };
    done.insert(address, frozen.clone());
    Some(frozen)
}

/// A place in the tree that can be read and assigned (`ConfigItemRef` and its subclasses).
pub(super) enum Target {
    /// The root of a file.
    Root(Rc<Resource>),
    ListSlot(ListNode, usize),
    MapSlot(MapNode, Arc<str>),
    /// Reads through `parent`; the first write replaces the container in `parent` by a copy.
    Cow {
        parent: Rc<Target>,
        key: Arc<str>,
        copied: Cell<bool>,
    },
}

impl Target {
    pub fn cow(parent: &Rc<Target>, key: &str) -> Rc<Target> {
        Rc::new(Target::Cow { parent: parent.clone(), key: key.into(), copied: Cell::new(false) })
    }

    pub fn get(&self) -> Slot {
        match self {
            Target::Root(resource) => resource.root.borrow().clone(),
            Target::ListSlot(list, index) => list.borrow().get(*index)?.clone(),
            Target::MapSlot(map, key) => map.borrow().get(key)?.clone(),
            Target::Cow { parent, key, .. } => child(&parent.get(), key),
        }
    }

    pub fn set(&self, item: Slot) {
        match self {
            Target::Root(resource) => {
                resource.root.replace(item);
            }
            Target::ListSlot(list, index) => set_at(list, *index, item),
            Target::MapSlot(map, key) => {
                map.borrow_mut().insert(key.clone(), item);
            }
            Target::Cow { parent, key, copied } if is_list_item_reference(key) => {
                let list = match parent.get() {
                    Some(Tree::List(list)) if copied.get() => list,
                    other => {
                        let elements = match other {
                            Some(Tree::List(list)) => list.borrow().to_vec(),
                            _ => Vec::new(),
                        };
                        let copy = new_list(elements);
                        parent.set(Some(Tree::List(copy.clone())));
                        copied.set(true);
                        copy
                    }
                };
                // Resolved again for every write, so "@before 0" inserts each time something is written through
                // the same reference.
                let (index, will_insert) = resolve_list_index(list.borrow().len(), key);
                if index > MAX_LIST_INDEX {
                    return;
                }
                let index = index as usize;
                if will_insert {
                    let mut list = list.borrow_mut();
                    if index > list.len() {
                        list.resize(index, None);
                    }
                    list.insert(index, None);
                }
                set_at(&list, index, item);
            }
            Target::Cow { parent, key, copied } => {
                let map = match parent.get() {
                    Some(Tree::Map(map)) if copied.get() => map,
                    other => {
                        let entries = match other {
                            Some(Tree::Map(map)) => map.borrow().0.clone(),
                            _ => BTreeMap::new(),
                        };
                        let copy = Rc::new(RefCell::new(Entries(entries)));
                        parent.set(Some(Tree::Map(copy.clone())));
                        copied.set(true);
                        copy
                    }
                };
                map.borrow_mut().insert(key.clone(), item);
            }
        }
    }

    /// The map in this place, put there if there is something else (`ConfigItemRef::AsMap`).
    pub fn as_map(&self) -> MapNode {
        if let Some(Tree::Map(map)) = self.get() {
            return map;
        }
        let map = MapNode::default();
        self.set(Some(Tree::Map(map.clone())));
        map
    }

    /// The same for a list.
    pub fn as_list(&self) -> ListNode {
        if let Some(Tree::List(list)) = self.get() {
            return list;
        }
        let list = ListNode::default();
        self.set(Some(Tree::List(list.clone())));
        list
    }
}

/// `ConfigList::SetAt`
fn set_at(list: &ListNode, index: usize, item: Slot) {
    let mut list = list.borrow_mut();
    if index >= list.len() {
        list.resize(index + 1, None);
    }
    if let Some(slot) = list.get_mut(index) {
        *slot = item;
    }
}
