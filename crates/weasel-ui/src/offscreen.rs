// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Renders a window into memory instead of onto the screen, with the same layout and drawing
//! code. Used by the examples and tests; nothing is shown and no window is created.

use crate::geom::Rect;

use crate::layout::{self, Layout, Screen};
use crate::paint::{self, Reversal, Scene};
use crate::raster::{self, Pixels, Shapes};
use crate::text::TextEngine;
use weasel_ipc::types::{Context, Status, UIStyle};

/// What the window would look like under these circumstances.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub dpi: u32,
    /// Work area of the monitor; only the full-screen layouts look at it.
    pub screen: (i32, i32),
    pub icon_size: i32,
    pub in_server: bool,
    /// Lines in reverse order, as above the caret with `vertical_auto_reverse`.
    pub reversed: bool,
    pub hover: Option<usize>,
}

impl Default for View {
    fn default() -> Self {
        View {
            dpi: 96,
            screen: (1920, 1040),
            icon_size: 32,
            in_server: false,
            reversed: false,
            hover: None,
        }
    }
}

/// Premultiplied 0xAARRGGBB, top row first.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

pub struct Offscreen {
    shapes: Shapes,
    text: TextEngine,
}

impl Default for Offscreen {
    fn default() -> Self {
        Offscreen::new()
    }
}

impl Offscreen {
    pub fn new() -> Self {
        Offscreen { shapes: Shapes::default(), text: TextEngine::new() }
    }

    /// Forgets the font sizes the last full-screen search ended with.
    pub fn forget_fonts(&mut self) {
        self.text.reset();
    }

    fn layout(&mut self, style: &UIStyle, ctx: &Context, status: &Status, view: &View) -> Layout {
        self.text.configure(style, view.dpi);
        let screen = Screen {
            scale: (f64::from(view.dpi) / 96.0) as f32,
            icon: view.icon_size,
            work_area: Rect::new(0, 0, view.screen.0, view.screen.1),
        };
        layout::compute(style, ctx, status, &screen, &mut self.text)
    }

    /// The rectangles of the layout in a fixed order, for comparison with the original:
    /// window size, offsets, mark, content, preedit, auxiliary text, their parts, icon, page
    /// arrows, then line, label, text and comment of every candidate and the corner flags.
    pub fn numbers(
        &mut self,
        style: &UIStyle,
        ctx: &Context,
        status: &Status,
        view: &View,
    ) -> Vec<i32> {
        let l = self.layout(style, ctx, status, view);
        numbers(&l)
    }

    pub fn render(
        &mut self,
        style: &UIStyle,
        ctx: &Context,
        status: &Status,
        view: &View,
    ) -> Picture {
        let layout = self.layout(style, ctx, status, view);
        let scale = (f64::from(view.dpi) / 96.0) as f32;
        let reversal = Reversal::new(&layout, ctx);
        let scene = Scene {
            style,
            ctx,
            status,
            layout: &layout,
            scale,
            icon_size: view.icon_size,
            reversal: (view.reversed && paint::can_reverse(style)).then_some(&reversal),
            hover: view.hover,
            bar_scale: 1.0,
        };
        let (w, h) = (layout.size.cx.clamp(1, 8192), layout.size.cy.clamp(1, 8192));
        let blank = paint::is_blank(style, ctx, status, view.in_server, scale);
        let mut pixels = vec![0; (w * h) as usize];
        let px = Pixels { data: &mut pixels, stride: w as usize, width: w, height: h };
        raster::draw(px, &mut self.shapes, Some(&mut self.text), style, scale, |frame| {
            if !blank {
                scene.paint(frame);
            }
        });
        Picture { width: w as usize, height: h as usize, pixels }
    }
}

/// See `Offscreen::numbers`.
pub(crate) fn numbers(l: &Layout) -> Vec<i32> {
    let mut out = vec![
        l.size.cx, l.size.cy, l.offset_x, l.offset_y, l.mark_width, l.mark_height, l.mark_gap,
    ];
    let mut rect = |r: Rect| out.extend([r.left, r.top, r.right, r.bottom]);
    for r in [
        l.content,
        l.preedit,
        l.aux,
        l.preedit_parts.before,
        l.preedit_parts.hilite,
        l.preedit_parts.after,
        l.aux_parts.before,
        l.aux_parts.hilite,
        l.aux_parts.after,
        l.status_icon,
        l.prev_page,
        l.next_page,
    ] {
        rect(r);
    }
    for c in &l.candidates {
        rect(c.rect);
        rect(c.label);
        rect(c.text);
        rect(c.comment);
    }
    let flags = |r: &layout::RoundInfo| {
        i32::from(r.top_left)
            | i32::from(r.bottom_left) << 1
            | i32::from(r.top_right) << 2
            | i32::from(r.bottom_right) << 3
            | i32::from(r.hemispherical) << 4
    };
    out.push(flags(&l.text_round));
    out.extend(l.candidates.iter().map(|c| flags(&c.round)));
    out
}
