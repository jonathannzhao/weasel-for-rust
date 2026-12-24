// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compiles every config of a shared data folder with the official rime.dll and with this crate, as delivered and
//! with customizations, and compares the files.

use super::{Official, fresh_dir, project_dir, without_timestamps};
use rime_config::{Config, DataDirs, Item, deploy_config_file, load_deployed};
use std::path::Path;

/// Exercises what users put into their `*.custom.yaml`; applies on top of whatever schemas there are.
const CUSTOM: &[(&str, &str)] = &[
    (
        "default.custom.yaml",
        "patch:\n  schema_list:\n    - schema: luna_pinyin\n    - {schema: stroke}\n  menu/page_size: 9\n  \
         switcher/hotkeys/@next: 'Control+s'\n  'switcher/save_options/+': [extra]\n  \
         ascii_composer/switch_key/Shift_L: noop\n  key_binder/bindings/@before 0: {accept: F1, send: F2, when: always}\n",
    ),
    (
        "weasel.custom.yaml",
        "patch:\n  style/color_scheme: google\n  style/font_face: 'Segoe UI Emoji:30:39, 微軟雅黑'\n  app_options/cmd.exe: null\n  \
         preset_color_schemes/mine: {name: 我的, back_color: 0xffffff, text_color: 0x000000}\n  \"multi\\nline\": \"a\\nb\\n\\nc\"\n",
    ),
    (
        "luna_pinyin.custom.yaml",
        "patch:\n  switches/@0/reset: 1\n  switches/@last/states: [a, b]\n  switches/@next: {name: new, states: [\"x\", 'y']}\n  \
         engine/filters/@before 1: my_filter\n  'speller/algebra/+': ['derive/^([zcs])h/$1/', \"abbrev/^(.).+$/$1/\"]\n  \
         punctuator/import_preset: symbols\n  'recognizer/patterns/+': {punct: '^/([0-9]0?|[a-z]+)$'}\n  \
         'schema/name': \"朙月拼音 \\u2764\"\n  'translator/=': {dictionary: luna_pinyin, prism: other}\n",
    ),
    ("terra_pinyin.custom.yaml", "patch:\n  - key_bindings:/emacs_editing\n  - speller/delimiter: \" '\"\n"),
    (
        "stroke.custom.yaml",
        "__include: default:/menu\npatch:\n  __include: weasel:/style\n  menu/__merge: {page_size: 7}\n",
    ),
    (
        "key_bindings.custom.yaml",
        "patch:\n  emacs_editing/__append: [{when: composing, accept: Control+z, send: Escape}]\n",
    ),
    (
        "bopomofo.custom.yaml",
        "patch: {a: {b: {c: {d: {e: [1, [2, [3, {f: ~}]]]}}}}, g: [], h: {}, i: '', 'j k': null}\n",
    ),
    ("cangjie5.custom.yaml", "this: [is not\n  valid: yaml\n"),
    ("symbols.custom.yaml", "patch:\n  punctuator/symbols/__patch: {'/fh/@0': first}\n"),
];

fn timestamps(config: &Config) -> Vec<(String, Item)> {
    config.get_map("__build_info/timestamps").unwrap().into_iter().collect()
}

fn compare(shared: &Path, ids: &[String], official: &Official, theirs: &Path, ours: &Path, user: &Path) {
    let dirs = DataDirs {
        shared: shared.to_path_buf(),
        user: user.to_path_buf(),
        prebuilt: ours.join("no-prebuilt"),
        staging: ours.to_path_buf(),
    };
    for id in ids {
        let file = format!("{id}.yaml");
        let version_key = if id.ends_with(".schema") { "schema/version" } else { "config_version" };
        assert!(official.deploy_config_file(&file, version_key), "{id}");
        assert!(deploy_config_file(&dirs, &file, version_key), "{id}");
        let a =
            std::fs::read_to_string(theirs.join(&file)).unwrap_or_else(|_| panic!("{id}: official wrote nothing"));
        let b = std::fs::read_to_string(ours.join(&file)).unwrap_or_else(|_| panic!("{id}: we wrote nothing"));
        assert_eq!(without_timestamps(&a), without_timestamps(&b), "{id}");

        let (a, b) = (Config::load(&theirs.join(&file)).unwrap(), load_deployed(&dirs, id).unwrap());
        let (times_a, times_b) = (timestamps(&a), timestamps(&b));
        assert_eq!(times_a.len(), times_b.len(), "{id}");
        for ((file_a, a), (file_b, b)) in times_a.iter().zip(&times_b) {
            assert_eq!(file_a, file_b, "{id}");
            // See `without_timestamps`.
            assert!((0..=1).contains(&(b.as_int().unwrap() - a.as_int().unwrap())), "{id}: time of {file_a}");
        }
    }
}

pub fn compare_shared_data(name: &str) {
    let shared = project_dir().join("testdata").join(name);
    let dir = fresh_dir(&format!("official-build-{name}"));
    let [user, theirs, ours] = ["user", "theirs", "ours"].map(|d| dir.join(d));
    for d in [&user, &theirs, &ours] {
        std::fs::create_dir_all(d).unwrap();
    }
    let Some(official) = Official::load(&shared, &user, &theirs) else {
        eprintln!("skipped: the official rime.dll is not there");
        return;
    };
    let mut ids: Vec<String> = std::fs::read_dir(&shared)
        .unwrap()
        .filter_map(|entry| {
            entry.unwrap().file_name().to_str().and_then(|n| n.strip_suffix(".yaml")).map(str::to_string)
        })
        .filter(|id| !id.ends_with(".dict"))
        .collect();
    ids.sort();
    assert!(ids.iter().filter(|id| id.ends_with(".schema")).count() > 10);
    compare(&shared, &ids, &official, &theirs, &ours, &user);
    println!("{name}: {} files identical", ids.len());

    for (file, text) in CUSTOM {
        std::fs::write(user.join(file), text).unwrap();
    }
    compare(&shared, &ids, &official, &theirs, &ours, &user);
    println!("{name}: {} files identical with customizations", ids.len());
}
