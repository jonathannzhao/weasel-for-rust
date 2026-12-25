// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The menu of the input method, the same one for the button in the taskbar and for the tray icon: four switches that show
//! what is on, three pages of the settings, and three small buttons.
use crate::place::Place;
use crate::server::{MenuState, command};
use weasel_style::{Label, UiLang};
use weasel_ui::kit::*;
use windows::Win32::Foundation::POINT;

/// Room for the shadow around the menu.
const EDGE: f32 = 14.0;
const WIDTH: f32 = 224.0;
const TILE: f32 = 56.0;
const BOTTOM: f32 = 50.0;
const ROW: f32 = 40.0;
const PAD: f32 = 8.0;

const PAGES: [(u32, Icon, Label); 3] = [
    (command::SETTINGS, Icon::Palette, Label::new("设置", "設置", "Settings")),
    (command::LEARN_TEXTS, Icon::FilePlus, Label::new("导入文章", "導入文章", "Add documents")),
    (command::MIND, Icon::Brain, Label::new("AI 选词和统计", "AI 選詞和統計", "AI and numbers")),
];
const BUTTONS: [(u32, Icon, Label); 4] = [
    (command::FORUM, Icon::CircleQuestionMark, Label::new("反馈", "反饋", "Help")),
    (command::USER_CONFIG, Icon::Folder, Label::new("文件夹", "資料夾", "Folder")),
    (command::RESTART, Icon::RotateCcw, Label::new("重启", "重啟", "Restart")),
    (command::QUIT, Icon::Power, Label::new("退出", "退出", "Quit")),
];
/// What the switches are about.
const SWITCHES: [Label; 3] = [Label::new("中英文", "中英文", "Language"), Label::new("简繁体", "簡繁體", "Script"), Label::new("全半角", "全半角", "Width")];

pub struct Menu {
    lang: UiLang,
    dark: bool,
    state: MenuState,
    pub chosen: Option<u32>,
}
impl Menu {
    pub fn new(lang: UiLang, dark: bool, state: MenuState) -> Menu {
        Menu { lang, dark, state, chosen: None }
    }
}
impl Scene for Menu {
    fn theme(&self) -> Theme {
        if self.dark { Theme::DARK } else { Theme::LIGHT }
    }
    fn size(&self) -> (f32, f32) {
        (WIDTH + 2.0 * EDGE, 2.0 * EDGE + PAD + TILE + PAD + ROW * PAGES.len() as f32 + PAD + BOTTOM + PAD - 2.0)
    }
    fn draw(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let t = ui.theme;
        let (w, h) = self.size();
        let all = Area::new(EDGE, EDGE, w - 2.0 * EDGE, h - 2.0 * EDGE);
        let open = ui.ease(id("open", 0), 1.0, 1000.0);
        ui.p.opacity = open;
        ui.p.shadow(all, 12.0, 12.0, 4.0, Color(if t.dark { 0x9000_0000 } else { 0x3820_2840 }));
        ui.p.fill(all, 12.0, t.card);
        ui.p.stroke(all, 12.0, 1.0, t.line);

        let s = self.state;
        let tiles = [
            (["中", "英"][s.ascii_mode as usize], s.ascii_mode, [command::ENABLE_ASCII, command::DISABLE_ASCII]),
            (["简", "繁"][s.traditional as usize], s.traditional, [command::TRADITIONAL, command::SIMPLIFIED]),
            (["半", "全"][s.full_shape as usize], s.full_shape, [command::FULL_SHAPE, command::HALF_SHAPE]),
        ];
        let row = Area::new(all.x + PAD, all.y + PAD, all.w - 2.0 * PAD, TILE);
        for (i, (sign, on, ids)) in tiles.into_iter().enumerate() {
            let a = row.column(i, tiles.len(), 6.0);
            let touch = ui.touch(id("tile", i), a);
            let back = if on { t.accent } else { t.back.mix(t.soft, touch.warm) };
            ui.p.fill(a, 8.0, back);
            ui.say(Area { h: a.h - 16.0, ..a }, sign, Type::bold(18.0), Align::Center, if on { t.on_accent } else { t.text });
            ui.say(Area { y: a.y + a.h - 22.0, h: 16.0, ..a }, SWITCHES[i].get(self.lang), Type::new(11.0), Align::Center, if on { t.on_accent.fade(0.85) } else { t.dim });
            if touch.clicked {
                self.chosen = Some(ids[on as usize]);
            }
        }
        let mut y = row.y + TILE + PAD;
        for (i, (command, icon, name)) in PAGES.iter().enumerate() {
            let a = Area::new(all.x + PAD, y, all.w - 2.0 * PAD, ROW);
            let touch = ui.touch(id("page", i), a);
            ui.p.fill(a.grown(-1.0), 8.0, t.soft.fade(touch.warm));
            let color = if *icon == Icon::Brain { t.mind.0 } else { t.accent };
            ui.p.icon(*icon, a.x + 22.0, a.y + ROW / 2.0, 19.0, color);
            ui.say(Area::new(a.x + 44.0, a.y, a.w - 52.0, a.h), name.get(self.lang), Type::new(14.5), Align::Left, t.text);
            if touch.clicked {
                self.chosen = Some(*command);
            }
            y += ROW;
        }
        ui.p.fill(Area::new(all.x + 14.0, y + PAD / 2.0, all.w - 28.0, 1.0), 0.0, t.line);
        let row = Area::new(all.x + PAD, y + PAD, all.w - 2.0 * PAD, BOTTOM);
        for (i, (command, icon, name)) in BUTTONS.into_iter().enumerate() {
            let a = row.column(i, BUTTONS.len(), 4.0);
            let touch = ui.touch(id("button", i), a);
            ui.p.fill(a, 8.0, t.soft.fade(touch.warm));
            ui.p.icon(icon, a.x + a.w / 2.0, a.y + 17.0, 17.0, t.dim.mix(t.text, touch.warm));
            ui.say(Area { y: a.y + a.h - 21.0, h: 16.0, ..a }, name.get(self.lang), Type::new(11.0), Align::Center, t.dim);
            if touch.clicked {
                self.chosen = Some(command);
            }
        }
        if self.chosen.is_some() || ui.input.keys.contains(&Key::Escape) {
            commands.push(Command::Close);
        }
    }
    fn left(&mut self) -> bool {
        true
    }
}

/// Shows the menu until something is chosen or the user looks elsewhere.
pub fn show(place: &Place, state: MenuState) -> Option<u32> {
    if place.sandbox {
        return None;
    }
    let mut menu = Menu::new(place.lang, place.is_dark_mode(), state);
    let locale = if place.lang == UiLang::Hant { "zh-tw" } else { "zh-cn" };
    // the edge is for the shadow only: the menu itself begins at the mouse
    let at = POINT { x: state.at.0, y: state.at.1 };
    run(&mut menu, Frame::Menu(at), "WeaselRsMenu", "", locale);
    menu.chosen
}
