// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The two windows of setup: which Chinese to install for, and "please wait". They have the manners of the settings window,
//! and there is one thing to click for somebody who does not care about the rest.
use crate::product::{PROFILES, Profile};
use crate::setup::{Answer, Choice, Chosen, Removed};
use crate::text;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use weasel_style::UiLang;
use weasel_ui::kit::*;
use windows::Win32::Foundation::HWND;

const SIZE: (f32, f32) = (600.0, 430.0);
const TOP: f32 = 176.0;
/// One character for each of `PROFILES`.
const SIGNS: [&str; 5] = ["简", "臺", "港", "澳", "新"];

fn theme() -> Theme {
    if weasel_deployer::context::uses_dark_theme() { Theme::DARK } else { Theme::LIGHT }
}
/// The sign of the program, and a candidate window at work.
fn banner(ui: &mut Ui, a: Area) {
    let t = ui.theme;
    ui.p.fill(a, 0.0, Fill::Slant(t.mind.0, t.mind.1));
    let clip = ui.p.clip(a);
    let white = Color::rgb(0xffffff);
    for (i, (x, y, r)) in [(0.12, 0.9, 60.0), (0.93, 0.1, 84.0), (0.6, 1.1, 40.0)].into_iter().enumerate() {
        let float = (ui.now as f32 * 0.7 + i as f32 * 2.0).sin() * 5.0;
        ui.p.circle(a.x + a.w * x, a.y + a.h * y + float, r, white.fade(0.07));
    }
    ui.p.set_clip(clip);
    let sign = Area::new(a.x + 74.0, a.y + a.h / 2.0 - 42.0, 84.0, 84.0);
    ui.p.shadow(sign, 24.0, 20.0, 6.0, Color(0x4010_1428));
    ui.p.fill(sign, 24.0, white);
    ui.p.text(sign, "毫", Type::bold(46.0), Align::Center, t.mind.0);
    let card = Area::new(a.x + a.w - 262.0, a.y + a.h / 2.0 - 62.0, 176.0, 124.0);
    ui.p.shadow(card, 14.0, 22.0, 8.0, Color(0x5010_1428));
    ui.p.fill(card, 14.0, white);
    let dark = Color::rgb(0x1c1f26);
    ui.p.text(Area::new(card.x + 18.0, card.y + 9.0, 140.0, 22.0), "nihao", Type::new(14.0), Align::Left, t.mind.0);
    let line = |i: usize| Area::new(card.x + 9.0, card.y + 34.0 + 27.0 * i as f32, card.w - 18.0, 27.0);
    ui.p.fill(line(0), 7.0, Fill::Slant(t.mind.0, t.mind.1));
    for (i, word) in ["你好", "拟好", "你"].into_iter().enumerate() {
        let l = line(i);
        let color = if i == 0 { white } else { dark };
        ui.p.text(Area { x: l.x + 9.0, ..l }, &(i + 1).to_string(), Type::new(11.0), Align::Left, color.fade(0.6));
        ui.p.text(Area { x: l.x + 26.0, ..l }, word, Type::new(16.0), Align::Left, color);
    }
    ui.after(0.05);
}

