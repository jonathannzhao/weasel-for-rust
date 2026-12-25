// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Folders to work in, and an engine that only writes down what it is told.
#![allow(dead_code)]
use rime_config::{DataDirs, DistributionInfo};
use std::path::{Path, PathBuf};
use weasel_deployer::context::Context;
use weasel_deployer::levers::Levers;

/// Tests are started in the folder of their crate, by cargo and by hand.
pub fn testdata() -> PathBuf {
    let here = std::env::current_dir().unwrap();
    here.ancestors().map(|d| d.join("testdata")).find(|d| d.join("shared19").is_dir()).expect("testdata")
}
/// A program built together with the test, or lying next to it.
pub fn built(program: &str) -> PathBuf {
    let built = PathBuf::from(program);
    if built.is_file() { built } else { std::env::current_exe().unwrap().with_file_name(built.file_name().unwrap()) }
}

/// A fresh user folder; shared data are the official ones.
pub fn context(name: &str) -> Context {
    let user = std::env::temp_dir().join(format!("weasel-deployer-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&user);
    std::fs::create_dir_all(&user).unwrap();
    let shared = testdata().join("shared19");
    Context {
        dirs: DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user },
        info: DistributionInfo { name: "小狼毫".into(), code_name: "Weasel".into(), version: "0.1.0".into() },
        pipe: format!(r"\\.\pipe\weasel-rs-test-{}-{name}", std::process::id()),
        deployer_mutex: format!("weasel-rs-test-{}-{name}", std::process::id()),
        window: format!("weasel-rs-test-window-{}-{name}", std::process::id()),
        exclusive_mutex: format!("weasel-rs-test-alone-{}-{name}", std::process::id()),
    }
}
/// The same with our own look and our own schema among the shared data, but without dictionaries.
pub fn our_context(name: &str) -> Context {
    let mut ctx = context(name);
    let (old, new) = (ctx.dirs.shared.clone(), ctx.dirs.user.with_extension("shared"));
    std::fs::create_dir_all(&new).unwrap();
    for f in std::fs::read_dir(&old).unwrap().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.ends_with(".yaml") && !name.ends_with(".dict.yaml") {
            std::fs::copy(f.path(), new.join(name)).unwrap();
        }
    }
    for f in ["weasel.yaml", "smart_pinyin.schema.yaml"] {
        std::fs::copy(testdata().with_file_name("schemas").join("smart_pinyin").join(f), new.join(f)).unwrap();
    }
    (ctx.dirs.shared, ctx.dirs.prebuilt) = (new.clone(), new);
    ctx
}
pub fn clean_up(ctx: &Context) {
    std::fs::remove_dir_all(&ctx.dirs.user).unwrap();
    let _ = std::fs::remove_dir_all(ctx.dirs.user.with_extension("shared"));
}

/// The shared data of an installation with one tiny input schema.
pub fn small_shared_data(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    for (file, text) in [
        ("default.yaml", "config_version: '1'\nschema_list:\n  - schema: mini\nmenu: {page_size: 5}\n"),
        ("weasel.yaml", "config_version: '1'\nstyle: {color_scheme: aqua, font_point: 14}\n"),
        (
            "mini.schema.yaml",
            "schema: {schema_id: mini, name: 小, version: '1'}\nengine:\n  \
             segmentors: [abc_segmentor, fallback_segmentor]\n  translators: [script_translator]\n\
             translator: {dictionary: mini}\n",
        ),
        ("mini.dict.yaml", "---\nname: mini\nversion: '1'\nsort: by_weight\n...\n天\ttian\n地\tdi\n天地\ttian di\n"),
    ] {
        std::fs::write(folder.join(file), text).unwrap();
    }
}

/// Records calls. Files are really written.
pub struct FakeLevers {
    pub log: Vec<String>,
    pub sync_dir: PathBuf,
    pub dicts: Vec<String>,
    pub texts: Option<PathBuf>,
    pub fail: bool,
}
impl FakeLevers {
    pub fn new(sync_dir: PathBuf) -> FakeLevers {
        FakeLevers { log: vec![], sync_dir, dicts: vec!["luna_pinyin".into(), "stroke".into()], texts: None, fail: false }
    }
    fn did(&mut self, what: String) -> bool {
        self.log.push(what);
        !self.fail
    }
}
impl Levers for FakeLevers {
    fn installation_update(&mut self) -> bool {
        self.did("installation_update".into())
    }
    fn deploy(&mut self) -> bool {
        self.did("deploy".into())
    }
    fn deploy_config_file(&mut self, file_name: &str, version_key: &str) -> bool {
        self.did(format!("deploy_config_file {file_name} {version_key}"))
    }
    fn sync_user_data(&mut self) -> bool {
        self.did("sync".into())
    }
    fn user_data_sync_dir(&self) -> PathBuf {
        self.sync_dir.clone()
    }
    fn user_dict_list(&mut self) -> Vec<String> {
        self.dicts.clone()
    }
    fn backup_user_dict(&mut self, dict: &str) -> bool {
        let _ = std::fs::write(self.sync_dir.join(format!("{dict}.userdb.txt")), "");
        self.did(format!("backup {dict}"))
    }
    fn restore_user_dict(&mut self, snapshot: &Path) -> bool {
        self.did(format!("restore {}", snapshot.display()))
    }
    fn export_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        let _ = std::fs::write(file, "");
        self.did(format!("export {dict} {}", file.display())).then_some(12)
    }
    fn import_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        self.did(format!("import {dict} {}", file.display())).then_some(34)
    }
    fn texts_folder(&self) -> Option<PathBuf> {
        self.texts.clone()
    }
    fn learn_texts(&mut self) -> Option<rime_levers::Learned> {
        let texts = std::fs::read_dir(self.texts.as_ref()?).map_or(0, |d| d.count());
        self.did(format!("learn {texts}")).then(|| sample_learned(texts))
    }
}

pub fn sample_learned(texts: usize) -> rime_levers::Learned {
    rime_levers::Learned { texts, characters: 5342 * texts, words: 210, terms: 45, examples: vec!["蓝莓压路机".into(), "云朵邮局".into()], ..Default::default() }
}
