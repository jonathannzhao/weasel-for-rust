// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of librime's test/config_test.cc.

mod common;

use common::{fresh_dir, test_dirs};
use rime_config::{CONFIG, Config, Item, Map, open_user};

fn config() -> Config {
    Config::load(&test_dirs().resolve_source(&CONFIG, "config_test")).unwrap()
}

#[test]
fn round_trip() {
    let mut dirs = test_dirs();
    dirs.user = fresh_dir("round_trip");
    {
        let mut config = open_user(&dirs, "config_round_trip_test");
        assert!(config.set_string("key", "value"));
        assert!(config.modified());
        assert!(config.save());
        assert!(!config.modified());
        assert!(!config.save(), "nothing left to save");
    }
    let config = open_user(&dirs, "config_round_trip_test");
    assert_eq!(config.get_string("key").as_deref(), Some("value"));
}

#[test]
fn is_null() {
    assert!(!config().is_null("terrans/tank"));
    assert!(config().is_null("protoss/tank"));
}

#[test]
fn get_bool() {
    assert_eq!(config().get_bool("terrans/tank/seiged"), Some(false));
    assert_eq!(config().get_bool("zerg/lurker/burrowed"), Some(true));
    assert_eq!(config().get_bool("zerg/queen"), None);
}

#[test]
fn get_int() {
    assert_eq!(config().get_int("terrans/supply/produced"), Some(28));
    assert_eq!(config().get_int("zerg/zergling/lost"), Some(1234));
}

#[test]
fn get_double() {
    assert_eq!(config().get_double("terrans/math/pi").map(|pi| pi.to_string()).as_deref(), Some("3.1415926"));
    assert_eq!(config().get_double("protoss/battery/energy"), Some(10.111));
}

#[test]
fn get_string() {
    assert_eq!(config().get_string("protoss/residence").as_deref(), Some("Aiur"));
    assert_eq!(config().get_string("zerg/queen").as_deref(), Some("Kerrigan"));
}

#[test]
fn get_list() {
    let list = config().get_list("protoss/air_force").unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(config().list_size("protoss/air_force"), 4);
    assert_eq!(list[0].as_str(), Some("scout"));
    assert_eq!(list[3].as_str(), Some("arbiter"));
}

#[test]
fn get_map() {
    let map = config().get_map("terrans/tank/cost").unwrap();
    assert!(!map.has_key("rime"));
    assert!(map.has_key("time"));
    assert_eq!(map.get("time").and_then(Item::as_str), Some("30 seconds"));
    assert_eq!(map.get("mineral").and_then(Item::as_int), Some(150));
    assert_eq!(map.get("gas").and_then(Item::as_int), Some(100));
}

#[test]
fn write_and_rewrite() {
    let dir = fresh_dir("write_and_rewrite");
    let mut config = Config::new();
    assert!(config.set_item("/", Map::new().into()));
    assert!(config.set_item("greetings", "Greetings, Terrans!".into()));
    assert!(config.set_item("zergs/overmind/greetings", "Zergsss are coming!".into()));
    assert!(config.set_item("zergs/going", true.into()));
    assert!(config.set_item("zergs/statistics/population", 1000000.into()));
    // will not create subkeys over an existing value node
    assert!(!config.set_item("zergs/going/home", "Zergsss are coming!".into()));
    let first = dir.join("config_writer_test.yaml");
    assert!(config.save_to(&first));

    let mut config2 = Config::load(&first).unwrap();
    assert_eq!(config2.get_string("greetings").as_deref(), Some("Greetings, Terrans!"));
    assert_eq!(config2.get_string("zergs/overmind/greetings").as_deref(), Some("Zergsss are coming!"));
    assert_eq!(config2.get_bool("zergs/going"), Some(true));
    assert_eq!(config2.get_int("zergs/statistics/population"), Some(1000000));
    assert_eq!(config2.get_string("zergs/going/home"), None);
    assert!(config2.set_int("zergs/statistics/population", 500000));
    assert!(config2.set_string("protoss/residence", "Aiur"));
    assert!(config2.set_item("zergs/overmind", Item::NULL));
    let second = dir.join("config_rewriter_test.yaml");
    assert!(config2.save_to(&second));

    let config3 = Config::load(&second).unwrap();
    assert_eq!(config3.get_int("zergs/statistics/population"), Some(500000));
    assert_eq!(config3.get_string("protoss/residence").as_deref(), Some("Aiur"));
    // deleted
    assert_eq!(config3.get_string("zergs/overmind/greetings"), None);
    assert_eq!(config3.get_map("zergs/overmind"), None);
}

