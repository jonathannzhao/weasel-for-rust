// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! What all input sessions share: directories, deployed configuration, dictionaries.
//! Replaces the global registries and object pools of librime (service, component, db_pool).
//! Everything belongs to one thread. After a deployment the owner drops the environment
//! together with all engines and makes a new one.
use crate::engine::Ticket;
use crate::gear::octagram::GramDb;
use crate::gear::script::Chooser;
use crate::schema::Schema;
use crate::sym::Sym;
use rime_config::{Config, DataDirs};
use rime_dict::dictionary::Dictionary;
use rime_dict::prism::Prism;
use rime_dict::script::ScriptLookup;
use rime_dict::table::{ReverseDb, Table};
use rime_dict::user::{DbClass, UserDb, UserDictionary};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use word_choice::LanguageModel;

type Pool<T> = RefCell<HashMap<String, T>>;
/// Opens a language model.
pub type ModelLoader = Box<dyn Fn(&Path) -> Result<Box<dyn LanguageModel>, String>>;

pub struct Env {
    pub dirs: DataDirs,
    logger: Box<dyn Fn(&str)>,
    schemas: Pool<Rc<Schema>>,
    tables: Pool<Rc<Table>>,
    prisms: Pool<Rc<Prism>>,
    dictionaries: Pool<Rc<Dictionary>>,
    reverse: Pool<Rc<ReverseDb>>,
    user_dbs: Pool<Weak<UserDb>>,
    openccs: Pool<Option<Rc<rime_opencc::Opencc>>>,
    grammars: Pool<Rc<GramDb>>,
    user_config: RefCell<Option<Rc<RefCell<Config>>>>,
    model_loader: RefCell<ModelLoader>,
    choosers: Pool<Option<Rc<RefCell<Chooser>>>>,
    lookups: Pool<Weak<ScriptLookup>>,
}

fn pooled<T>(pool: &Pool<Rc<T>>, name: &str, make: impl FnOnce() -> Option<T>) -> Option<Rc<T>> {
    if let Some(x) = pool.borrow().get(name) {
        return Some(x.clone());
    }
    let x = Rc::new(make()?);
    pool.borrow_mut().insert(name.into(), x.clone());
    Some(x)
}

/// Words of other languages that the user has typed, one in each line, and how often. He may change it.
const OWN_WORDS: &str = "english_words.txt";

