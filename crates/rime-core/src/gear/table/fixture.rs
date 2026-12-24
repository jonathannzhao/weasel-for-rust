// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! For tests: engines whose schemas and dictionaries are given as text.
use super::*;
use crate::env::Env;
use crate::session::Session;
use rime_config::DataDirs;
use rime_dict::compile::*;
use rime_dict::encoder::{EncoderSettings, RuleSource};
use rime_dict::source::DictHeader;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

struct Quiet;
impl Sink for Quiet {
    fn commit(&self, _: &str) {}
    fn message(&self, _: &str, _: &str) {}
}
/// An engine without any data, for components that do not look at it.
pub fn bare_engine() -> Rc<Engine> {
    Engine::new_passive(Env::new(DataDirs::default(), |_| {}), Rc::new(Quiet))
}

pub struct Fixture {
    dir: PathBuf,
    pub logs: Rc<RefCell<Vec<String>>>,
    pub env: Rc<Env>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl Fixture {
    /// A user folder of its own, without schemas and dictionaries.
    pub fn empty() -> Fixture {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("wr-table-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("build")).unwrap();
        let logs: Rc<RefCell<Vec<String>>> = Rc::default();
        let env = Self::environment(&dir, &logs);
        Fixture { dir, logs, env }
    }
    fn environment(dir: &std::path::Path, logs: &Rc<RefCell<Vec<String>>>) -> Rc<Env> {
        let logs = logs.clone();
        let dirs = DataDirs { shared: dir.join("shared"), user: dir.into(), prebuilt: dir.join("none"), staging: dir.join("build") };
        Env::new(dirs, move |m| logs.borrow_mut().push(m.into()))
    }
    /// Everything is read from the files again.
    pub fn restart(&mut self) {
        self.env = Self::environment(&self.dir, &self.logs);
    }
    pub fn file(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join(name), text).unwrap();
    }
    /// Compiles rows "text code weight", separated by spaces, one per line; a code of several
    /// syllables is written with underscores. `stems` are rows
    /// "text code stem". `rules` are encoder rules: (length, formula).
    pub fn dict(&self, name: &str, rows: &str, stems: &str, rules: &[(i32, &str)], algebra: &[&str]) {
        let table = |rows: &str| rows.lines().map(|l| l.trim().replace(' ', "\t").replace('_', " ") + "\n").collect::<String>();
        self.file(&format!("{name}.dict.yaml"), &format!("{name}\n...\n{}", table(rows)));
        self.file(&format!("{name}_stem.dict.yaml"), &format!("{name}_stem\n...\n{}", table(stems)));
        let encoder = EncoderSettings {
            rules: rules
                .iter()
                .map(|r| RuleSource { formula: r.1.into(), length_equal: Some(Some(r.0)), length_in_range: None })
                .collect(),
            exclude_patterns: vec!["^z.*$".into()],
            tail_anchor: "'".into(),
        };
        let encoder = (!rules.is_empty()).then_some(encoder);
        let header = |text: &str| {
            let (name, _) = text.split_once("\n...\n")?;
            let is_stem = name.ends_with("_stem");
            let h = DictHeader {
                name: name.into(),
                version: "1".into(),
                sort: "by_weight".into(),
                import_tables: if is_stem { vec![] } else { vec![format!("{name}_stem")] },
                columns: is_stem.then(|| ["text", "code", "stem"].map(String::from).to_vec()),
                encoder: encoder.clone().filter(|_| !is_stem),
                ..Default::default()
            };
            Some((h, name.len() + 5))
        };
        let (dir, build) = (&self.dir, self.dir.join("build"));
        let exists = |p: PathBuf| p.exists().then_some(p);
        let env = CompileEnv {
            source: &|n| exists(dir.join(n)),
            deployed: &|n| exists(build.join(n)),
            target_dir: &build,
            parse_header: &header,
            log: &|m| panic!("{m}"),
        };
        let algebra: Vec<String> = algebra.iter().map(|s| s.to_string()).collect();
        let request = CompileRequest { dict: name, prism: name, packs: &[], algebra: &algebra, force: true };
        compile(&env, &request).unwrap();
    }
    pub fn schema(&self, id: &str, yaml: &str) {
        std::fs::write(self.dir.join(format!("build/{id}.schema.yaml")), yaml).unwrap();
    }
    pub fn default_yaml(&self, yaml: &str) {
        std::fs::write(self.dir.join("build/default.yaml"), yaml).unwrap();
    }
    pub fn session(&self, schema: &str) -> Session {
        let s = Session::new(&self.env, Rc::new(|_, _| {}));
        s.select_schema(schema);
        s
    }
    /// An engine that does not take part in the test beyond holding schema, options and history.
    pub fn engine(&self, schema: &str) -> Rc<Engine> {
        let e = Engine::new_passive(self.env.clone(), Rc::new(Quiet));
        e.apply_schema(self.env.schema(schema));
        e
    }
}

pub fn segment(tag: &str, start: usize, end: usize) -> Segment {
    let mut s = Segment::new(start, end);
    s.tags.insert(crate::sym::Sym::new(tag));
    s
}

/// "type text comment preedit" of every candidate, at most `limit`.
pub fn list(t: Option<BoxTranslation>, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let Some(mut t) = t else { return out };
    while !t.exhausted() && out.len() < limit {
        let c = t.peek().expect("not exhausted");
        out.push([c.ty.get().as_str(), &c.text(), &c.comment(), &c.preedit()].join(" "));
        t.next();
    }
    out
}
