// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Operates the real dialogs, and draws each of them in every language into `out/`.
mod common;
use common::*;
use rime_config::Config;
use std::cell::RefCell;
use std::collections::BTreeSet;
use weasel_deployer::dialog::*;
use weasel_deployer::levers::SwitcherSettings;
use weasel_deployer::style_settings::{Fonts, StyleSettings};
use weasel_deployer::{dict_dialog, font_dialog, style_dialog, switcher_dialog, texts_dialog};
use weasel_style::UiLang;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

const HANS: u16 = 0x0804;
const HANT: u16 = 0x0404;
const ENGLISH: u16 = 0x0409;
const LANGUAGES: [(u16, UiLang, &str); 3] =
    [(HANS, UiLang::Hans, "hans"), (HANT, UiLang::Hant, "hant"), (ENGLISH, UiLang::English, "en")];

fn sample_fonts() -> Fonts {
    Fonts {
        face: ["Consolas".into(), "Segoe UI Emoji:30:39, Microsoft YaHei:bold".into(), "SimSun".into()],
        point: [12, 14, 11],
    }
}

/// Look at the results in `out/` after changing a template.
#[test]
#[ignore = "needs windows: Wine has no display here"]
fn pictures() {
    let ctx = context("pictures");
    for (id, lang, name) in LANGUAGES {
        for unscaled in [true, false] {
            let scale = if unscaled { "100" } else { "native" };
            on_hidden_desktop(id, unscaled, || {
                let shell = FakeShell::default();
                let mut schemas = SwitcherSettings::new(&ctx.dirs, &ctx.info);
                schemas.load();
                let schemas = RefCell::new(schemas);
                let dialog = switcher_dialog::SwitcherDialog::new(&schemas, &shell);
                with_hidden(&switcher_dialog::template(lang), &dialog, |dlg| {
                    select_row(dlg, 1);
                    capture(dlg).save(&format!("switcher_{name}_{scale}.png"));
                })
                .unwrap();

                let mut style = StyleSettings::new(&ctx.dirs, &ctx.info);
                style.load();
                let style = RefCell::new(style);
                let dialog = style_dialog::StyleDialog::new(&style, &shell, false);
                with_hidden(&style_dialog::template(lang), &dialog, |dlg| {
                    capture(dlg).save(&format!("style_{name}_{scale}.png"));
                    choose_in_list(dlg, style_dialog::STYLE_LIST, 21);
                    capture(dlg).save(&format!("style_number_{name}_{scale}.png"));
                })
                .unwrap();

                let levers = RefCell::new(FakeLevers::new(ctx.dirs.user.clone()));
                let dialog = dict_dialog::DictDialog::new(&levers, &shell);
                with_hidden(&dict_dialog::template(lang), &dialog, |dlg| {
                    choose_in_list(dlg, dict_dialog::USER_DICT_LIST, 0);
                    capture(dlg).save(&format!("dict_{name}_{scale}.png"));
                })
                .unwrap();

                let dialog = font_dialog::FontDialog::new(sample_fonts());
                with_hidden(&font_dialog::template(lang), &dialog, |dlg| {
                    capture(dlg).save(&format!("font_{name}_{scale}.png"));
                })
                .unwrap();

                let shelf = SampleTexts::new(&ctx.dirs.user.join("texts"));
                std::fs::write(shelf.folder.join("游记.txt"), "蓝莓压路机").unwrap();
                *shell.next_file.borrow_mut() = Some(shelf.folder.join("游记.txt"));
                let dialog = texts_dialog::TextsDialog::new(&shelf, &shell);
                with_hidden(&texts_dialog::template(lang), &dialog, |dlg| {
                    notify(dlg, texts_dialog::ADD, 0);
                    choose_in_list(dlg, texts_dialog::TEXT_LIST, 0);
                    capture(dlg).save(&format!("texts_{name}_{scale}.png"));
                })
                .unwrap();
            });
        }
    }
    clean_up(&ctx);
}

