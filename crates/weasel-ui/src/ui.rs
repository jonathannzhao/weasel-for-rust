// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Public face of the candidate window, the counterpart of `weasel::UI`.

use crate::panel::{Callback, Panel};
use std::rc::Rc;
use weasel_ipc::types::{Context, Status, UIStyle};
use windows::Win32::Foundation::{HWND, RECT};

/// What the user did in the window. Exactly one field is set, as with the four pointers of
/// the original `UICallbackFunc`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiEvent {
    /// Index on the current page of the candidate that was clicked.
    pub select: Option<usize>,
    /// Index on the current page of the candidate the pointer moved onto or pressed.
    pub hover: Option<usize>,
    /// Page arrows: `Some(true)` = next page, `Some(false)` = previous page.
    pub next_page: Option<bool>,
    /// Mouse wheel: `Some(true)` = scrolled down.
    pub scroll_next: Option<bool>,
}

/// One candidate window. Create one per UI thread; it is neither `Send` nor `Sync`.
///
/// Changes made through `status_mut` and `style_mut` become visible with the next `refresh`
/// or effective `update`, as in the original.
pub struct Ui {
    in_server: bool,
    ctx: Context,
    status: Status,
    style: UIStyle,
    callback: Option<Callback>,
    panel: Option<Rc<Panel>>,
}

impl Ui {
    /// `in_server`: this is the window for notifications, which shows tips even where the
    /// candidate window is switched off.
    pub fn new(in_server: bool) -> Ui {
        Ui {
            in_server,
            ctx: Context::default(),
            status: Status::default(),
            style: UIStyle::default(),
            callback: None,
            panel: None,
        }
    }

    /// Creates the hidden window; `parent` becomes its owner and may be null. True if there
    /// is a window afterwards. In preview mode the window sits above the parent, can be
    /// dragged and does not float over other programs.
    pub fn create(&mut self, parent: HWND, preview_mode: bool) -> bool {
        let panel = match &self.panel {
            Some(panel) => {
                panel.set_preview(preview_mode);
                panel
            }
            None => {
                let panel = Panel::new(self.in_server);
                panel.set_callback(self.callback.clone());
                self.panel.insert(panel)
            }
        };
        panel.create(parent, preview_mode)
    }

    /// Destroys the window. With `full` everything else goes as well, which is what has to
    /// happen before the thread or the program ends. Without, fonts, texts and a hidden window
    /// are kept for the next `create`, which then takes next to no time.
    pub fn destroy(&mut self, full: bool) {
        if !full {
            if let Some(panel) = &self.panel {
                panel.retire_window();
            }
        } else if let Some(panel) = self.panel.take() {
            panel.destroy_window();
            panel.release();
        }
    }

    pub fn show(&mut self) {
        if let Some(panel) = &self.panel {
            panel.show();
        }
    }

    pub fn hide(&mut self) {
        if let Some(panel) = &self.panel {
            panel.hide();
        }
    }

    /// Shows the window and hides it again by itself. Needs a message loop.
    pub fn show_with_timeout(&mut self, ms: u32) {
        if let Some(panel) = &self.panel {
            panel.show_with_timeout(ms);
        }
    }

