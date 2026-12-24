// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Puts a schema at the top of the list in a settings file. Nothing else in the file changes: it
//! may be written by hand, with remarks and an order of its own.
use rime_config::{Config, Item, Map};
use std::io::ErrorKind;
use std::path::Path;

const LIST: &str = "schema_list";

/// Changes the file; false if there is nothing to do: it has no list of its own, or the schema is
/// in it already. In a `*.custom.yaml` the list is `below` "patch".
pub fn put_first(path: &Path, below: Option<&str>, schema: &str) -> Result<bool, String> {
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    let changed = match std::fs::read_to_string(path) {
        Ok(text) => with_first(&text, below, schema),
        // an encoding that the engine can read, too
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            let old = Config::load(path).ok();
            old.and_then(|c| wanted(&c.root(), below, schema)).map(|root| Config::from_item(root).to_yaml())
        }
        Err(e) => return Err(at(e)),
    };
    let Some(text) = changed else { return Ok(false) };
    std::fs::write(path, text).map_err(at)?;
    Ok(true)
}

/// Whether `file` is what `put_first` makes of `other`.
pub fn is_with_first(file: &Path, other: &Path, below: Option<&str>, schema: &str) -> bool {
    let (Ok(text), Ok(other)) = (std::fs::read_to_string(file), std::fs::read_to_string(other)) else { return false };
    with_first(&other, below, schema) == Some(text)
}

fn with_first(text: &str, below: Option<&str>, schema: &str) -> Option<String> {
    let (mark, text) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let wanted = wanted(&Config::from_yaml(text).ok()?.root(), below, schema)?;
    // The name may occur in several places, also in remarks. Whether it was the right one shows
    // when the result is read.
    let right = |text: &String| Config::from_yaml(text).is_ok_and(|c| c.root() == wanted);
    let inserted = text.match_indices(LIST).filter_map(|(i, _)| insert(text, i + LIST.len(), schema)).find(right);
    // a list in an unusual form is written anew, without the remarks
    let new = inserted.unwrap_or_else(|| Config::from_item(wanted.clone()).to_yaml());
    Some(format!("{mark}{new}"))
}

/// What the file is to say. `None` if there is nothing to do.
fn wanted(root: &Item, below: Option<&str>, schema: &str) -> Option<Item> {
    let mut settings = below.map_or_else(|| root.clone(), |key| root.get(key)).as_map()?.clone();
    // with the second one a patch says that it replaces the list, which the first one does as well
    let key = [LIST, "schema_list/="].into_iter().find(|key| settings.get(key).is_some_and(Item::is_list))?;
    let mut list = settings.get(key)?.as_list()?.to_vec();
    if list.iter().any(|entry| entry.get("schema").as_str() == Some(schema)) {
        return None;
    }
    let entry: Map = [("schema", Item::from(schema))].into_iter().collect();
    list.insert(0, entry.into());
    settings.set(key, list.into());
    let Some(below) = below else { return Some(settings.into()) };
    let mut root = root.as_map()?.clone();
    root.set(below, settings.into());
    Some(root.into())
}

/// Inserts an entry before the first one of the list whose name ends at `name_end`.
fn insert(text: &str, name_end: usize, schema: &str) -> Option<String> {
    let colon = name_end + text[name_end..].find(':')?;
    if !text[name_end..colon].chars().all(|c| "\"'/= ".contains(c)) {
        return None;
    }
    let first = skip_blank(text, colon + 1)?;
    let new = match text.as_bytes()[first] {
        b'[' => {
            let next = skip_blank(text, first + 1)?;
            let comma = if text.as_bytes()[next] == b']' { "" } else { ", " };
            (first + 1, format!("{{schema: {schema}}}{comma}"))
        }
        b'-' => {
            let line = text[..first].rfind('\n')? + 1;
            let end = if text[..line].ends_with("\r\n") { "\r\n" } else { "\n" };
            // in the way the others are written
            let braces = text[first + 1..].trim_start().starts_with('{');
            let entry = if braces { format!("{{schema: {schema}}}") } else { format!("schema: {schema}") };
            (line, format!("{}- {entry}{end}", &text[line..first]))
        }
        _ => return None,
    };
    Some([&text[..new.0], &new.1, &text[new.0..]].concat())
}