/// Learning is only counted.
struct SampleTexts {
    folder: std::path::PathBuf,
    learned: std::sync::atomic::AtomicUsize,
}
impl SampleTexts {
    fn new(folder: &std::path::Path) -> SampleTexts {
        std::fs::create_dir_all(folder).unwrap();
        SampleTexts { folder: folder.into(), learned: Default::default() }
    }
}
impl texts_dialog::Texts for SampleTexts {
    fn folder(&self) -> &std::path::Path {
        &self.folder
    }
    fn learn(&self) -> Option<rime_levers::Learned> {
        self.learned.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(sample_learned(texts_dialog::names(&self.folder).len()))
    }
}
impl SampleTexts {
    fn times(&self) -> usize {
        self.learned.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Texts are copied, replaced, refused and forgotten.
#[test]
#[ignore = "needs windows: Wine has no display here"]
fn learning_from_texts() {
    use texts_dialog::*;
    let ctx = context("texts");
    let elsewhere = ctx.dirs.user.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let file = |name: &str, bytes: &[u8]| {
        std::fs::write(elsewhere.join(name), bytes).unwrap();
        elsewhere.join(name)
    };
    let shelf = SampleTexts::new(&ctx.dirs.user.join("texts"));
    on_hidden_desktop(HANS, true, || {
        let shell = FakeShell::default();
        let dialog = TextsDialog::new(&shelf, &shell);
        with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            let add = |f: std::path::PathBuf| {
                *shell.next_file.borrow_mut() = Some(f);
                notify(dlg, ADD, 0);
            };
            // nothing chosen, nothing learned
            notify(dlg, ADD, 0);
            assert_eq!(shelf.times(), 0);
            add(file("论文.txt", "蓝莓压路机".as_bytes()));
            assert_eq!((list_text(dlg, TEXT_LIST, 0).as_deref(), shelf.times()), (Some("论文.txt"), 1));
            assert!(get_text(dlg, STATE).starts_with("学好了。1 篇文章，5342 个汉字，记下你常用的词 210 个，词典里没有的术语 45 个，比如蓝莓压路机、云朵邮局。"));
            // a new version of it, and one without the usual ending
            add(file("论文.txt", "云朵邮局".as_bytes()));
            add(file("笔记", "笔记".as_bytes()));
            assert_eq!(names(&shelf.folder), ["笔记.txt", "论文.txt"]);
            assert_eq!(std::fs::read_to_string(shelf.folder.join("论文.txt")).unwrap(), "云朵邮局");
            shell.take_log();
            add(file("报告.docx", b"PK\x03\x04\x00\x00\x00"));
            assert!(shell.take_log()[1].contains("这不是纯文本"));
            assert_eq!(shelf.times(), 3);
            choose_in_list(dlg, TEXT_LIST, 1);
            notify(dlg, FORGET, 0);
            assert_eq!(shell.take_log(), ["recycle 论文.txt"]);
            assert_eq!((names(&shelf.folder).len(), shelf.times()), (1, 4));
        })
        .unwrap();
    });
    clean_up(&ctx);
}

