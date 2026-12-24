// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What is drawn, and in which order: the port of `DoPaint`, `_DrawPreedit` and
//! `_DrawCandidates`. It talks to an abstract canvas and knows nothing about pixels.

use crate::geom::Rect;
use crate::icon::StatusIcon;
use crate::layout::{
    Font, Layout, Parts, RoundInfo, format_label, is_transparent, is_vertical_text, scale_px,
};
use weasel_ipc::types::{Context, LayoutType, Status, Text, UIStyle};

/// Colours are 0xAABBGGRR as everywhere in the style.
pub trait Canvas {
    /// Blurred outline; `rc` includes the offset of the shadow already.
    fn shadow(&mut self, rc: Rect, radius: u32, color: i32, round: &RoundInfo);
    fn fill(&mut self, rc: Rect, radius: u32, color: i32, round: &RoundInfo);
    fn stroke(&mut self, rc: Rect, radius: f32, line: i32, color: i32, round: &RoundInfo);
    fn text(&mut self, rc: Rect, text: &[u16], font: Font, color: i32);
    fn icon(&mut self, rc: Rect, icon: StatusIcon, size: i32);
}

/// Vertical displacements while the window sits above the caret with its lines in reverse
/// order (`vertical_auto_reverse`), so that the first candidate stays next to the caret.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reversal {
    pub preedit: i32,
    pub aux: i32,
    pub candidates: Vec<i32>,
}

impl Reversal {
    /// `_UpdateOffsetY`
    pub fn new(layout: &Layout, ctx: &Context) -> Self {
        let c = &layout.candidates;
        let Some(last) = c.last() else { return Reversal::default() };
        let has_preedit = !layout.inline_preedit && !ctx.preedit.is_empty();
        let has_aux = !ctx.aux.is_empty();
        let bottom = last.rect.bottom;
        let gap = if has_aux {
            layout.aux.height() + layout.px.spacing
        } else if has_preedit {
            layout.preedit.height() + layout.px.spacing
        } else {
            0
        };
        let mut candidates = Vec::with_capacity(c.len());
        let mut next_bottom = bottom - gap;
        for one in c {
            let dy = next_bottom - one.rect.bottom;
            candidates.push(dy);
            next_bottom = one.rect.top + dy - layout.px.candidate_spacing;
        }
        Reversal {
            preedit: if has_preedit { bottom - layout.preedit.bottom } else { 0 },
            aux: if has_aux { bottom - layout.aux.bottom } else { 0 },
            candidates,
        }
    }
}

/// Everything one frame depends on.
pub struct Scene<'a> {
    pub style: &'a UIStyle,
    pub ctx: &'a Context,
    pub status: &'a Status,
    pub layout: &'a Layout,
    pub scale: f32,
    pub icon_size: i32,
    /// Set while the lines are in reverse order.
    pub reversal: Option<&'a Reversal>,
    pub hover: Option<usize>,
    /// The mark shrinks for a moment when its candidate is clicked.
    pub bar_scale: f32,
}

/// Index of the highlighted candidate, if it is on the page.
pub fn highlighted(ctx: &Context, count: usize) -> Option<usize> {
    usize::try_from(ctx.cinfo.highlighted).ok().filter(|&i| i < count)
}

/// `_GetInflatedCandRect`: the highlight of a candidate, which is also its click area.
pub fn candidate_box(layout: &Layout, reversal: Option<&Reversal>, i: usize) -> Rect {
    let Some(c) = layout.candidates.get(i) else { return Rect::default() };
    let dy = reversal.and_then(|r| r.candidates.get(i)).copied().unwrap_or(0);
    c.rect.moved(0, dy).inflated(layout.px.hilite_padding_x, layout.px.hilite_padding_y)
}

/// Areas of the page arrows, or nothing when they are not shown.
pub fn page_arrows(
    layout: &Layout,
    style: &UIStyle,
    reversal: Option<&Reversal>,
) -> Option<(Rect, Rect)> {
    let shown = !layout.candidates.is_empty()
        && !style.inline_preedit
        && !is_transparent(style.prevpage_color)
        && !is_transparent(style.nextpage_color);
    let dy = reversal.map_or(0, |r| r.preedit);
    shown.then(|| (layout.prev_page.moved(0, dy), layout.next_page.moved(0, dy)))
}

/// Half the opacity for the candidate under the pointer.
const fn half_alpha(color: i32) -> i32 {
    let c = color as u32;
    (c >> 25 << 24 | c & 0x00ff_ffff) as i32
}

struct Look {
    radius: f32,
    border: i32,
    back: i32,
    shadow: i32,
    border_color: i32,
}

