// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Every setting: that it can be read, changed and read again, that it lands in the files of the user as librime expects it,
//! and that nonsense is refused.
mod common;
use common::*;
use rime_config::Config;
use weasel_deployer::control::{Control, Effect, Kind, SETTINGS};

#[test]
fn every_setting_goes_there_and_back() {
    let ctx = our_context("settings");
    for s in SETTINGS {
        let mut c = Control::open(&ctx);
        let before = c.get(s.name).unwrap_or_else(|| panic!("{} cannot be read", s.name));
        let values: Vec<String> = match s.kind {
            Kind::Switch => vec!["off".into(), "on".into()],
            Kind::Number(from, to) => (from..=to).map(|n| n.to_string()).collect(),
            Kind::One(all) => all.iter().map(|a| a.to_string()).collect(),
            Kind::Some(all) => vec![all.join(","), all[1].into(), String::new()],
            Kind::Text if s.name == "look.color" => vec!["teal".into(), "aqua".into(), "ink".into()],
            Kind::Text => vec!["KaiTi".into()],
            Kind::Names => vec!["luna_pinyin,smart_pinyin".into(), "smart_pinyin".into()],
        };
        for v in values.iter().chain([&before]) {
            c.set(s.name, v).unwrap();
            assert_eq!(c.get(s.name).as_ref(), Some(v), "{} at once", s.name);
            assert_eq!(c.waiting, Some(s.effect));
            c.save();
            c = Control::open(&ctx);
            assert_eq!(c.get(s.name).as_ref(), Some(v), "{} from the file", s.name);
        }
        for nonsense in ["\n", "no such thing", "-1", "99"] {
            // a font may have any name
            if (s.name != "look.font" || nonsense == "\n") && !(matches!(s.kind, Kind::Some(_)) && nonsense == "\n") {
                assert!(c.set(s.name, nonsense).is_err(), "{} = {nonsense:?}", s.name);
            }
        }
        assert_eq!(c.waiting, None, "what was refused changes nothing");
    }
    let mut c = Control::open(&ctx);
    assert!(c.get("look.nothing").is_none() && c.set("look.nothing", "on").is_err());
    clean_up(&ctx);
}

#[test]
fn files_have_the_format_of_rime() {
    let ctx = our_context("format");
    std::fs::write(ctx.dirs.user.join("smart_pinyin.custom.yaml"), "patch:\n  \"speller/algebra/+\": [\"derive/^my/own/\"]\n  own/key: 7\n").unwrap();
    let mut c = Control::open(&ctx);
    for (name, value) in [("type.fuzzy", "n-l,in-ing"), ("look.color", "violet"), ("look.theme", "auto"), ("look.count", "7"), ("type.switch", "shift_l")] {
        c.set(name, value).unwrap();
    }
    c.save();
    let read = |f: &str| Config::load(&ctx.dirs.user.join(f)).unwrap().get_map("patch").unwrap();
    let smart = read("smart_pinyin.custom.yaml");
    let rules: Vec<String> = smart.get("speller/algebra/+").unwrap().as_list().unwrap().iter().map(|r| r.as_str().unwrap().into()).collect();
    assert_eq!(rules, ["derive/^my/own/", "derive/^n/l/", "derive/^l/n/", "derive/in$/ing/", "derive/ing$/in/"], "somebody's own rules stay");
    assert_eq!(smart.get("own/key").unwrap().as_int(), Some(7));
    let look = read("weasel.custom.yaml");
    let text = |k: &str| look.get(k).unwrap().as_str().unwrap().to_string();
    assert_eq!((text("style/color_scheme"), text("style/color_scheme_dark")), ("ours_violet_light".into(), "ours_violet_dark".into()));
    let default = read("default.custom.yaml");
    assert_eq!(default.get("menu/page_size").unwrap().as_int(), Some(7));
    assert_eq!(default.get("ascii_composer/switch_key/Shift_R").unwrap().as_str(), Some("noop"));
    clean_up(&ctx);
}

#[test]
fn schemas_that_are_not_there_are_not_in_the_way() {
    let ctx = our_context("missing");
    std::fs::write(ctx.dirs.user.join("default.custom.yaml"), "patch:\n  schema_list: [{schema: smart_pinyin}, {schema: no_such}]\n").unwrap();
    assert_eq!(Control::open(&ctx).get("type.schemas").unwrap(), "smart_pinyin");
    clean_up(&ctx);
}

#[test]
fn looks_differ_from_each_other() {
    let ctx = our_context("looks");
    let mut c = Control::open(&ctx);
    let (day, night) = (c.style(false, &[]), c.style(true, &[]));
    assert_ne!(day.back_color, night.back_color, "it is dark when Windows is");
    assert!(c.style(false, &[("look.layout", "horizontal")]) != day);
    c.set("look.theme", "light").unwrap();
    assert_eq!(c.style(true, &[]).back_color, day.back_color);
    assert_eq!(c.waiting, Some(Effect::Look));
    c.set("look.count", "3").unwrap();
    assert_eq!(c.waiting, Some(Effect::Engine), "the larger one counts");
    assert!(c.other_schemes().len() > 20 && c.other_schemes().iter().all(|s| !s.0.starts_with("ours_")));
    assert!(c.schemas().iter().any(|s| s.0 == "smart_pinyin"));
    clean_up(&ctx);
}