fn choose_in_list(dlg: HWND, id: u16, index: usize) {
    set_list_sel(dlg, id, Some(index));
    notify(dlg, id, LBN_SELCHANGE);
}
fn choose_in_combo(dlg: HWND, id: u16, index: usize) {
    set_combo_sel(dlg, id, Some(index));
    notify(dlg, id, CBN_SELCHANGE);
}
fn select_row(dlg: HWND, row: usize) {
    use windows::Win32::UI::Controls::*;
    let item = LVITEMW { state: LVIS_SELECTED, stateMask: LVIS_SELECTED, ..Default::default() };
    send(dlg, switcher_dialog::SCHEMA_LIST, LVM_SETITEMSTATE, row, &item as *const _ as isize);
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn choosing_schemas() {
    use switcher_dialog::*;
    let ctx = context("schemas");
    std::fs::write(ctx.dirs.user.join("default.custom.yaml"), "patch:\n  \"menu/page_size\": 7\n").unwrap();
    let files = std::fs::read_dir(&ctx.dirs.shared).unwrap().flatten();
    let schemas = files.filter(|f| f.file_name().to_string_lossy().ends_with(".schema.yaml")).count();
    let expected: Vec<String> = on_hidden_desktop(HANS, true, || {
        let shell = FakeShell::default();
        let mut settings = SwitcherSettings::new(&ctx.dirs, &ctx.info);
        assert!(settings.load());
        assert!(settings.is_first_run(), "a file without our signature was never written by us");
        // the shipped list also names schemas that are not shipped
        let selected = settings.ordered().iter().filter(|(_, on)| *on).count();
        assert!(selected > 0 && selected < schemas);
        let ids: Vec<String> = settings.ordered().iter().map(|(s, _)| s.schema_id.clone()).collect();
        assert_eq!(ids.len(), schemas);
        let settings = RefCell::new(settings);

        // closing with OK without a change writes nothing
        let dialog = SwitcherDialog::new(&settings, &shell);
        let (_, end) = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            use windows::Win32::UI::Controls::LVM_GETITEMCOUNT;
            assert_eq!(send(dlg, SCHEMA_LIST, LVM_GETITEMCOUNT, 0, 0) as usize, schemas);
            for row in 0..schemas {
                assert_eq!(row_checked(dlg, row), row < selected, "selected schemas come first");
            }
            assert!(get_text(dlg, HOTKEYS).contains("Control+grave"));
            notify(dlg, OK_BUTTON, 0);
        })
        .unwrap();
        assert_eq!(end, Some(OK_BUTTON));
        assert!(!settings.borrow_mut().save());

        // nothing selected is refused, a new selection is kept in the order shown
        let dialog = SwitcherDialog::new(&settings, &shell);
        let (_, end) = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            select_row(dlg, 1);
            let name = settings.borrow().ordered()[1].0.name.clone();
            assert!(get_text(dlg, SCHEMA_DESCRIPTION).starts_with(&name));
            (0..schemas).for_each(|row| set_row_checked(dlg, row, false));
            notify(dlg, OK_BUTTON, 0);
            assert_eq!(shell.take_log(), ["Warning 小狼毫不是这般用法 至少要选用一项吧。"]);
            set_row_checked(dlg, schemas - 1, true);
            set_row_checked(dlg, 1, true);
            notify(dlg, OK_BUTTON, 0);
        })
        .unwrap();
        assert_eq!(end, Some(OK_BUTTON));
        assert!(settings.borrow_mut().save());
        assert!(!settings.borrow().is_first_run());
        vec![ids[1].clone(), ids[schemas - 1].clone()]
    });
    let saved = Config::load(&ctx.dirs.user.join("default.custom.yaml")).unwrap();
    let patch = saved.get_map("patch").unwrap();
    let list = patch.get("schema_list").unwrap().as_list().unwrap().to_vec();
    let list: Vec<String> = list.iter().map(|i| i.get("schema").as_str().unwrap().to_string()).collect();
    assert_eq!(list, expected);
    assert_eq!(patch.get("menu/page_size").unwrap().as_int(), Some(7), "other customizations stay");
    assert_eq!(saved.get_string("customization/generator").as_deref(), Some("Rime::SwitcherSettings"));
    clean_up(&ctx);
}