impl Scene<'_> {
    /// `_HighlightRect`: shadow, background and border of one box.
    fn highlight(&self, canvas: &mut dyn Canvas, rc: Rect, look: Look, round: &RoundInfo) {
        let px = &self.layout.px;
        let mut radius = look.radius;
        if round.hemispherical {
            // The border has been scaled by the DPI before and is scaled once more here.
            radius = px.round_corner_ex as f32 - scale_px(look.border, self.scale) as f32 / 2.0;
        }
        // A negative radius of a whole pixel or more wraps around to a huge one, which is then
        // limited to a half circle: thick borders on square windows get round highlights.
        let whole = radius as i64 as u32;
        if !is_transparent(look.shadow) && px.shadow_radius != 0 {
            canvas.shadow(
                rc.moved(px.shadow_offset_x, px.shadow_offset_y),
                whole,
                look.shadow,
                round,
            );
        }
        if !is_transparent(look.back) {
            canvas.fill(rc, whole, look.back, round);
        }
        if !is_transparent(look.border_color) && look.border > 0 {
            let radius = radius - look.border as f32 / 2.0;
            canvas.stroke(rc, radius, look.border, look.border_color, round);
        }
    }

    pub fn paint(&self, canvas: &mut dyn Canvas) {
        let (style, ctx, layout) = (self.style, self.ctx, self.layout);
        let has_aux = !ctx.aux.is_empty();
        let n = layout.candidates.len();
        let background =
            if style.inline_preedit { n > 0 || has_aux } else { !ctx.is_empty() };
        if background {
            let look = Look {
                radius: layout.px.round_corner_ex as f32,
                border: layout.px.border,
                back: style.back_color,
                shadow: style.shadow_color,
                border_color: style.border_color,
            };
            self.highlight(canvas, layout.content, look, &RoundInfo::default());
        }
        if !layout.inline_preedit && !ctx.preedit.is_empty() {
            let dy = self.reversal.map_or(0, |r| r.preedit);
            self.preedit(canvas, &ctx.preedit, layout.preedit, layout.preedit_parts, dy);
        }
        if has_aux {
            let dy = self.reversal.map_or(0, |r| r.aux);
            self.preedit(canvas, &ctx.aux, layout.aux, layout.aux_parts, dy);
        }
        if n > 0 {
            self.candidates(canvas);
        }
        if layout.show_icon {
            let dy = self.reversal.map_or(0, |r| r.preedit);
            canvas.icon(layout.status_icon.moved(0, dy), StatusIcon::of(self.status), self.icon_size);
        }
    }

    fn preedit(&self, canvas: &mut dyn Canvas, text: &Text, all: Rect, parts: Parts, dy: i32) {
        let (style, layout) = (self.style, self.layout);
        let color = style.text_color;
        // The range of the preedit decides for the auxiliary text as well.
        let range = layout.range;
        if range.start < range.end {
            let len = text.str.len();
            let start = (range.start as usize).min(len);
            let end = (range.end as usize).min(len);
            if start > 0 && !parts.before.is_null() {
                canvas.text(parts.before.moved(0, dy), &text.str[..start], Font::Preedit, color);
            }
            if !parts.hilite.is_null() {
                let rc = parts.hilite.moved(0, dy);
                let look = Look {
                    radius: layout.px.round_corner as f32,
                    border: layout.px.border,
                    back: style.hilited_back_color,
                    shadow: style.hilited_shadow_color,
                    border_color: 0,
                };
                let padded = rc.inflated(layout.px.hilite_padding_x, layout.px.hilite_padding_y);
                self.highlight(canvas, padded, look, &layout.text_round);
                canvas.text(rc, &text.str[start..end], Font::Preedit, style.hilited_text_color);
            }
            if end < len && !parts.after.is_null() {
                canvas.text(parts.after.moved(0, dy), &text.str[end..], Font::Preedit, color);
            }
        } else {
            canvas.text(all.moved(0, dy), &text.str, Font::Preedit, color);
        }
        if let Some((prev, next)) = page_arrows(layout, style, self.reversal) {
            // An arrow that leads nowhere looks like ordinary text.
            let info = &self.ctx.cinfo;
            let prev_color = if info.current_page != 0 { style.prevpage_color } else { color };
            let next_color = if info.is_last_page { color } else { style.nextpage_color };
            canvas.text(prev, &[b'<' as u16], Font::Preedit, prev_color);
            canvas.text(next, &[b'>' as u16], Font::Preedit, next_color);
        }
    }

    fn candidates(&self, canvas: &mut dyn Canvas) {
        let (style, layout, info) = (self.style, self.layout, &self.ctx.cinfo);
        let n = layout.candidates.len();
        let current = highlighted(self.ctx, n);
        let hover = self.hover.filter(|&i| i < n);
        let radius = layout.px.round_corner as f32;
        let box_of = |i: usize| candidate_box(layout, self.reversal, i);

        // All shadows first, or they would darken the neighbours drawn before them.
        for i in (0..n).filter(|&i| Some(i) != hover) {
            let shadow = if Some(i) == current {
                style.hilited_candidate_shadow_color
            } else {
                style.candidate_shadow_color
            };
            let look = Look { radius, border: 0, back: 0, shadow, border_color: 0 };
            self.highlight(canvas, box_of(i), look, &layout.candidates[i].round);
        }
        if let Some(i) = hover {
            let look = Look {
                radius,
                border: 0,
                back: half_alpha(style.hilited_candidate_back_color),
                shadow: half_alpha(style.hilited_candidate_shadow_color),
                border_color: half_alpha(style.hilited_candidate_border_color),
            };
            self.highlight(canvas, box_of(i), look, &layout.candidates[i].round);
        }

        let mut label = Vec::new();
        for (i, c) in layout.candidates.iter().enumerate() {
            let on = Some(i) == current;
            let pick = |a: i32, b: i32| if on { a } else { b };
            let look = Look {
                radius,
                border: layout.px.border,
                back: pick(style.hilited_candidate_back_color, style.candidate_back_color),
                shadow: 0,
                border_color: pick(
                    style.hilited_candidate_border_color,
                    style.candidate_border_color,
                ),
            };
            self.highlight(canvas, box_of(i), look, &c.round);

            let dy = self.reversal.and_then(|r| r.candidates.get(i)).copied().unwrap_or(0);
            let mut line = |rc: Rect, text: &[u16], font: Font, color: i32| {
                if !is_transparent(color) && !rc.is_null() && !text.is_empty() {
                    canvas.text(rc.moved(0, dy), text, font, color);
                }
            };
            if let Some(text) = info.labels.get(i) {
                format_label(&text.str, &style.label_text_format, &mut label);
                let color = pick(style.hilited_label_text_color, style.label_text_color);
                line(c.label, &label, Font::Label, color);
            }
            if let Some(text) = info.candies.get(i) {
                let color = pick(style.hilited_candidate_text_color, style.candidate_text_color);
                line(c.text, &text.str, Font::Text, color);
            }
            if let Some(text) = info.comments.get(i) {
                let color = pick(style.hilited_comment_text_color, style.comment_text_color);
                line(c.comment, &text.str, Font::Comment, color);
            }
        }
        if let Some(i) = current
            && !is_transparent(style.hilited_mark_color)
        {
            self.mark(canvas, box_of(i));
        }
    }

    /// The mark in front of the highlighted candidate: a text, or a small bar.
    fn mark(&self, canvas: &mut dyn Canvas, rc: Rect) {
        let (style, layout) = (self.style, self.layout);
        let px = &layout.px;
        let vertical_text = is_vertical_text(style.layout_type);
        let (mark_w, mark_h) = (layout.mark_width, layout.mark_height);
        if !style.mark_text.is_empty() {
            let vgap = if mark_h != 0 { (rc.height() - mark_h) / 2 } else { 0 };
            let hgap = if mark_w != 0 { (rc.width() - mark_w) / 2 } else { 0 };
            let area = if vertical_text {
                let (x, y) = (rc.left + hgap, rc.top + px.hilite_padding_y);
                Rect::new(x, y, x + mark_w, y + mark_h)
            } else {
                let x = rc.left + px.hilite_padding_x;
                Rect::new(x, rc.top + vgap, x + mark_w, rc.bottom - vgap)
            };
            canvas.text(area, &style.mark_text, Font::Text, style.hilited_mark_color);
            return;
        }
        let length = |extent: i32, padding: i32| {
            let free = (extent - padding * 2).min(extent - px.round_corner * 2);
            let length = free.min((f64::from(extent) * 0.618) as i32);
            if self.bar_scale == 1.0 { length } else { (length as f32 * self.bar_scale) as i32 }
        };
        let (area, radius) = if vertical_text {
            let width = length(rc.width(), px.hilite_padding_x);
            let x = rc.left + (rc.width() - width) / 2;
            (Rect::new(x, rc.top, x + width, rc.top + mark_h), mark_h / 2)
        } else {
            let height = length(rc.height(), px.hilite_padding_y);
            let y = rc.top + (rc.height() - height) / 2;
            (Rect::new(rc.left, y, rc.left + mark_w, y + height), mark_w / 2)
        };
        let look = Look {
            radius: radius as f32,
            border: 0,
            back: style.hilited_mark_color,
            shadow: 0,
            border_color: 0,
        };
        self.highlight(canvas, area, look, &RoundInfo::default());
    }
}

/// Decides whether the window shows anything at all (`_UpdateHideCandidates`).
pub fn is_blank(
    style: &UIStyle,
    ctx: &Context,
    status: &Status,
    in_server: bool,
    scale: f32,
) -> bool {
    let icon = status.ascii_mode || !status.composing || !ctx.aux.is_empty();
    let only_aux = !ctx.aux.is_empty() && ctx.cinfo.is_empty() && ctx.preedit.is_empty();
    let tips = in_server && (only_aux || (ctx.is_empty() && icon));
    let schema_menu = status.schema_id.iter().copied().eq(".default".encode_utf16());
    // Negative margins are how users switch the window off while keeping the tips.
    let negative = scale_px(style.margin_x, scale) < 0 || scale_px(style.margin_y, scale) < 0;
    let inline_only = style.inline_preedit && ctx.cinfo.is_empty() && !tips;
    inline_only || (negative && !tips && !schema_menu)
}

/// Only the plain vertical layout reverses its lines.
pub fn can_reverse(style: &UIStyle) -> bool {
    style.vertical_auto_reverse && style.layout_type == LayoutType::Vertical
}
