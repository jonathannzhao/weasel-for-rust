// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The configuration compiler: config_compiler.cc and the plugins of rime/config/plugins.h.
//!
//! Reading a file records every `__include` and `__patch` as a dependency of the node it appears in; linking
//! resolves the dependencies of the root, which resolves whatever they depend on first.

mod tree;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::config::{MAX_PATH_DEPTH, is_list_item_reference, read_text, resolve_list_index, split_path};
use crate::intern::Interner;
use crate::yaml::{Document, Event, parse_document};
use crate::{CONFIG, Config, ConfigError, DataDirs, Item, RIME_VERSION, compare_version_string};
use tree::{ListNode, MapNode, Slot, Target, Tree, freeze, new_list, traverse};

const INCLUDE_DIRECTIVE: &str = "__include";
const PATCH_DIRECTIVE: &str = "__patch";
const APPEND_DIRECTIVE: &str = "__append";
const MERGE_DIRECTIVE: &str = "__merge";
const ADD_SUFFIX_OPERATOR: &str = "/+";
const EQU_SUFFIX_OPERATOR: &str = "/=";

/// Limits for files that are out to exhaust the stack or the memory. librime has none and crashes. The deepest
/// files that get through took up to 640 KB of stack when measured; threads usually have 1 MB.
const MAX_RESOLVE_DEPTH: usize = 300;
const MAX_MERGE_DEPTH: usize = 500;
const MAX_TREE_DEPTH: usize = 600;
const MAX_NODES: usize = 1 << 21;
const MAX_TEXT: usize = 1 << 24;

/// Everything the compiler can say about one build.
#[derive(Clone, Debug, Default)]
pub struct BuildReport {
    /// The resulting tree; best effort when `linked` is false.
    pub config: Config,
    /// The source file was found and parsed.
    pub loaded: bool,
    /// Every dependency was resolved and every plugin succeeded.
    pub linked: bool,
    /// What librime logs as errors.
    pub errors: Vec<String>,
    /// What librime logs as warnings; local references cause some in perfectly good files.
    pub warnings: Vec<String>,
    /// Why the source file could not be loaded.
    pub load_error: Option<ConfigError>,
}

/// Compiles `<id>.yaml` without writing anything. `with_plugins` adds what librime's deployer adds: the user's
/// `<id>.custom.yaml`, the sections every schema takes from default.yaml, `import_preset` and `__build_info`.
pub fn compile_config(dirs: &DataDirs, id: &str, with_plugins: bool) -> BuildReport {
    let mut compiler = Compiler::new(dirs, with_plugins);
    let resource = compiler.compile(id);
    let loaded = resource.loaded.get();
    let mut linked = loaded && compiler.link(&resource);
    let mut frozen = freeze(&resource.root.borrow(), &mut HashMap::new(), MAX_TREE_DEPTH);
    let mut errors = std::mem::take(&mut compiler.errors);
    let warnings = std::mem::take(&mut compiler.warnings);
    if frozen.as_ref().is_none_or(|f| f.nodes > MAX_NODES) {
        errors.push(format!("{id}: the result is too large"));
        linked = false;
        frozen = None;
    }
    let mut config = Config::from_item(frozen.unwrap_or_default().item);
    config.set_file_path(&resource.path);
    let load_error = resource.error.take();
    BuildReport { config, loaded, linked, errors, warnings, load_error }
}

/// Compiles `<id>.yaml` from its sources and writes `<staging>/<id>.yaml`. When something cannot be resolved the
/// result is an error and an existing build file is left alone.
pub fn build_config(dirs: &DataDirs, id: &str) -> Result<Config, ConfigError> {
    let id = CONFIG.to_resource_id(id);
    let report = compile_config(dirs, &id, true);
    if let Some(error) = report.load_error {
        return Err(error);
    }
    if !report.linked {
        return Err(ConfigError::Link(report.errors.join("; ")));
    }
    let mut config = report.config;
    let path = dirs.resolve_staging(&CONFIG, &id);
    create_directory(&dirs.staging);
    if !config.save_to(&path) {
        return Err(ConfigError::Io(format!("cannot write {}", path.display())));
    }
    config.set_file_path(&path);
    Ok(config)
}