fn style_key(key: &str) -> usize {
    weasel_style::STYLE_KEYS.iter().position(|k| k.key == key).unwrap()
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn editing_the_style() {
    use style_dialog::*;
    let ctx = context("style");
    std::fs::write(ctx.dirs.user.join("weasel.custom.yaml"), "").unwrap();
    on_hidden_desktop(HANS, true, || {
        let shell = FakeShell::default();
        let mut settings = StyleSettings::new(&ctx.dirs, &ctx.info);
        assert!(settings.load());
        let schemes = settings.preset_color_schemes();
        let index = |id: &str| schemes.iter().position(|s| s.id == id).unwrap();
        let settings = RefCell::new(settings);
        let dialog = StyleDialog::new(&settings, &shell, false);
        let (_, end) = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            assert_eq!(combo_sel(dlg, COLOR_SCHEME), Some(index("aqua")));
            // another scheme
            choose_in_combo(dlg, COLOR_SCHEME, index("ink"));
            let keys: Vec<String> = (0..22).map(|i| list_text(dlg, COLOR_LIST, i).unwrap()).collect();
            assert!(keys.is_sorted() && keys.contains(&"back_color".to_string()));
            assert!(keys.contains(&"label_color *".to_string()), "undefined colors carry a star");
            let back = keys.iter().position(|k| k == "back_color").unwrap();
            choose_in_list(dlg, COLOR_LIST, back);
            assert_eq!(get_text(dlg, COLOR_VALUE), "0xffffff");

            // a bad color is refused, a good one marks the scheme, taking it back unmarks it
            set_text(dlg, COLOR_VALUE, "0x12345");
            notify(dlg, SET_COLOR, 0);
            assert!(shell.take_log()[0].starts_with("Warning 颜色设置 颜色值格式无效"));
            set_text(dlg, COLOR_VALUE, "0x102030");
            notify(dlg, SET_COLOR, 0);
            let name = |dlg| combo_text(dlg, COLOR_SCHEME, index("ink")).unwrap();
            assert_eq!(name(dlg), "墨池／Ink +");
            assert_eq!(settings.borrow().preview_style().back_color as u32, 0xff102030);
            set_text(dlg, COLOR_VALUE, "");
            notify(dlg, SET_COLOR, 0);
            assert_eq!((name(dlg).as_str(), get_text(dlg, COLOR_VALUE).as_str()), ("墨池／Ink", "0xffffff"));
            set_text(dlg, COLOR_VALUE, "#445566");
            notify(dlg, SET_COLOR, 0);

            // an undefined color gets defined
            let label = keys.iter().position(|k| k == "label_color *").unwrap();
            choose_in_list(dlg, COLOR_LIST, label);
            set_text(dlg, COLOR_VALUE, "0x778899");
            notify(dlg, SET_COLOR, 0);
            assert_eq!(list_text(dlg, COLOR_LIST, label).unwrap(), "label_color");

            // numbers and texts are typed, everything else is chosen
            choose_in_list(dlg, STYLE_LIST, style_key("style/layout/margin_x"));
            assert_eq!(get_text(dlg, STYLE_VALUE_EDIT), "12");
            set_text(dlg, STYLE_VALUE_EDIT, "wide");
            notify(dlg, SET_STYLE, 0);
            assert_eq!(shell.take_log(), ["Warning 样式设置 输入的值无效。"]);
            set_text(dlg, STYLE_VALUE_EDIT, "-20");
            notify(dlg, SET_STYLE, 0);
            choose_in_list(dlg, STYLE_LIST, style_key("style/layout/type"));
            choose_in_combo(dlg, STYLE_VALUE_COMBO, 1);
            choose_in_list(dlg, STYLE_LIST, style_key("style/inline_preedit"));
            assert_eq!(combo_sel(dlg, STYLE_VALUE_COMBO), Some(1), "false");
            choose_in_combo(dlg, STYLE_VALUE_COMBO, 0);
            choose_in_list(dlg, STYLE_LIST, style_key("style/paging_on_scroll"));
            choose_in_combo(dlg, STYLE_VALUE_COMBO, 0);
            choose_in_combo(dlg, STYLE_VALUE_COMBO, 1); // back to what it was: no customization
            choose_in_list(dlg, STYLE_LIST, style_key("style/color_scheme_dark"));
            choose_in_combo(dlg, STYLE_VALUE_COMBO, index("dota_2"));
            assert_eq!(combo_sel(dlg, COLOR_SCHEME), Some(index("ink")), "the light scheme stays");
            // the light scheme can be chosen in either list
            choose_in_list(dlg, STYLE_LIST, style_key("style/color_scheme"));
            choose_in_combo(dlg, STYLE_VALUE_COMBO, index("luna"));
            assert_eq!(combo_sel(dlg, COLOR_SCHEME), Some(index("luna")));
            choose_in_combo(dlg, COLOR_SCHEME, index("ink"));

            let style = settings.borrow().preview_style();
            assert_eq!((style.margin_x, style.inline_preedit), (-20, true));
            assert_eq!(style.layout_type, weasel_ipc::LayoutType::Horizontal);
            notify(dlg, OK_BUTTON, 0);
        })
        .unwrap();
        assert_eq!(end, Some(OK_BUTTON));
        assert!(settings.borrow_mut().save());
    });
    let saved = Config::load(&ctx.dirs.user.join("weasel.custom.yaml")).unwrap();
    let patch = saved.get_map("patch").unwrap();
    let written: Vec<(String, String)> =
        patch.iter().map(|(k, v)| (k.to_string(), v.as_str().unwrap_or("?").to_string())).collect();
    let expected = [
        ("preset_color_schemes/ink/back_color", "#445566"),
        ("preset_color_schemes/ink/label_color", "0x778899"),
        ("style/color_scheme", "ink"),
        ("style/color_scheme_dark", "dota_2"),
        ("style/fullscreen", "false"),
        ("style/inline_preedit", "true"),
        ("style/layout/margin_x", "-20"),
        ("style/layout/type", "horizontal"),
        ("style/text_orientation", ""),
        ("style/vertical_text", "false"),
    ];
    assert_eq!(written, expected.map(|(k, v)| (k.to_string(), v.to_string())));
    assert_eq!(saved.get_string("customization/generator").as_deref(), Some("Weasel::UIStyleSettings"));
    clean_up(&ctx);
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn managing_dictionaries() {
    use dict_dialog::*;
    let ctx = context("dicts");
    on_hidden_desktop(HANS, true, || {
        let shell = FakeShell::default();
        let sync = ctx.dirs.user.join("sync");
        let levers = RefCell::new(FakeLevers::new(sync.clone()));
        let dialog = DictDialog::new(&levers, &shell);
        let enabled = |dlg, id| unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(item(dlg, id)).as_bool()
        };
        with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            assert!(!enabled(dlg, BACKUP) && enabled(dlg, RESTORE) && !enabled(dlg, EXPORT) && !enabled(dlg, IMPORT));
            notify(dlg, EXPORT, 0);
            assert_eq!(shell.take_log(), ["Information :-( 请在左列选择要导出的词典名称。"]);
            choose_in_list(dlg, USER_DICT_LIST, 1);
            assert!(enabled(dlg, BACKUP) && enabled(dlg, EXPORT) && enabled(dlg, IMPORT));

            notify(dlg, BACKUP, 0);
            assert_eq!(shell.take_log(), ["reveal stroke.userdb.txt"]);
            assert!(sync.join("stroke.userdb.txt").exists());

            // file dialog cancelled: nothing happens
            notify(dlg, RESTORE, 0);
            assert_eq!(shell.take_log(), ["open 打开 词典快照 (*.userdb.txt) [] snapshot"]);
            *shell.next_file.borrow_mut() = Some("x.userdb.txt".into());
            notify(dlg, RESTORE, 0);
            assert_eq!(shell.take_log()[1..], ["Information :-) 完成了。"]);

            let table = ctx.dirs.user.join("t.txt");
            *shell.next_file.borrow_mut() = Some(table.clone());
            notify(dlg, EXPORT, 0);
            let log = ["save 另存为 文本文档 (*.txt) [stroke_export.txt] txt", "Information :-) 导出了 12 条记录。", "reveal t.txt"];
            assert_eq!(shell.take_log(), log);
            *shell.next_file.borrow_mut() = Some(table.clone());
            notify(dlg, IMPORT, 0);
            let log = ["open 打开 文本文档 (*.txt) [stroke_export.txt] txt", "Information :-) 导入了 34 条记录。"];
            assert_eq!(shell.take_log(), log);

            levers.borrow_mut().fail = true;
            notify(dlg, BACKUP, 0);
            assert_eq!(shell.take_log(), ["Error :-( 不知哪里出错了，未能完成导出操作。"]);
            // the synchronized drive is gone
            levers.borrow_mut().sync_dir = ctx.dirs.user.join("gone/deeper");
            notify(dlg, BACKUP, 0);
            assert_eq!(shell.take_log(), ["Error :-( 未能完成导出操作。会不会是同步文件夹无法访问？"]);
        })
        .unwrap();
        let calls: Vec<String> = levers.borrow().log.iter().map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(calls, ["backup stroke", "restore x.userdb.txt", "export stroke", "import stroke", "backup stroke"]);
    });
    clean_up(&ctx);
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn editing_fonts() {
    use font_dialog::*;
    let fonts = on_hidden_desktop(ENGLISH, true, || {
        let dialog = FontDialog::new(sample_fonts());
        with_hidden(&template(UiLang::English), &dialog, |dlg| {
            let word = |id| combo_text(dlg, id, combo_sel(dlg, id).unwrap()).unwrap();
            assert_eq!((word(FACE_NAME).as_str(), word(FONT_WEIGHT).as_str(), word(FONT_STYLE).as_str()), ("font_face", "bold", "normal"));
            assert_eq!(word(FONT_POINT), "14");
            choose_in_combo(dlg, FONT_WEIGHT, 7); // light
            assert_eq!(get_text(dlg, FONT_FACE), "Segoe UI Emoji:light:30:39, Microsoft YaHei");
            choose_in_combo(dlg, FONT_WEIGHT, 9); // regular
            assert_eq!(get_text(dlg, FONT_FACE), "Segoe UI Emoji:30:39, Microsoft YaHei");
            choose_in_combo(dlg, FONT_POINT, 20);

            // names are sorted downwards, so the list starts with Chinese ones
            let families = send(dlg, FONT_PICKER, CB_GETCOUNT, 0, 0) as usize;
            assert!(families > 10);
            let arial = (0..families).position(|i| combo_text(dlg, FONT_PICKER, i).as_deref() == Some("Arial"));
            choose_in_combo(dlg, FONT_PICKER, arial.expect("Arial"));
            set_checked(dlg, RANGE_ENABLED, true);
            notify(dlg, RANGE_ENABLED, 0);
            set_text(dlg, RANGE_START, "61");
            set_text(dlg, RANGE_END, "xyz"); // reset at once
            assert_eq!(get_text(dlg, RANGE_END), "10ffff");
            set_text(dlg, RANGE_END, "7a");
            notify(dlg, ADD_FONT, 0);
            assert_eq!(get_text(dlg, FONT_FACE), "Segoe UI Emoji:30:39, Microsoft YaHei, Arial:61:7a");
            assert!(!checked(dlg, RANGE_ENABLED));

            // the label font is edited separately
            choose_in_combo(dlg, FACE_NAME, 0);
            assert_eq!((get_text(dlg, FONT_FACE).as_str(), word(FONT_POINT).as_str()), ("Consolas", "12"));
            choose_in_combo(dlg, FONT_STYLE, 0); // italic
            notify(dlg, OK_BUTTON, 0);
        })
        .unwrap();
        dialog.fonts.into_inner()
    });
    assert_eq!(fonts.face, ["Consolas:italic", "Segoe UI Emoji:30:39,Microsoft YaHei,Arial:61:7a", "SimSun"]);
    assert_eq!(fonts.point, [12, 20, 11]);
}

