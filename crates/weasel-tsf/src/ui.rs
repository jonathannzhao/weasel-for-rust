// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the text service needs from a candidate window.
use weasel_ipc::{Context, Status, UIStyle};
use windows::Win32::Foundation::{HWND, RECT};

/// What the user did with the mouse. Exactly one field is set, like the four pointers of the
/// original `UICallbackFunc`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiEvent {
    pub select: Option<usize>,
    pub hover: Option<usize>,
    pub next_page: Option<bool>,
    pub scroll_next: Option<bool>,
}

pub trait CandidateUi {
    fn create(&mut self, parent: HWND) -> bool;
    fn destroy(&mut self, full: bool);
    fn show(&mut self);
    fn hide(&mut self);
    fn is_shown(&self) -> bool;
    fn refresh(&mut self);
    fn update_input_position(&mut self, rc: RECT);
    fn update(&mut self, ctx: &Context, status: &Status);
    fn ctx(&self) -> &Context;
    fn style_mut(&mut self) -> &mut UIStyle;
    /// The window had to go above the caret and lists the candidates upside down.
    fn is_reposition(&self) -> bool;
    fn set_callback(&mut self, f: Option<Box<dyn Fn(UiEvent)>>);
    fn hwnd(&self) -> HWND;
}

/// Shows nothing but remembers what it was told, which is all an application needs that
/// draws the candidates itself.
#[derive(Default)]
pub struct NullUi {
    ctx: Context,
    style: UIStyle,
}
impl CandidateUi for NullUi {
    fn create(&mut self, _: HWND) -> bool {
        true
    }
    fn destroy(&mut self, _: bool) {}
    fn show(&mut self) {}
    fn hide(&mut self) {}
    fn is_shown(&self) -> bool {
        false
    }
    fn refresh(&mut self) {}
    fn update_input_position(&mut self, _: RECT) {}
    fn update(&mut self, ctx: &Context, _: &Status) {
        self.ctx = ctx.clone();
    }
    fn ctx(&self) -> &Context {
        &self.ctx
    }
    fn style_mut(&mut self) -> &mut UIStyle {
        &mut self.style
    }
    fn is_reposition(&self) -> bool {
        false
    }
    fn set_callback(&mut self, _: Option<Box<dyn Fn(UiEvent)>>) {}
    fn hwnd(&self) -> HWND {
        HWND::default()
    }
}

#[cfg(feature = "ui")]
impl CandidateUi for weasel_ui::Ui {
    fn create(&mut self, parent: HWND) -> bool {
        self.create(parent, false)
    }
    fn destroy(&mut self, full: bool) {
        self.destroy(full)
    }
    fn show(&mut self) {
        self.show()
    }
    fn hide(&mut self) {
        self.hide()
    }
    fn is_shown(&self) -> bool {
        self.is_shown()
    }
    fn refresh(&mut self) {
        self.refresh()
    }
    fn update_input_position(&mut self, rc: RECT) {
        self.update_input_position(rc)
    }
    fn update(&mut self, ctx: &Context, status: &Status) {
        self.update(ctx, status)
    }
    fn ctx(&self) -> &Context {
        self.ctx()
    }
    fn style_mut(&mut self) -> &mut UIStyle {
        self.style_mut()
    }
    fn is_reposition(&self) -> bool {
        self.is_reposition()
    }
    fn set_callback(&mut self, f: Option<Box<dyn Fn(UiEvent)>>) {
        self.set_callback(f.map(|f| {
            Box::new(move |e: weasel_ui::UiEvent| {
                f(UiEvent { select: e.select, hover: e.hover, next_page: e.next_page, scroll_next: e.scroll_next })
            }) as Box<dyn Fn(weasel_ui::UiEvent)>
        }))
    }
    fn hwnd(&self) -> HWND {
        self.hwnd()
    }
}