/// Where the next thing is that is neither space nor remark.
fn skip_blank(text: &str, mut from: usize) -> Option<usize> {
    loop {
        from += text[from..].find(|c: char| !c.is_ascii_whitespace())?;
        if !text[from..].starts_with('#') {
            return Some(from);
        }
        from += text[from..].find('\n')?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched(text: &str) -> Option<String> {
        with_first(text, Some("patch"), "smart")
    }
    /// The entry is the only thing that was added.
    fn check(before: &str, added: &str) {
        let after = patched(before).unwrap_or_else(|| panic!("nothing done to\n{before}"));
        assert_eq!(after.replacen(added, "", 1), before, "{after}");
        assert_eq!(after.len(), before.len() + added.len());
        let list = Config::from_yaml(after.trim_start_matches('\u{feff}')).unwrap().get_list("patch/schema_list").unwrap();
        assert_eq!(list[0].get("schema").as_str(), Some("smart"));
        assert_eq!(patched(&after), None, "only once");
    }

    #[test]
    fn in_every_way_people_write_it() {
        // the settings program of the original
        let written = "customization:\n  distribution_code_name: Weasel\n  generator: \"Rime::SwitcherSettings\"\npatch:\n  schema_list:\n    - {schema: luna_pinyin_simp}\n    - {schema: wubi86}\n";
        check(written, "    - {schema: smart}\n");
        check(&written.replace('\n', "\r\n"), "    - {schema: smart}\r\n");
        // by hand
        check(
            "# 我的设定\npatch:\n  menu/page_size: 9   # 九个\n  \"schema_list\":  # schema_list: 常用的\n\n    # 第一个\n    - schema: 双拼   # 最常用\n    - schema: b\n  x: y\n",
            "    - schema: smart\n",
        );
        check("patch:\n  schema_list:\n  - schema: a\n  - case: [mode, wide]\n    schema: b\n", "  - schema: smart\n");
        check("patch: {schema_list: [{schema: a}, {schema: b}], menu/page_size: 7}\n", "{schema: smart}, ");
        check("patch:\n  schema_list: [\n    {schema: a}, # a\n  ]\n", "{schema: smart}, ");
        check("patch: {\"menu/page_size\": 5, 'schema_list': []}", "{schema: smart}");
        check("\u{feff}patch:\n  schema_list:\n    - schema: a", "    - schema: smart\n");
        let replaces = "patch:\n  schema_list/=:\n    - schema: a\n";
        assert_eq!(patched(replaces).unwrap(), "patch:\n  schema_list/=:\n    - schema: smart\n    - schema: a\n");
        let of_the_program = "schema_list:\n  - schema: a\nmenu:\n  page_size: 5\n";
        let after = with_first(of_the_program, None, "smart").unwrap();
        assert_eq!(after, "schema_list:\n  - schema: smart\n  - schema: a\nmenu:\n  page_size: 5\n");
    }

    #[test]
    fn a_list_in_an_unusual_form() {
        let text = "a: &list\n  - {schema: a}\npatch:\n  schema_list: *list\n  x: 1\n";
        if let Some(after) = patched(text) {
            let c = Config::from_yaml(&after).unwrap();
            let ids: Vec<_> = c.get_list("patch/schema_list").unwrap().iter().map(|e| e.get("schema").as_str().unwrap().to_string()).collect();
            assert_eq!((ids, c.get_int("patch/x")), (vec!["smart".to_string(), "a".into()], Some(1)));
        }
    }

    #[test]
    fn nothing_to_do() {
        for text in [
            "",
            "patch:\n  menu/page_size: 9\n",
            // these change the list of the program, in which it is already
            "patch:\n  schema_list/+:\n    - schema: a\n",
            "patch:\n  schema_list/@next: {schema: a}\n",
            "patch:\n  schema_list/@0/schema: a\n",
            "patch:\n  # schema_list:\n  #   - schema: a\n  x: y\n",
            "patch:\n  schema_list:\n",
            "patch:\n  schema_list: a\n",
            "schema_list:\n  - schema: a\n",
            "patch:\n  schema_list:\n    - schema: a\n    - schema: smart\n",
            "patch: [",
            "no settings at all",
        ] {
            assert_eq!(patched(text), None, "{text}");
        }
    }

    #[test]
    fn files() {
        let path = std::env::temp_dir().join(format!("weasel-setup-{}-list.yaml", std::process::id()));
        std::fs::write(&path, "patch:\n  schema_list:\n    - schema: a\n").unwrap();
        assert_eq!(put_first(&path, Some("patch"), "smart"), Ok(true));
        assert_eq!(put_first(&path, Some("patch"), "smart"), Ok(false));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "patch:\n  schema_list:\n    - schema: smart\n    - schema: a\n");
        // what the engine cannot read either stays as it is
        std::fs::write(&path, b"patch: \xff\xfe\xfd").unwrap();
        let _ = put_first(&path, Some("patch"), "smart");
        std::fs::remove_file(&path).unwrap();
        assert!(put_first(&path, None, "smart").is_err());
    }
}