#[test]
fn every_text_exists_in_every_language() {
    let optional: BTreeSet<&str> = ["DICT_BACKUP_HELP", "DICT_RESTORE_HELP", "DICT_IMPORT_HELP"].into();
    for (name, label) in weasel_deployer::text::ALL {
        if !optional.contains(name) {
            assert!(!label.hans.is_empty() && !label.hant.is_empty() && !label.en.is_empty(), "{name}");
        }
    }
}

/// The windows this dialog owns: position and size.
fn owned_windows(dlg: HWND) -> Vec<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::System::StationsAndDesktops::{EnumDesktopWindows, GetThreadDesktop};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    struct Search(HWND, Vec<(i32, i32, i32, i32)>);
    unsafe extern "system" fn check(window: HWND, search: LPARAM) -> windows::core::BOOL {
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            if GetWindow(window, GW_OWNER).is_ok_and(|o| o == search.0) && IsWindowVisible(window).as_bool() {
                let mut rc = RECT::default();
                GetWindowRect(window, &mut rc).unwrap();
                search.1.push((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top));
            }
        }
        true.into()
    }
    let mut search = Search(dlg, Vec::new());
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId()).unwrap();
        let _ = EnumDesktopWindows(Some(desktop), Some(check), LPARAM(&mut search as *mut _ as isize));
    }
    search.1
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn live_preview() {
    use style_dialog::*;
    let ctx = context("preview");
    on_hidden_desktop(HANS, false, || {
        let shell = FakeShell::default();
        let mut settings = StyleSettings::new(&ctx.dirs, &ctx.info);
        settings.load();
        let index = |id: &str| settings.preset_color_schemes().iter().position(|s| s.id == id).unwrap();
        let ink = index("ink");
        let settings = RefCell::new(settings);
        let dialog = StyleDialog::new(&settings, &shell, true);
        let dlg = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            let windows = owned_windows(dlg);
            assert_eq!(windows.len(), 1, "one candidate window next to the dialog");
            let (_, _, width, height) = windows[0];
            assert!(width > 50 && height > width / 2, "vertical: {width} x {height}");

            choose_in_combo(dlg, COLOR_SCHEME, ink);
            choose_in_list(dlg, STYLE_LIST, style_key("style/layout/type"));
            choose_in_combo(dlg, STYLE_VALUE_COMBO, 1);
            let wide = owned_windows(dlg)[0];
            // the size of a window only takes certain steps
            assert!(wide.2 > width && wide.3 <= height, "horizontal: {wide:?} after {width} x {height}");

            // it follows the dialog
            unsafe { SetWindowPos(dlg, None, -31000, -31900, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
            let moved = owned_windows(dlg)[0];
            assert_eq!((moved.0 - wide.0, moved.1 - wide.1), (1000, 100));

            // a font without size hides labels and comments, a huge margin is no problem
            choose_in_list(dlg, STYLE_LIST, style_key("style/layout/margin_x"));
            set_text(dlg, STYLE_VALUE_EDIT, "2000000000");
            notify(dlg, SET_STYLE, 0);
            set_text(dlg, STYLE_VALUE_EDIT, "-5");
            notify(dlg, SET_STYLE, 0);
            dlg
        })
        .unwrap()
        .0;
        assert!(!unsafe { IsWindow(Some(dlg)) }.as_bool());
        assert!(owned_windows(dlg).is_empty(), "gone with its dialog");

        // the same content, drawn into a picture to look at
        let mut offscreen = weasel_ui::offscreen::Offscreen::new();
        for (scheme, layout) in [("aqua", "vertical"), ("ink", "horizontal"), ("luna", "vertical_text")] {
            let mut s = StyleSettings::new(&ctx.dirs, &ctx.info);
            s.load();
            s.select_color_scheme(scheme);
            let info = weasel_style::STYLE_KEYS.iter().find(|k| k.key == "style/layout/type").unwrap();
            assert!(s.set_style_value(info, layout));
            let (context, status) = sample_input();
            let view = weasel_ui::offscreen::View { dpi: 144, ..Default::default() };
            let picture = offscreen.render(&s.preview_style(), &context, &status, &view);
            let over_white = |p: u32, shift: u32| ((p >> shift & 0xff) + (255 - (p >> 24))).min(255) as u8;
            let bgr = picture.pixels.iter().flat_map(|&p| [0, 8, 16].map(|s| over_white(p, s))).collect();
            let image = Image { width: picture.width as i32, height: picture.height as i32, bgr };
            image.save(&format!("preview_{scheme}_{layout}.png"));
        }
    });
    clean_up(&ctx);
}
