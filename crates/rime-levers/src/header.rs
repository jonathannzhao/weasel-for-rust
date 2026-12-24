// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! dict/dict_settings.cc and the part of algo/encoder.cc that reads settings.
use rime_config::Item;
use rime_dict::encoder::{EncoderSettings, RuleSource};
use rime_dict::source::DictHeader;

/// Reads the YAML header of a `*.dict.yaml`. Returns it with the offset of the table that follows, or `None` when
/// librime would refuse the file.
pub fn dict_header(text: &str) -> Option<(DictHeader, usize)> {
    let (root, end) = rime_config::parse_header(text).ok()?;
    let version = root.get("version");
    if root.get("name").is_null() || version.is_null() {
        return None;
    }
    let string = |key: &str| root.get(key).as_str().unwrap_or_default().to_string();
    // A list of columns that is not a list has no columns, and an entry that is not a name matches none.
    let columns = Some(root.get("columns")).filter(|c| !c.is_null()).map(|c| {
        c.as_list().unwrap_or_default().iter().map(|l| l.as_str().unwrap_or_default().to_string()).collect()
    });
    let header = DictHeader {
        name: string("name"),
        // The compiler takes an empty version for a missing one, librime does not.
        version: version.as_str().filter(|v| !v.is_empty()).unwrap_or("-").to_string(),
        sort: string("sort"),
        use_preset_vocabulary: root.get("use_preset_vocabulary").as_bool() == Some(true)
            || root.get("vocabulary").is_value(),
        vocabulary: string("vocabulary"),
        max_phrase_length: root.get("max_phrase_length").as_int().unwrap_or(0),
        min_phrase_weight: root.get("min_phrase_weight").as_double().unwrap_or(0.0),
        import_tables: strings(&root.get("import_tables")),
        columns,
        encoder: encoder(&root.get("encoder")),
    };
    Some((header, end))
}

/// The scalars of a list.
pub(crate) fn strings(list: &Item) -> Vec<String> {
    list.as_list().unwrap_or_default().iter().filter_map(|i| i.as_str().map(str::to_string)).collect()
}

fn encoder(settings: &Item) -> Option<EncoderSettings> {
    let rules = settings.get("rules");
    let rules = rules.as_list()?;
    let rule = |r: &Item| -> Option<RuleSource> {
        let range = r.get("length_in_range");
        Some(RuleSource {
            formula: r.get("formula").as_str()?.to_string(),
            length_equal: r.get("length_equal").as_str().map(|_| r.get("length_equal").as_int()),
            length_in_range: range.as_list().map(|l| match l {
                [from, to] => from.as_int().zip(to.as_int()),
                _ => None,
            }),
        })
    };
    Some(EncoderSettings {
        rules: rules.iter().filter_map(rule).collect(),
        exclude_patterns: strings(&settings.get("exclude_patterns")),
        tail_anchor: settings.get("tail_anchor").as_str().unwrap_or_default().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_librime_reads() {
        let (h, end) = dict_header(
            "# c\n---\nname: \"cangjie5\"\nversion: \"1.0\"\nsort: by_weight\nuse_preset_vocabulary: true\n\
             max_phrase_length: 7\nmin_phrase_weight: 100\ncolumns: [text, code, {a: 1}, stem]\nimport_tables:\n  - a\n  \
             - [no]\n  - b\nencoder:\n  exclude_patterns: ['^x.*$']\n  rules:\n    - {length_equal: 2, formula: AaBz}\n    \
             - {length_in_range: [4, 10], formula: Aa}\n    - {length_in_range: [4], formula: Ab}\n    \
             - {length_equal: x, formula: Ac}\n    - {length_equal: 3}\n  tail_anchor: \"'\"\n...  \nrow\t1\n",
        )
        .expect("a good header");
        assert_eq!((h.name.as_str(), h.version.as_str(), h.sort.as_str()), ("cangjie5", "1.0", "by_weight"));
        assert!(h.use_preset_vocabulary);
        assert_eq!((h.vocabulary_name(), h.max_phrase_length, h.min_phrase_weight), ("essay", 7, 100.0));
        assert_eq!(h.columns.as_deref(), Some(&["text", "code", "", "stem"].map(String::from)[..]));
        assert_eq!(h.import_tables, ["a", "b"]);
        let e = h.encoder.expect("rules are a list");
        let lengths: Vec<_> = e.rules.iter().map(|r| (r.length_equal, r.length_in_range)).collect();
        assert_eq!(
            lengths,
            [(Some(Some(2)), None), (None, Some(Some((4, 10)))), (None, Some(None)), (Some(None), None)]
        );
        assert_eq!((e.exclude_patterns, e.tail_anchor), (vec!["^x.*$".to_string()], "'".to_string()));
        let text = "name: a\nversion: \"\"\n...\n";
        assert_eq!(dict_header(text).map(|h| h.1), Some(text.len()));
        assert_eq!(end, dict_header("name: x\nversion: 1").map_or(0, |_| end));
    }

    #[test]
    fn refuses_what_librime_refuses() {
        for bad in ["name: a\n...\n", "version: 1\n...\n", "name: a\nversion:\n...\n", "name: [\n...\n", ""] {
            assert!(dict_header(bad).is_none(), "{bad:?}");
        }
        // `vocabulary` alone turns the preset vocabulary on; a scalar for `columns` means none at all
        let (h, _) = dict_header("name: a\nversion: 1\nvocabulary: words\ncolumns: text\n").expect("a good header");
        assert_eq!((h.use_preset_vocabulary, h.vocabulary_name()), (true, "words"));
        assert_eq!((h.columns, h.encoder), (Some(Vec::new()), None));
    }
}