/// `ConfigFileUpdate`: rebuilds `<staging>/<file_name>` if any of its sources changed. As in librime the result
/// says nothing about whether the file could be built; use [`build_config`] to find out.
pub fn deploy_config_file(dirs: &DataDirs, file_name: &str, version_key: &str) -> bool {
    trash_deprecated_user_copy(
        &dirs.shared.join(file_name),
        &dirs.user.join(file_name),
        version_key,
        &dirs.user.join("trash"),
    );
    let deployed = load_deployed(dirs, file_name).unwrap_or_default();
    if needs_update(&deployed, dirs) {
        if !create_directory(&dirs.staging) {
            return false;
        }
        // An error leaves the previous build in place.
        let _ = build_config(dirs, file_name);
    }
    true
}

/// The compiled config: staging first, then prebuilt. `None` if there is none or it cannot be parsed.
pub fn load_deployed(dirs: &DataDirs, id: &str) -> Option<Config> {
    Config::load(&dirs.resolve_deployed(&CONFIG, &CONFIG.to_resource_id(id))).ok()
}

/// A file of the user folder such as user.yaml or installation.yaml.
pub fn load_user(dirs: &DataDirs, id: &str) -> Option<Config> {
    Config::load(&dirs.resolve_user(&CONFIG, &CONFIG.to_resource_id(id))).ok()
}

/// Like [`load_user`], but a missing file gives an empty config that [`Config::save`] will create.
pub fn open_user(dirs: &DataDirs, id: &str) -> Config {
    Config::open(&dirs.resolve_user(&CONFIG, &CONFIG.to_resource_id(id)))
}

fn create_directory(dir: &Path) -> bool {
    std::fs::create_dir_all(dir).is_ok()
}

/// Seconds since 1970 as librime stores them, in a 32-bit integer.
fn modified_time(path: &Path) -> Option<i32> {
    let time = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i32,
        Err(e) => (e.duration().as_secs() as i32).wrapping_neg(),
    })
}

/// `ConfigNeedsUpdate`: whether a source file was added, removed or changed since the build.
fn needs_update(config: &Config, dirs: &DataDirs) -> bool {
    let root = config.root();
    let timestamps = root.get("__build_info").get("timestamps");
    let Some(timestamps) = timestamps.as_map() else { return true };
    timestamps.iter().any(|(id, recorded)| {
        let Some(recorded) = recorded.as_int() else { return true };
        let source = dirs.resolve_source(&CONFIG, id);
        if source.exists() { modified_time(&source) != Some(recorded) } else { recorded != 0 }
    })
}

/// Moves away the copy that an older version of Rime made of a shared file, unless the user has a newer one.
fn trash_deprecated_user_copy(shared: &Path, user: &Path, version_key: &str, trash: &Path) -> bool {
    if !shared.exists() || !user.exists() || is_same_file(shared, user) {
        return false;
    }
    let version = |path: &Path| Config::load(path).ok().and_then(|c| c.get_string(version_key));
    let mut shared_version = version(shared).unwrap_or_default();
    // "X.Y.minimal" counts as "X.Y", so that the full version a user installed is kept.
    if let Some(i) = shared_version.find(".minimal") {
        shared_version.truncate(i);
    }
    let mut user_version = version(user).unwrap_or_default();
    let customized = user_version.find(".custom.");
    if let Some(i) = customized {
        user_version.truncate(i);
    }
    let order = compare_version_string(&shared_version, &user_version);
    if order < 0 || order == 0 && customized.is_none() || !create_directory(trash) {
        return false;
    }
    user.file_name().is_some_and(|name| std::fs::rename(user, trash.join(name)).is_ok())
}

pub(crate) fn is_same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// One source file.
struct Resource {
    id: String,
    path: PathBuf,
    root: RefCell<Slot>,
    loaded: Cell<bool>,
    error: Cell<Option<ConfigError>>,
}

/// "file:path/to/node?"
#[derive(Clone)]
struct Reference {
    resource_id: String,
    local_path: String,
    optional: bool,
}

impl std::fmt::Display for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let optional = if self.optional { " <optional>" } else { "" };
        write!(f, "{}:{}{optional}", self.resource_id, self.local_path)
    }
}

enum Action {
    /// The node at this path below has dependencies of its own.
    PendingChild(String),
    Include(Reference),
    PatchReference(Reference),
    PatchLiteral(MapNode),
}