pub struct Welcome<'a> {
    lang: UiLang,
    choice: Choice,
    remove: &'a dyn Fn() -> Removed,
    /// Asks for a folder, starting at the one given.
    pick_folder: &'a dyn Fn(HWND, &str) -> Option<String>,
    chosen: Option<Chosen>,
    window: HWND,
}
impl<'a> Welcome<'a> {
    pub fn new(
        lang: UiLang,
        choice: Choice,
        remove: &'a dyn Fn() -> Removed,
        pick_folder: &'a dyn Fn(HWND, &str) -> Option<String>,
    ) -> Welcome<'a> {
        Welcome { lang, choice, remove, pick_folder, chosen: None, window: HWND::default() }
    }
    pub fn answer(self) -> Answer {
        self.chosen.map_or(Answer::Cancel, Answer::Ok)
    }
}
impl Scene for Welcome<'_> {
    fn theme(&self) -> Theme {
        theme()
    }
    fn size(&self) -> (f32, f32) {
        SIZE
    }
    fn draw(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let t = ui.theme;
        ui.p.fill(Area::new(0.0, 0.0, SIZE.0, SIZE.1), 0.0, t.back);
        banner(ui, Area::new(0.0, 0.0, SIZE.0, TOP));
        let white = Color::rgb(0xffffff);
        let close = Area::new(SIZE.0 - 44.0, 8.0, 36.0, 30.0);
        let touch = ui.touch(id("close", 0), close);
        ui.p.fill(close, 8.0, t.bad.fade(touch.warm));
        let (x, y) = close.center();
        ui.p.icon(Icon::X, x, y, 17.0, white);
        if touch.clicked || ui.input.keys.contains(&Key::Escape) {
            commands.push(Command::Close);
        }

        let row = Area::new(36.0, TOP + 26.0, SIZE.0 - 72.0, 104.0);
        for (i, profile) in PROFILES.iter().enumerate() {
            let a = row.column(i, PROFILES.len(), 12.0);
            let on = self.choice.profile.value == profile.value;
            // the language of what is installed changes only by installing it again
            let fixed = self.choice.modify && !on;
            ui.deaf = self.choice.modify;
            let touch = ui.touch(id("profile", i), a);
            ui.deaf = false;
            let lit = ui.ease(id("lit", i), on as u8 as f32, 18.0);
            ui.p.fill(a, 14.0, t.card.mix(t.soft, lit.max(touch.warm * 0.6)));
            ui.p.stroke(a, 14.0, 1.0, t.line);
            if lit > 0.01 {
                ui.p.stroke(a, 14.0, 2.0, t.accent.fade(lit));
            }
            let fade = if fixed { 0.35 } else { 1.0 };
            ui.p.text(Area { h: 66.0, ..a }, SIGNS[i], Type::new(32.0), Align::Center, t.text.mix(t.accent, lit).fade(fade));
            let name = place(profile, self.lang);
            ui.say(Area::new(a.x, a.y + 66.0, a.w, 22.0), name, Type::new(12.5), Align::Center, t.dim.mix(t.accent, lit).fade(fade));
            if touch.clicked {
                self.choice.profile = profile;
            }
        }

        let bottom = Area::new(36.0, SIZE.1 - 84.0, SIZE.0 - 72.0, 48.0);
        // where the words of the user are kept; most people never touch it
        let folder = Area { w: 48.0, ..bottom };
        let touch = ui.touch(id("folder", 0), folder);
        let custom = !self.choice.user_dir.is_empty();
        ui.p.fill(folder, 14.0, t.card.mix(t.soft, touch.warm));
        ui.p.stroke(folder, 14.0, 1.0, t.line);
        let (x, y) = folder.center();
        ui.p.icon(Icon::Folder, x, y, 21.0, if custom { t.accent } else { t.dim.mix(t.accent, touch.warm) });
        if custom {
            let line = Area::new(folder.x + 60.0, folder.y, 176.0, folder.h);
            let path = Path::new(&self.choice.user_dir);
            let short = path.file_name().map_or(self.choice.user_dir.clone(), |n| n.to_string_lossy().into_owned());
            ui.p.text(line, &short, Type::new(13.5), Align::Left, t.text);
        }
        if touch.clicked
            && let Some(f) = (self.pick_folder)(self.window, &self.choice.user_dir)
        {
            self.choice.user_dir = f;
        }
        let go = Area::new(bottom.x + bottom.w - 220.0, bottom.y, 220.0, bottom.h);
        let touch = ui.touch(id("go", 0), go);
        ui.p.shadow(go, 24.0, 14.0, 5.0, t.accent.fade(0.35 + 0.2 * touch.warm));
        ui.p.fill(go, 24.0, t.accent.mix(white, 0.12 * touch.warm));
        let label = if self.choice.modify { text::DONE_BUTTON } else { text::INSTALL };
        ui.say(go, label.get(self.lang), Type::bold(17.0), Align::Center, t.on_accent);
        if touch.clicked {
            self.chosen = Some(Chosen { profile: self.choice.profile, user_dir: self.choice.user_dir.clone() });
            commands.push(Command::Close);
        }
        if self.choice.can_remove {
            let a = Area::new(go.x - 60.0, bottom.y, 48.0, bottom.h);
            let touch = ui.touch(id("remove", 0), a);
            ui.p.fill(a, 14.0, t.card.mix(t.bad, touch.warm));
            ui.p.stroke(a, 14.0, 1.0, t.line);
            let (x, y) = a.center();
            ui.p.icon(Icon::Trash, x, y, 20.0, t.bad.mix(white, touch.warm));
            if touch.clicked {
                match (self.remove)() {
                    Removed::No => {}
                    Removed::MayInstall => (self.choice.modify, self.choice.can_remove) = (false, false),
                    Removed::Finished => commands.push(Command::Close),
                }
                ui.more();
            }
        }
    }
    fn is_handle(&self, x: f32, y: f32) -> bool {
        y < TOP && !(x > SIZE.0 - 48.0 && y < 44.0)
    }
    fn opened(&mut self, window: HWND) {
        self.window = window;
    }
}
/// The short name of the place.
fn place(profile: &Profile, lang: UiLang) -> &'static str {
    let i = PROFILES.iter().position(|p| p.value == profile.value).unwrap_or(0);
    [["中国大陆", "中國大陸", "China"], ["台湾", "臺灣", "Taiwan"], ["香港", "香港", "Hong Kong"], ["澳门", "澳門", "Macao"], ["新加坡", "新加坡", "Singapore"]][i]
        [match lang {
            UiLang::Hans => 0,
            UiLang::Hant => 1,
            UiLang::English => 2,
        }]
}