#[test]
fn operations() {
    let mut config = Config::new();
    let greetings: Item = "Hello!".into();
    config.set_string("str", "STR");
    config.set_bool("nested/bool", true);
    config.set_int("nested/int", 1000000);
    config.set_item("nested/greetings", greetings.clone());
    config.set_item("list/@0", Map::new().into());
    config.set_string("list/@0/abc", "ABC");
    config.set_item("list/@next", Map::new().into());
    config.set_string("list/@1/abc", "ZYX");
    config.set_item("list/@2", config.get_item("nested/greetings"));
    config.set_string("list/@3/abc", "123");
    config.set_item("str", Item::NULL);
    assert!(config.is_null("str"));
    assert_eq!(config.get_bool("nested/bool"), Some(true));
    assert_eq!(config.get_int("nested/int"), Some(1000000));
    assert_eq!(config.get_string("nested/greetings").as_deref(), Some("Hello!"));
    assert_eq!(config.list_size("list"), 4);
    assert_eq!(config.get_string("list/@3/abc").as_deref(), Some("123"));
    assert_eq!(config.get_item("list/@2"), greetings);
    assert!(config.modified());
    let path = fresh_dir("operations").join("rime_configxx_test.yaml");
    assert!(config.save_to(&path));
    let mut config = Config::load(&path).unwrap();
    assert!(config.is_null("str"));
    assert!(!config.modified());
    assert_eq!(config.get_string("nested/greetings").as_deref(), Some("Hello!"));
    config.set_string("list/@next", "orz");
    assert!(config.modified());
}

#[test]
fn list_key_path() {
    let mut config = Config::new();
    // append items
    assert!(config.set_int("list/@next/id", 1));
    assert!(config.set_int("list/@last/value", 100));
    assert!(config.set_int("list/@next/id", 2));
    assert!(config.set_int("list/@last/value", 200));
    assert_eq!(config.list_size("list"), 2);
    assert_eq!(config.get_int("list/@0/value"), Some(100));
    assert_eq!(config.get_int("list/@1/value"), Some(200));
    // insert items
    assert!(config.set_int("list/@before 0/id", 3));
    assert!(config.set_int("list/@0/value", 50));
    assert!(config.set_int("list/@after last/id", 4));
    assert!(config.set_int("list/@last/value", 400));
    assert_eq!(config.list_size("list"), 4);
    assert_eq!(config.get_int("list/@0/value"), Some(50));
    assert_eq!(config.get_int("list/@1/value"), Some(100));
    assert_eq!(config.get_int("list/@2/value"), Some(200));
    assert_eq!(config.get_int("list/@3/value"), Some(400));
    // refer to last item in an empty list
    for (path, id) in [("list/@after last/id", 5), ("list/@before last/id", 6)] {
        config.set_item("list", Vec::new().into());
        assert_eq!(config.list_size("list"), 0);
        assert!(config.set_int(path, id));
        assert_eq!(config.list_size("list"), 1);
        assert_eq!(config.get_int("list/@last/id"), Some(id));
    }
}

#[test]
fn oddities_that_users_can_rely_on() {
    let mut config = Config::from_yaml("list: [{id: 1, value: 2}]\ntext: x\nnothing: ~").unwrap();
    // Inserting below an element copies the element that is there.
    assert!(config.set_int("list/@before 0/id", 9));
    assert_eq!(config.get_int("list/@0/value"), Some(2));
    assert_eq!(config.get_int("list/@1/id"), Some(1));
    // Type tests succeed when there is nothing.
    assert!(config.is_map("missing") && config.is_list("missing") && config.is_value("nothing"));
    assert!(!config.is_map("text"));
    // Slashes: leading ones are ignored, others name an empty key for reading but nothing for writing.
    assert_eq!(config.get_string("//text").as_deref(), Some("x"));
    assert_eq!(config.get_string("text/"), None);
    assert!(config.set_string("text/", "y"));
    assert_eq!(config.get_string("text").as_deref(), Some("y"));
    // A failed write changes nothing.
    let before = config.root();
    assert!(!config.set_int("new/@0/text/@0/a/list/@99999999999", 1));
    assert!(!config.set_int("text/a", 1));
    assert!(!config.set_int("list/a", 1));
    assert_eq!(config.root(), before);
}

#[test]
fn writing_does_not_change_other_owners() {
    let mut config = config();
    let copy = config.clone();
    let tank = config.get_item("terrans/tank");
    assert!(config.set_int("terrans/tank/cost/gas", 1));
    assert_eq!(config.get_int("terrans/tank/cost/gas"), Some(1));
    assert_eq!(copy.get_int("terrans/tank/cost/gas"), Some(100));
    assert_eq!(tank.get("cost").get("gas").as_int(), Some(100));
}

#[test]
fn shareable_between_threads() {
    fn check<T: Send + Sync + Clone + 'static>() {}
    check::<Item>();
    check::<Config>();
}