impl Action {
    /// Order of execution within a node, whatever the order in the file.
    fn priority(&self) -> u8 {
        match self {
            Action::PendingChild(_) => 0,
            Action::Include(_) => 1,
            Action::PatchReference(_) | Action::PatchLiteral(_) => 2,
        }
    }
}

struct Dependency {
    target: Rc<Target>,
    action: Action,
}

struct Compiler<'a> {
    dirs: &'a DataDirs,
    with_plugins: bool,
    resources: BTreeMap<String, Rc<Resource>>,
    /// The node being read and its ancestors, with the key of each.
    node_stack: Vec<Rc<Target>>,
    key_stack: Vec<Arc<str>>,
    /// By full path: "resource_id:/path/to/@0/node".
    dependencies: HashMap<String, Vec<Rc<Dependency>>>,
    /// Paths being resolved, to detect circles.
    resolve_chain: Vec<String>,
    merge_depth: usize,
    interner: Interner,
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl<'a> Compiler<'a> {
    fn new(dirs: &'a DataDirs, with_plugins: bool) -> Compiler<'a> {
        Compiler {
            dirs,
            with_plugins,
            resources: BTreeMap::new(),
            node_stack: Vec::new(),
            key_stack: Vec::new(),
            dependencies: HashMap::new(),
            resolve_chain: Vec::new(),
            merge_depth: 0,
            interner: Interner::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn log_error(&mut self, message: String) {
        self.errors.push(message);
    }

    // ---- reading ----

    fn compile(&mut self, file_name: &str) -> Rc<Resource> {
        let id = CONFIG.to_resource_id(file_name);
        let resource = Rc::new(Resource {
            path: self.dirs.resolve_source(&CONFIG, &id),
            root: RefCell::new(None),
            loaded: Cell::new(false),
            error: Cell::new(None),
            id: id.clone(),
        });
        self.resources.insert(id, resource.clone());
        self.push(Target::Root(resource.clone()), format!("{}:", resource.id).into());
        match self.load(&resource.path) {
            Ok(root) => {
                resource.root.replace(root);
                resource.loaded.set(true);
            }
            Err(e) => {
                if !matches!(e, ConfigError::NotFound(_)) {
                    self.log_error(format!("{}: {e}", resource.path.display()));
                }
                resource.error.set(Some(e));
            }
        }
        self.pop();
        if self.with_plugins {
            self.auto_patch(&resource);
        }
        resource
    }

    fn load(&mut self, path: &Path) -> Result<Slot, ConfigError> {
        let text = read_text(path)?;
        let document = parse_document(&text)?;
        Ok(self.convert(&document, &mut 0))
    }

    /// Builds the tree and records the directives in it (`ConvertFromYaml`). An alias is a second copy here, with
    /// directives of its own.
    fn convert(&mut self, doc: &Document, i: &mut usize) -> Slot {
        let at = *i;
        *i += 1;
        match doc.events.get(at) {
            None | Some(Event::Null) => None,
            Some(Event::Scalar(s)) => Some(Tree::Value(Item::from(&**s))),
            Some(&Event::Alias(target)) => self.convert(doc, &mut target.clone()),
            Some(&Event::Seq(n)) => {
                let list = new_list(Vec::with_capacity(n));
                for index in 0..n {
                    let slot = || Target::ListSlot(list.clone(), index);
                    let node = self.convert_child(doc, i, slot, || format!("@{index}").into());
                    list.borrow_mut().push(node);
                }
                Some(Tree::List(list))
            }
            Some(&Event::Map(n)) => {
                let map = MapNode::default();
                for _ in 0..n {
                    let key = self.interner.key(doc.key(*i));
                    *i += 1;
                    let slot = || Target::MapSlot(map.clone(), key.clone());
                    let node = self.convert_child(doc, i, slot, || key.clone());
                    if !self.parse_directive(&key, &node) {
                        map.borrow_mut().insert(key, node);
                    }
                }
                Some(Tree::Map(map))
            }
        }
    }

    fn convert_child(
        &mut self,
        doc: &Document,
        i: &mut usize,
        slot: impl FnOnce() -> Target,
        key: impl FnOnce() -> Arc<str>,
    ) -> Slot {
        if matches!(doc.events.get(*i), None | Some(Event::Null | Event::Scalar(_))) {
            // Nothing can depend on anything inside a scalar.
            return self.convert(doc, i);
        }
        self.push(slot(), key());
        let node = self.convert(doc, i);
        self.pop();
        node
    }

    fn push(&mut self, target: Target, key: Arc<str>) {
        self.node_stack.push(Rc::new(target));
        self.key_stack.push(key);
    }

    fn pop(&mut self) {
        self.node_stack.pop();
        self.key_stack.pop();
    }

    /// True if the entry was a directive; it then does not become part of the tree.
    fn parse_directive(&mut self, key: &str, node: &Slot) -> bool {
        match key {
            INCLUDE_DIRECTIVE => match node.as_ref().and_then(Tree::value) {
                Some(path) => {
                    let reference = self.create_reference(path);
                    self.add_dependency(Action::Include(reference));
                    true
                }
                None => false,
            },
            PATCH_DIRECTIVE => match node {
                // Stops at the first unusable element, keeping both the patches before it and the entry itself.
                Some(Tree::List(list)) => list.borrow().iter().all(|patch| self.parse_patch(patch)),
                node => self.parse_patch(node),
            },
            _ => false,
        }
    }

    fn parse_patch(&mut self, node: &Slot) -> bool {
        let action = match node {
            Some(Tree::Value(path)) => {
                Action::PatchReference(self.create_reference(path.as_str().unwrap_or_default()))
            }
            Some(Tree::Map(map)) => Action::PatchLiteral(map.clone()),
            _ => return false,
        };
        self.add_dependency(action);
        true
    }

    /// `[file[.yaml]:]path/to/node[?]`
    fn create_reference(&self, qualified_path: &str) -> Reference {
        // Whatever follows the last '?' is ignored.
        let end = qualified_path.rfind('?');
        let separator = qualified_path.find(':');
        let resource = match separator {
            None | Some(0) => self.key_stack.first().map(|key| key.trim_end_matches(':')).unwrap_or_default(),
            Some(i) => &qualified_path[..i],
        };
        let start = separator.map_or(0, |i| i + 1);
        let local_path = match end {
            Some(end) if end >= start => &qualified_path[start..end],
            _ => &qualified_path[start..],
        };
        Reference {
            resource_id: CONFIG.to_resource_id(resource),
            local_path: local_path.to_string(),
            optional: end.is_some(),
        }
    }

    /// Makes the node being read depend on `action`, and its ancestors on the node.
    fn add_dependency(&mut self, action: Action) {
        let Some(target) = self.node_stack.last().cloned() else { return };
        let mut path = self.key_stack.join("/");
        let was_pending =
            insert_by_priority(self.dependencies.entry(path.clone()).or_default(), Dependency { target, action });
        if was_pending {
            return; // and so were its ancestors
        }
        for (target, key) in self.node_stack.iter().zip(&self.key_stack).skip(1).rev() {
            let parent = path[..path.len() - key.len() - 1].to_string();
            let child = Dependency { target: target.clone(), action: Action::PendingChild(path) };
            if insert_by_priority(self.dependencies.entry(parent.clone()).or_default(), child) {
                return;
            }
            path = parent;
        }
    }

    /// Every file that is loaded gets patched by `<id>.custom:/patch`, unless it says itself how to be patched.
    fn auto_patch(&mut self, resource: &Rc<Resource>) {
        if resource.id.ends_with(".custom") {
            return;
        }
        let root = format!("{}:", resource.id);
        if self.dependencies.get(&root).and_then(|d| d.last()).is_some_and(|d| d.action.priority() >= 2) {
            return;
        }
        let id = resource.id.strip_suffix(".schema").unwrap_or(&resource.id);
        let reference =
            Reference { resource_id: format!("{id}.custom"), local_path: "patch".to_string(), optional: true };
        self.push(Target::Root(resource.clone()), root.into());
        self.add_dependency(Action::PatchReference(reference));
        self.pop();
    }

    // ---- linking ----

    fn link(&mut self, resource: &Rc<Resource>) -> bool {
        self.resolve_dependencies(&format!("{}:", resource.id))
            && (!self.with_plugins
                || self.default_config(resource) && self.legacy_preset(resource) && self.build_info(resource))
    }

    fn resolve_dependencies(&mut self, path: &str) -> bool {
        if !self.dependencies.contains_key(path) {
            return true;
        }
        let is_circular = self.resolve_chain.iter().any(|resolving| {
            resolving.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if is_circular {
            self.warnings.push(format!("circular dependencies detected in {path}"));
            return false;
        }
        if self.resolve_chain.len() >= MAX_RESOLVE_DEPTH {
            self.log_error(format!("dependencies are nested too deeply at {path}"));
            return false;
        }
        self.resolve_chain.push(path.to_string());
        while let Some(dependency) = self.dependencies.get(path).and_then(|d| d.first()).cloned() {
            if !self.resolve(&dependency) {
                // The path stays in the chain: librime does not try again.
                return false;
            }
            if let Some(dependencies) = self.dependencies.get_mut(path) {
                dependencies.remove(0);
            }
        }
        self.resolve_chain.pop();
        true
    }

    fn resolve(&mut self, dependency: &Dependency) -> bool {
        let target = &dependency.target;
        match &dependency.action {
            Action::PendingChild(path) => self.resolve_dependencies(path),
            Action::Include(reference) => self.include(target, reference),
            Action::PatchReference(reference) => match self.resolve_reference(reference) {
                None => {
                    if !reference.optional {
                        self.log_error(format!("unresolved dependency: Patch({reference})"));
                    }
                    reference.optional
                }
                Some(Tree::Map(patch)) => self.patch(target, &patch),
                Some(_) => {
                    self.log_error(format!("invalid patch at {reference}"));
                    false
                }
            },
            Action::PatchLiteral(patch) => self.patch(target, patch),
        }
    }

    /// Replaces the node by the one referred to, then merges what the node contained over it.
    fn include(&mut self, target: &Rc<Target>, reference: &Reference) -> bool {
        let Some(included) = self.resolve_reference(reference) else {
            if !reference.optional {
                self.log_error(format!("unresolved dependency: Include({reference})"));
            }
            return reference.optional;
        };
        let overrides = target.get();
        target.set(Some(included));
        if let Some(Tree::Map(overrides)) = overrides
            && !self.merge_tree(target, &overrides)
        {
            self.log_error(format!("failed to merge tree: {reference}"));
            return false;
        }
        true
    }

    /// Applies every entry it can.
    fn patch(&mut self, target: &Rc<Target>, patch: &MapNode) -> bool {
        let mut success = true;
        for (key, value) in entries(patch) {
            if !self.edit_node(target, &key, &value, false) {
                self.log_error(format!("error applying patch to {key}"));
                success = false;
            }
        }
        success
    }

    fn merge_tree(&mut self, target: &Rc<Target>, map: &MapNode) -> bool {
        self.merge_depth += 1;
        let failed = entries(map)
            .into_iter()
            .find(|(key, value)| self.merge_depth > MAX_MERGE_DEPTH || !self.edit_node(target, key, value, true));
        self.merge_depth -= 1;
        if let Some((key, _)) = &failed {
            self.log_error(format!("error merging branch {key}"));
        }
        failed.is_none()
    }

    /// `merge_tree`: `key` is a key, and maps merge by default. Otherwise it is a path, and maps replace.
    fn edit_node(&mut self, head: &Rc<Target>, key: &str, value: &Slot, merge_tree: bool) -> bool {
        let indexed_append = parse_indexed_append(key);
        let has_add_suffix = key.ends_with(ADD_SUFFIX_OPERATOR);
        let appending = key == APPEND_DIRECTIVE || has_add_suffix || indexed_append.is_some();
        let merging = key == MERGE_DIRECTIVE
            || has_add_suffix && indexed_append.is_none()
            || merge_tree && matches!(value, None | Some(Tree::Map(_))) && !key.ends_with(EQU_SUFFIX_OPERATOR);
        let path = strip_operator(key, appending || merging, indexed_append);
        let target = if merge_tree {
            self.child_for_write(head, &path)
        } else if split_path(&path).count() > MAX_PATH_DEPTH {
            None
        } else {
            split_path(&path).try_fold(head.clone(), |node, key| self.child_for_write(&node, key))
        };
        let Some(target) = target else { return false };
        let existing = target.get();
        let Some(existing) = existing.filter(|_| appending || merging) else {
            target.set(value.clone());
            return true;
        };
        let Some(value) = value else { return true };
        if appending {
            let done = match value {
                Tree::Value(text) => self.append_to_string(&target, &existing, text.as_str().unwrap_or_default()),
                Tree::List(list) => self.append_to_list(&target, &existing, list, indexed_append),
                Tree::Map(_) => false,
            };
            if done {
                return true;
            }
        }
        match value {
            Tree::Map(map) if merging => self.merge_tree(&target, map),
            _ => false,
        }
    }

    /// `TypeCheckedCopyOnWrite`
    fn child_for_write(&mut self, parent: &Rc<Target>, key: &str) -> Option<Rc<Target>> {
        // `__append`, `__merge`, "/+" and "/=" on their own edit the current node.
        if key.is_empty() {
            return Some(parent.clone());
        }
        let compatible = match parent.get() {
            None => true,
            Some(Tree::List(_)) => is_list_item_reference(key),
            Some(Tree::Map(_)) => !is_list_item_reference(key),
            Some(Tree::Value(_)) => false,
        };
        if !compatible {
            self.log_error(format!("copy on write failed; incompatible node type: {key}"));
            return None;
        }
        Some(Target::cow(parent, key))
    }

    fn append_to_string(&mut self, target: &Target, existing: &Tree, text: &str) -> bool {
        let Some(existing) = existing.value() else {
            self.log_error("trying to append string to non scalar".to_string());
            return false;
        };
        if existing.len() + text.len() > MAX_TEXT {
            self.log_error("the string gets too long".to_string());
            return false;
        }
        target.set(Some(Tree::Value(Item::from(format!("{existing}{text}")))));
        true
    }

    fn append_to_list(
        &mut self,
        target: &Target,
        existing: &Tree,
        list: &ListNode,
        insert_at: Option<usize>,
    ) -> bool {
        let existing = match existing {
            Tree::List(existing) => existing.clone(),
            // An empty node, usually a map that had nothing but directives in it, turns into a list.
            other if other.is_empty() => target.as_list(),
            _ => {
                self.log_error("trying to append list to incompatible node type".to_string());
                return false;
            }
        };
        if list.borrow().is_empty() {
            return true;
        }
        if existing.borrow().len() + list.borrow().len() > MAX_NODES {
            self.log_error("the list gets too long".to_string());
            return false;
        }
        let mut copy = existing.borrow().to_vec();
        let at = insert_at.unwrap_or(copy.len());
        if at > copy.len() {
            self.log_error(format!("list insert position out of range: {at}"));
            return false;
        }
        copy.splice(at..at, list.borrow().iter().cloned());
        target.set(Some(Tree::List(new_list(copy))));
        true
    }

    fn resolve_reference(&mut self, reference: &Reference) -> Slot {
        let resource = match self.resources.get(&reference.resource_id) {
            Some(resource) => resource.clone(),
            None => {
                let resource = self.compile(&reference.resource_id);
                if !resource.loaded.get() {
                    if !reference.optional {
                        self.log_error(format!("resource could not be loaded: {}", reference.resource_id));
                    }
                    return None;
                }
                resource
            }
        };
        self.resolved_item(&resource, &reference.local_path)
    }

    fn resolved_item(&mut self, resource: &Rc<Resource>, path: &str) -> Slot {
        let mut node_path = format!("{}:", resource.id);
        let mut node = Target::Root(resource.clone());
        if !path.is_empty() && path != "/" {
            for key in split_path(path) {
                let is_blocking = |d: &Rc<Dependency>| d.action.priority() > 0;
                if self.dependencies.get(&node_path).and_then(|d| d.last()).is_some_and(is_blocking)
                    && !self.resolve_dependencies(&node_path)
                {
                    // Goes on with what is there, which is sometimes what is wanted.
                    self.warnings.push(format!("accessing blocking node with unresolved dependencies: {node_path}"));
                }
                node = match node.get() {
                    Some(Tree::List(list)) if is_list_item_reference(key) => {
                        let index = resolve_list_index(list.borrow().len(), key).0 as usize;
                        node_path += &format!("/@{index}");
                        Target::ListSlot(list, index)
                    }
                    Some(Tree::Map(map)) => {
                        node_path = format!("{node_path}/{key}");
                        Target::MapSlot(map, key.into())
                    }
                    _ => {
                        self.warnings.push(format!("inaccessible node: {node_path}/{key}"));
                        return None;
                    }
                };
            }
        }
        if self.resolve_dependencies(&node_path) { node.get() } else { None }
    }

    // ---- plugins ----

    /// Schemas take these sections from default.yaml and may override parts of them.
    fn default_config(&mut self, resource: &Rc<Resource>) -> bool {
        if !resource.id.ends_with(".schema") {
            return true;
        }
        let root = Rc::new(Target::Root(resource.clone()));
        ["menu", "navigator", "selector"].iter().all(|section| {
            let reference =
                Reference { resource_id: "default".to_string(), local_path: (*section).to_string(), optional: true };
            self.include(&Target::cow(&root, section), &reference)
        })
    }

    /// `import_preset: <file>` includes the section of the same name of that file.
    fn legacy_preset(&mut self, resource: &Rc<Resource>) -> bool {
        if !resource.id.ends_with(".schema") {
            return true;
        }
        let root = Rc::new(Target::Root(resource.clone()));
        for section in ["key_binder", "punctuator", "recognizer"] {
            let preset = match traverse(&root.get(), &format!("{section}/import_preset")) {
                None => continue,
                Some(Tree::Value(preset)) => preset.as_str().unwrap_or_default().to_string(),
                Some(_) => return false,
            };
            let target = Target::cow(&root, section);
            let bindings = match target.get() {
                Some(Tree::Map(map)) if section == "key_binder" => map.borrow().get("bindings").cloned().flatten(),
                _ => None,
            };
            if bindings.is_some() {
                // The schema's own bindings are appended to the preset instead of replacing it.
                Target::cow(&target, "bindings/+").set(bindings);
                // That made a copy of the map, which can now be changed in place.
                target.as_map().borrow_mut().insert("bindings".into(), None);
            }
            let reference = Reference { resource_id: preset, local_path: section.to_string(), optional: false };
            if !self.include(&target, &reference) {
                self.log_error(format!("failed to include section {reference}"));
                return false;
            }
        }
        true
    }

    /// Records the sources, so that a later deployment can tell whether the build is up to date.
    fn build_info(&mut self, resource: &Rc<Resource>) -> bool {
        let info = Target::MapSlot(Target::Root(resource.clone()).as_map(), "__build_info".into()).as_map();
        info.borrow_mut().insert("rime_version".into(), Some(Tree::Value(Item::from(RIME_VERSION))));
        let timestamps = Target::MapSlot(info, "timestamps".into()).as_map();
        for source in self.resources.values() {
            let time = if source.loaded.get() { modified_time(&source.path).unwrap_or(0) } else { 0 };
            timestamps.borrow_mut().insert(source.id.as_str().into(), Some(Tree::Value(Item::from(time))));
        }
        true
    }
}

/// Entries as they are now; editing goes on while they are processed.
fn entries(map: &MapNode) -> Vec<(Arc<str>, Slot)> {
    map.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Keeps the order of arrival within a priority. Returns whether there was anything before.
fn insert_by_priority(list: &mut Vec<Rc<Dependency>>, dependency: Dependency) -> bool {
    let was_pending = !list.is_empty();
    let at = list.partition_point(|d| d.action.priority() <= dependency.action.priority());
    list.insert(at, Rc::new(dependency));
    was_pending
}

/// "list/3+" inserts at position 3.
fn parse_indexed_append(key: &str) -> Option<usize> {
    let rest = key.strip_suffix('+')?;
    let path = rest.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &rest[path.len()..];
    if digits.is_empty() || !(path.is_empty() || path.ends_with('/')) {
        return None;
    }
    Some(digits.parse().unwrap_or(usize::MAX))
}

fn strip_operator(key: &str, adding: bool, indexed_append: Option<usize>) -> String {
    if key == APPEND_DIRECTIVE || key == MERGE_DIRECTIVE {
        return String::new();
    }
    if let Some(index) = indexed_append {
        // The number is printed again, so "list/03+" is not recognized as ending in "/3+" and leaves "list/0".
        let suffix = format!("{index}+");
        if let Some(path) = key.strip_suffix(&suffix) {
            return path.strip_suffix('/').unwrap_or(path).to_string();
        }
    }
    // Removes the last occurrence, wherever it is.
    let operator = if adding { ADD_SUFFIX_OPERATOR } else { EQU_SUFFIX_OPERATOR };
    match key.rfind(operator) {
        Some(i) => format!("{}{}", &key[..i], &key[i + operator.len()..]),
        None => key.to_string(),
    }
}