    pub fn is_counting_down(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.is_counting_down())
    }

    pub fn is_shown(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.is_visible())
    }

    /// Applies context, status and style as they are now.
    pub fn refresh(&mut self) {
        if let Some(panel) = &self.panel {
            panel.refresh(&self.ctx, &self.status, &self.style);
        }
    }

    /// The parent of a preview window has moved.
    pub fn reposition_preview(&mut self) {
        if let Some(panel) = &self.panel {
            panel.reposition_preview();
        }
    }

    /// `rc` is the caret in screen coordinates as the calling thread sees them.
    pub fn update_input_position(&mut self, rc: RECT) {
        if let Some(panel) = &self.panel {
            panel.move_to(rc);
        }
    }

    /// Shows new content. Returns at once when nothing has changed.
    pub fn update(&mut self, ctx: &Context, status: &Status) {
        let limit = usize::try_from(self.style.candidate_abbreviate_length).unwrap_or(0);
        let long = |ctx: &Context| {
            limit > 0 && ctx.cinfo.candies.iter().any(|c| c.str.len() > limit)
        };
        let same_status = *status == self.status;
        if long(ctx) {
            let mut ctx = ctx.clone();
            abbreviate(&mut ctx, limit);
            if same_status && ctx == self.ctx {
                return;
            }
            self.ctx = ctx;
        } else {
            if same_status && *ctx == self.ctx {
                return;
            }
            self.ctx = ctx.clone();
        }
        if !same_status {
            self.status = status.clone();
        }
        self.refresh();
    }

    pub fn ctx(&self) -> &Context {
        &self.ctx
    }
    /// For `ITfCandidateListUIElementBehavior::SetSelection`, which moves the highlight
    /// without asking the server.
    pub fn ctx_mut(&mut self) -> &mut Context {
        &mut self.ctx
    }
    pub fn status(&self) -> &Status {
        &self.status
    }
    pub fn status_mut(&mut self) -> &mut Status {
        &mut self.status
    }
    pub fn style(&self) -> &UIStyle {
        &self.style
    }
    pub fn style_mut(&mut self) -> &mut UIStyle {
        &mut self.style
    }

    /// The window is above the caret and shows its lines in reverse order
    /// (`vertical_auto_reverse`), so "up" and "down" are swapped for the user.
    pub fn is_reposition(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.is_reversed())
    }

    /// The callback may do anything, including destroying this window, but it runs inside the
    /// message loop: it must not assume that the owner of the `Ui` is free to be borrowed.
    pub fn set_callback(&mut self, f: Option<Box<dyn Fn(UiEvent)>>) {
        self.callback = f.map(Callback::from);
        if let Some(panel) = &self.panel {
            panel.set_callback(self.callback.clone());
        }
    }

    /// Null while there is no window.
    pub fn hwnd(&self) -> HWND {
        self.panel.as_ref().and_then(|p| p.hwnd()).unwrap_or_default()
    }

    /// Moves the real window aside without telling the layout. For tests, which must not
    /// disturb whoever works at the machine.
    #[doc(hidden)]
    pub fn set_test_shift(&mut self, dx: i32, dy: i32) {
        if let Some(panel) = &self.panel {
            panel.set_shift(dx, dy);
        }
    }

    /// Number of pictures Windows has accepted for this window, and the rectangles in the last
    /// one in the order of `offscreen::numbers`. For tests.
    #[doc(hidden)]
    pub fn test_facts(&self) -> (u64, Vec<i32>) {
        self.panel.as_ref().map(|p| p.facts()).unwrap_or_default()
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.destroy(true);
    }
}

/// Keeps the beginning and the last character of long candidates. The limit counts UTF-16
/// units like the original, so a character outside the basic plane can be cut in half.
fn abbreviate(ctx: &mut Context, limit: usize) {
    for c in &mut ctx.cinfo.candies {
        if c.str.len() > limit
            && let Some(&last) = c.str.last()
        {
            c.str.truncate(limit - 1);
            c.str.extend("...".encode_utf16());
            c.str.push(last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weasel_ipc::types::{Text, from_w, w};

    #[test]
    fn long_candidates_are_shortened() {
        let mut ui = Ui::new(false);
        ui.style_mut().candidate_abbreviate_length = 4;
        let mut ctx = Context::default();
        ctx.cinfo.candies = ["一二三四", "一二三四五", "abcdefgh"].map(|s| Text::new(w(s))).into();
        ui.update(&ctx, &Status::default());
        let shown: Vec<String> = ui.ctx().cinfo.candies.iter().map(|c| from_w(&c.str)).collect();
        assert_eq!(shown, ["一二三四", "一二三...五", "abc...h"]);
    }

    #[test]
    fn everything_is_harmless_without_a_window() {
        let mut ui = Ui::new(true);
        ui.show();
        ui.hide();
        ui.refresh();
        ui.update_input_position(RECT::default());
        ui.show_with_timeout(10);
        ui.reposition_preview();
        assert!(!ui.is_shown() && !ui.is_counting_down() && !ui.is_reposition());
        assert!(ui.hwnd().is_invalid());
        ui.destroy(false);
        ui.destroy(true);
    }
}