/// Asks what is to be done.
pub fn ask(
    lang: UiLang,
    choice: Choice,
    remove: &dyn Fn() -> Removed,
    pick_folder: &dyn Fn(HWND, &str) -> Option<String>,
) -> Answer {
    let mut w = Welcome::new(lang, choice, remove, pick_folder);
    run(&mut w, Frame::Window, "WeaselRsSetup", crate::product::DISPLAY_NAME.get(lang), "zh-cn");
    w.answer()
}

/// "Please wait": something that moves, and what is being done.
pub struct Waiting {
    pub text: String,
    pub over: Arc<AtomicBool>,
}
impl Scene for Waiting {
    fn theme(&self) -> Theme {
        theme()
    }
    fn size(&self) -> (f32, f32) {
        (320.0, 200.0)
    }
    fn draw(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let t = ui.theme;
        ui.p.fill(Area::new(0.0, 0.0, 320.0, 200.0), 0.0, t.back);
        let (x, y) = (160.0, 78.0);
        let sign = Area::new(x - 22.0, y - 22.0, 44.0, 44.0);
        ui.p.fill(sign, 13.0, Fill::Slant(t.mind.0, t.mind.1));
        ui.p.text(sign, "毫", Type::bold(24.0), Align::Center, Color::rgb(0xffffff));
        let turn = ui.now as f32 * 0.9;
        ui.p.ring(x, y, 42.0, 4.0, 0.0, 1.0, t.line);
        ui.p.ring(x, y, 42.0, 4.0, turn, 0.25 + 0.15 * (ui.now as f32 * 1.7).sin(), t.accent);
        ui.say(Area::new(10.0, 142.0, 300.0, 30.0), &self.text, Type::new(14.0), Align::Center, t.dim);
        ui.after(0.03);
        if self.over.load(Ordering::Acquire) {
            commands.push(Command::Close);
        }
    }
    fn is_handle(&self, _: f32, _: f32) -> bool {
        true
    }
    /// Nothing here can be interrupted.
    fn may_close(&self) -> bool {
        self.over.load(Ordering::Acquire)
    }
    fn wait(&self) -> Option<Duration> {
        Some(Duration::from_millis(50))
    }
}