impl Env {
    pub fn new(dirs: DataDirs, logger: impl Fn(&str) + 'static) -> Rc<Env> {
        Rc::new(Env {
            dirs,
            logger: Box::new(logger),
            schemas: Default::default(),
            tables: Default::default(),
            prisms: Default::default(),
            dictionaries: Default::default(),
            reverse: Default::default(),
            user_dbs: Default::default(),
            openccs: Default::default(),
            grammars: Default::default(),
            user_config: Default::default(),
            model_loader: RefCell::new(Box::new(word_choice::open_model)),
            choosers: Default::default(),
            lookups: Default::default(),
        })
    }
    pub fn log(&self, message: &str) {
        (self.logger)(message);
    }
    /// A compiled file: from the staging directory, else from the prebuilt one.
    pub fn deployed_file(&self, file: &str) -> Option<PathBuf> {
        [&self.dirs.staging, &self.dirs.prebuilt].into_iter().map(|d| d.join(file)).find(|p| p.exists())
    }
    /// A file of the user, else one that came with the program.
    pub fn data_file(&self, file: &str) -> Option<PathBuf> {
        [&self.dirs.user, &self.dirs.shared].into_iter().map(|d| d.join(file)).find(|p| p.exists())
    }
    /// Schema(schema_id): ".default" stands for default.yaml, "x" for x.schema.yaml.
    pub fn schema(&self, id: &str) -> Rc<Schema> {
        if let Some(s) = self.schemas.borrow().get(id) {
            return s.clone();
        }
        let file = id.strip_prefix('.').map_or_else(|| format!("{id}.schema"), str::to_string);
        let s = Rc::new(Schema::new(id, rime_config::load_deployed(&self.dirs, &file)));
        self.schemas.borrow_mut().insert(id.into(), s.clone());
        s
    }
    /// user.yaml, shared by all sessions.
    pub fn user_config(&self) -> Rc<RefCell<Config>> {
        self.user_config
            .borrow_mut()
            .get_or_insert_with(|| Rc::new(RefCell::new(rime_config::open_user(&self.dirs, "user"))))
            .clone()
    }
    /// Writes user.yaml if a switch or the like has been changed.
    pub fn save_user_config(&self) {
        if let Some(c) = &*self.user_config.borrow()
            && c.borrow().modified()
        {
            c.borrow_mut().save();
        }
    }
    fn table(&self, name: &str) -> Option<Rc<Table>> {
        pooled(&self.tables, name, || Table::open(&self.deployed_file(&format!("{name}.table.bin"))?))
    }
    fn prism(&self, name: &str) -> Option<Rc<Prism>> {
        pooled(&self.prisms, name, || Prism::open(&self.deployed_file(&format!("{name}.prism.bin"))?))
    }
    /// The dictionary named in the ticket's part of the schema (`dictionary`, `prism`, `packs`).
    pub fn dictionary(&self, t: &Ticket) -> Option<Rc<Dictionary>> {
        let c = &t.schema.config;
        let Some(name) = c.get_string(&t.path("dictionary")) else {
            self.log(&format!("{}/dictionary not specified in schema '{}'.", t.name_space, t.schema.id));
            return None;
        };
        if name.is_empty() {
            return None; // not requiring a static dictionary
        }
        let prism = c.get_string(&t.path("prism")).unwrap_or_else(|| name.clone());
        let packs: Vec<String> = c
            .get_list(&t.path("packs"))
            .unwrap_or_default()
            .iter()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect();
        // what the user's own texts are full of
        let eager = c.get_string("texts/pack");
        let key = format!("{name}\n{prism}\n{}\n{eager:?}", packs.join("\n"));
        pooled(&self.dictionaries, &key, || {
            let Some(primary) = self.table(&name) else {
                self.log(&format!("Error loading table for dictionary '{name}'."));
                return None;
            };
            let Some(prism) = self.prism(&prism) else {
                self.log(&format!("Error loading prism for dictionary '{name}'."));
                return None;
            };
            let mut tables = vec![primary];
            let mut at = None;
            for (p, table) in packs.iter().filter_map(|p| Some((p, self.table(p)?))) {
                at = at.or((eager.as_ref() == Some(p)).then_some(tables.len()));
                tables.push(table);
            }
            Some(Dictionary { name: name.clone(), tables, prism, eager: at })
        })
    }
    pub fn reverse_db(&self, dict_name: &str) -> Option<Rc<ReverseDb>> {
        pooled(&self.reverse, dict_name, || ReverseDb::open(&self.deployed_file(&format!("{dict_name}.reverse.bin"))?))
    }
    pub fn user_db(&self, name: &str, class: &str) -> Option<Rc<UserDb>> {
        if let Some(db) = self.user_dbs.borrow().get(name).and_then(Weak::upgrade) {
            return Some(db);
        }
        let class = match class {
            "stabledb" | "tabledb" => DbClass::Stable,
            "plain_userdb" => DbClass::PlainUser,
            _ => DbClass::User,
        };
        match UserDb::open(&self.dirs.user, name, class, self.discard_aged_words(), &|m| self.log(&m)) {
            Ok(db) => {
                self.user_dbs.borrow_mut().insert(name.into(), Rc::downgrade(&db));
                Some(db)
            }
            Err(e) => {
                self.log(&format!("user dictionary '{name}': {e}"));
                None
            }
        }
    }
    /// librime 1.18 began to hide words that have not been used for about 90,000 commits, which
    /// also hides imported word lists. We keep them unless `user_dict/discard_aged` in
    /// default.yaml asks for the new behaviour.
    fn discard_aged_words(&self) -> bool {
        self.schema(".default").config.get_bool("user_dict/discard_aged").unwrap_or(false)
    }
    /// UserDictionaryComponent::Create; `dict` is the static dictionary it is attached to.
    pub fn user_dictionary(&self, t: &Ticket, dict: Option<&Rc<Dictionary>>) -> Option<UserDictionary> {
        let c = &t.schema.config;
        if c.get_bool(&t.path("enable_user_dict")) == Some(false) {
            return None;
        }
        let name = match c.get_string(&t.path("user_dict")) {
            Some(n) => n,
            // {dictionary: luna_pinyin.extra} implies {user_dict: luna_pinyin}
            None => language_component(&c.get_string(&t.path("dictionary"))?).to_string(),
        };
        let class = c.get_string(&t.path("db_class")).unwrap_or_else(|| "userdb".into());
        let db = self.user_db(&name, &class)?;
        Some(UserDictionary::new(db, dict.map(|d| &d.tables[0])))
    }
    /// What sessions find out about the dictionaries of a schema: they share it, so that only the
    /// first key of the first one takes time. Each translator keeps this and works with siblings of it.
    pub fn lookup(&self, t: &Ticket, make: impl FnOnce() -> ScriptLookup) -> Rc<ScriptLookup> {
        // schemas stay as long as the environment does
        let key = format!("{:p}/{}", Rc::as_ptr(&t.schema), t.name_space);
        if let Some(l) = self.lookups.borrow().get(&key).and_then(Weak::upgrade) {
            return l;
        }
        let l = Rc::new(make());
        self.lookups.borrow_mut().insert(key, Rc::downgrade(&l));
        l
    }
    /// For tests: other models than those in files. To be called before the first session is made.
    pub fn set_model_loader(&self, f: ModelLoader) {
        *self.model_loader.borrow_mut() = f;
    }
    /// What puts candidates in order by context, if the ticket's part of the schema names a
    /// language model (`choice/model`). Sessions share it: one of them is used at a time.
    pub fn chooser(&self, t: &Ticket, dict: &Dictionary) -> Option<Rc<RefCell<Chooser>>> {
        let file = t.schema.config.get_string(&t.path("choice/model"))?;
        let key = format!("{file}\n{}", dict.name);
        if let Some(c) = self.choosers.borrow().get(&key) {
            return c.clone();
        }
        let made = self.data_file(&file).ok_or_else(|| "file not found".to_string()).and_then(|path| {
            let habits = self.dirs.user.join(format!("{}.habits", language_component(&dict.name)));
            let mut c = Chooser::new(self.model_loader.borrow()(&path)?, dict, &habits);
            if let Some(file) = t.schema.config.get_string(&t.path("choice/words")) {
                match self.data_file(&file).ok_or_else(|| "file not found".to_string()).and_then(|f| std::fs::read_to_string(f).map_err(|e| e.to_string())) {
                    Ok(lines) => c.know(&lines, &self.dirs.user.join(OWN_WORDS)),
                    Err(e) => self.log(&format!("words '{file}': {e}")),
                }
            }
            c.configure(&t.schema.config, &t.path("choice"));
            // put together when the schema was deployed, see `rime_levers::Learned`. What follows what was counted then
            // and is only mapped here; counted now if that file is missing or was made for something else.
            if let Some(pack) = t.schema.config.get_string("texts/pack")
                && let Ok(text) = std::fs::read(self.dirs.staging.join(format!("{pack}.txt")))
            {
                let print = rime_dict::hash::fingerprint(0, &text);
                let counts = self.dirs.staging.join(format!("{pack}.counts"));
                let stored = std::fs::File::open(counts)
                    .ok()
                    .and_then(|f| unsafe { memmap2::Mmap::map(&f) }.ok())
                    .is_some_and(|map| c.study_stored(&String::from_utf8_lossy(&text), print, std::sync::Arc::new(map)));
                if !stored {
                    self.log(&format!("texts '{pack}': counted now, the counts beside the dictionaries do not fit"));
                    c.study(&String::from_utf8_lossy(&text));
                }
            }
            Ok(Rc::new(RefCell::new(c)))
        });
        let made = made.map_err(|e| self.log(&format!("language model '{file}': {e}"))).ok();
        self.choosers.borrow_mut().insert(key, made.clone());
        made
    }
    pub fn choosers(&self) -> Vec<Rc<RefCell<Chooser>>> {
        self.choosers.borrow().values().flatten().cloned().collect()
    }
    /// The statistical language model `<language>.gram` from the user's or the program's directory.
    pub fn gram_db(&self, language: &str) -> Option<Rc<GramDb>> {
        pooled(&self.grammars, language, || {
            let file = format!("{language}.gram");
            let path = self.data_file(&file).unwrap_or_else(|| self.dirs.shared.join(file));
            GramDb::open_and_read(&path).map_err(|e| self.log(&format!("failed to load grammar database: {e}"))).ok()
        })
    }
    /// Loads `opencc/<config>` from the user's or the program's directory.
    pub fn opencc(&self, config: &str) -> Option<Rc<rime_opencc::Opencc>> {
        if let Some(o) = self.openccs.borrow().get(config) {
            return o.clone();
        }
        let path = self.data_file(&format!("opencc/{config}")).or_else(|| Some(PathBuf::from(config)).filter(|p| p.is_absolute()));
        let o = path.and_then(|p| match rime_opencc::Opencc::load(&p) {
            Ok(o) => Some(Rc::new(o)),
            Err(e) => {
                self.log(&format!("opencc config '{config}': {e}"));
                None
            }
        });
        self.openccs.borrow_mut().insert(config.into(), o.clone());
        o
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.save_user_config();
    }
}

/// Language::get_language_component
pub fn language_component(name: &str) -> &str {
    match name.find('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}
pub fn language(name: &str) -> Sym {
    Sym::new(name)
}
