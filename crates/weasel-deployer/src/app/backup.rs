// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Everything that has been learned goes into a folder, or comes back from one. Below that, what is otherwise in "About".
use super::*;

const REPOSITORY: &str = "https://github.com/jonathannzhao/weasel-for-rust";

impl App {
    pub(super) fn backup_page(&mut self, ui: &mut Ui) {
        let t = ui.theme;
        let a = Area::new(PAGE.x, PAGE.y, PAGE.w, PAGE.h - 78.0);
        let busy = self.work.is_busy();
        const NAMES: [Label; 2] = [Label::new("备份", "備份", "Back up"), Label::new("恢复", "恢復", "Restore")];
        for (i, name) in NAMES.into_iter().enumerate() {
            let b = a.column(i, 2, 16.0);
            let touch = ui.touch(id("backup", i), b);
            ui.p.shadow(b, 18.0, 14.0, 3.0 + 3.0 * touch.warm, Color(0x1820_2840));
            ui.p.fill(b, 18.0, t.card.mix(t.soft, touch.warm * 0.7));
            ui.p.stroke(b, 18.0, 1.0, t.line.fade(0.7));
            let (x, y) = (b.x + b.w / 2.0, b.y + b.h / 2.0 - 40.0);
            // the computer and the box, and what goes from one to the other
            let (from, to) = if i == 0 { (x - 96.0, x + 96.0) } else { (x + 96.0, x - 96.0) };
            for (at, icon) in [(x - 96.0, Icon::Monitor), (x + 96.0, Icon::Archive)] {
                ui.p.fill(Area::new(at - 44.0, y - 44.0, 88.0, 88.0), 24.0, t.back.mix(t.accent, 0.08));
                ui.p.icon(icon, at, y, 44.0, t.accent);
            }
            ui.part(Area::new(x - 50.0, y - 10.0, 100.0, 20.0), |ui| ui.after(0.04));
            for k in 0..3 {
                let v = ((ui.now as f32 * (0.35 + 0.5 * touch.warm) + k as f32 / 3.0).fract()).clamp(0.0, 1.0);
                let px = from + (to - from) * (0.27 + 0.46 * v);
                let shine = (v * std::f32::consts::PI).sin();
                ui.p.circle(px, y, 5.0, t.mind.0.mix(t.mind.1, v).fade(shine));
            }
            const ABOUT: [Label; 2] = [
                Label::new("选一个地方，词库、习惯、设置、学过的文章都存过去", "選一個地方，詞庫、習慣、設置、學過的文章都存過去", "Your words, habits, settings and documents go to a folder"),
                Label::new("选以前备份的文件夹。现在的会先留一份，不会丢", "選以前備份的資料夾。現在的會先留一份，不會丟", "From a folder of a backup. What is here now is kept, too"),
            ];
            ui.say(Area::new(b.x + 10.0, b.y + b.h - 96.0, b.w - 20.0, 20.0), ABOUT[i].get(self.lang), Type::new(12.5), Align::Center, t.dim);
            ui.say(Area::new(b.x, b.y + b.h - 134.0, b.w, 30.0), name.get(self.lang), Type::bold(20.0), Align::Center, t.text);
            if touch.clicked && !busy {
                self.work.status.lock().done = None;
                if let Some(folder) = crate::shell::choose_folder(self.window) {
                    self.work.add(if i == 0 { Job::Backup(folder) } else { Job::Restore(folder) });
                }
            }
            // how it went
            let done = self.work.status.lock().done.clone();
            if let Some(done) = done
                && matches!(&done, Ok(p) if p.join("weasel-backup.txt").is_file()) | done.is_err()
                && i == 0
            {
                let line = Area::new(a.x + a.w / 2.0 - 150.0, a.y + a.h - 44.0, 300.0, 32.0);
                let (icon, color) = if done.is_ok() { (Icon::Check, t.good) } else { (Icon::X, t.bad) };
                ui.p.fill(line, 16.0, t.card);
                ui.p.stroke(line, 16.0, 1.5, color);
                ui.p.icon(icon, line.x + 20.0, line.y + 16.0, 17.0, color);
                const BAD: Label = Label::new("这里没有备份", "這裏沒有備份", "There is no backup here");
                let text = match &done {
                    Ok(p) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    Err(e) if e == "not a backup" => BAD.get(self.lang).to_string(),
                    Err(e) => e.clone(),
                };
                ui.p.text(Area::new(line.x + 38.0, line.y, line.w - 48.0, line.h), &text, Type::new(13.0), Align::Left, t.text);
            }
        }
        let row = Area::new(PAGE.x, a.y + a.h + 16.0, PAGE.w, 62.0);
        let folder = self.user_folder().to_string_lossy().into_owned();
        const VERSION: Label = Label::new("版本", "版本", "Version");
        const ISSUES: Label = Label::new("提问题和建议", "提問題和建議", "Questions and ideas");
        const FOLDER: Label = Label::new("打开用户文件夹", "打開用戶資料夾", "Folder of your data");
        const PAGE_HINT: Label = Label::new("在浏览器里打开项目主页", "在瀏覽器裏打開項目主頁", "Opens the page of the project");
        const ISSUES_HINT: Label = Label::new("在浏览器里打开 GitHub 的问题页", "在瀏覽器裏打開 GitHub 的問題頁", "Opens the issues on GitHub");
        const FOLDER_HINT: Label = Label::new("词库、习惯和设置都放在那里", "詞庫、習慣和設置都放在那裏", "Your words, habits and settings are there");
        let items = [
            (Icon::Package, format!("{} {}", VERSION.get(self.lang), env!("CARGO_PKG_VERSION")), REPOSITORY.to_string(), PAGE_HINT),
            (Icon::CircleQuestionMark, ISSUES.get(self.lang).to_string(), format!("{REPOSITORY}/issues"), ISSUES_HINT),
            (Icon::FolderOpen, FOLDER.get(self.lang).to_string(), folder, FOLDER_HINT),
        ];
        for (i, (icon, text, target, about)) in items.into_iter().enumerate() {
            let b = row.column(i, 3, 16.0);
            let touch = ui.touch(id("about", i), b);
            ui.p.fill(b, 14.0, t.card.mix(t.soft, touch.warm));
            ui.p.stroke(b, 14.0, 1.0, t.line.fade(0.7));
            let (x, y) = b.center();
            let w = ui.p.width(&text, Type::new(13.5));
            ui.p.icon(icon, x - w / 2.0 - 6.0, y, 21.0, t.dim.mix(t.accent, touch.warm));
            ui.say(Area::new(x - w / 2.0 + 14.0, b.y, w + 4.0, b.h), &text, Type::new(13.5), Align::Left, t.text);
            ui.hint(b, about.get(self.lang));
            if touch.clicked {
                crate::shell::open(&target);
            }
        }
    }
}
