// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws the window off-screen in every colour scheme, layout and DPI and writes PNG files
//! to `crates/weasel-ui/out`, to be looked at.

mod support;

use support::*;
use weasel_ipc::types::*;
use weasel_ui::offscreen::{Offscreen, View};

type Shot = (usize, usize, Vec<u32>);

struct Studio {
    off: Offscreen,
    out: std::path::PathBuf,
}

impl Studio {
    fn shoot(&mut self, style: &UIStyle, ctx: &Context, status: &Status, view: &View) -> Shot {
        let p = self.off.render(style, ctx, status, view);
        (p.width, p.height, p.pixels)
    }
    fn save(&self, name: &str, shots: &[Shot], max_width: usize) {
        let sheet = arrange(shots, max_width);
        let path = self.out.join(format!("{name}.png"));
        sheet.save(&path);
        println!("{} {}x{} ({} pictures)", path.display(), sheet.width, sheet.height, shots.len());
    }
}

const LAYOUTS: [(&str, LayoutType); 3] = [
    ("vertical", LayoutType::Vertical),
    ("horizontal", LayoutType::Horizontal),
    ("vertical_text", LayoutType::VerticalText),
];

fn main() {
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    let out = out_dir();
    let mut s = Studio { off: Offscreen::new(), out };
    let status = composing();
    let view = View::default();

    // Every scheme in every layout, as configured in the sample file.
    let schemes = yaml.schemes();
    println!("{} colour schemes", schemes.len());
    for (name, layout) in LAYOUTS {
        let shots: Vec<Shot> = schemes
            .iter()
            .map(|scheme| {
                let style = with_layout(style(&yaml, scheme), layout);
                s.shoot(&style, &page(&PLAIN, 0), &status, &view)
            })
            .collect();
        s.save(&format!("schemes_{name}"), &shots, 1500);
    }

    // A modern look: shadow, large corners, borders, mark, page arrows, padding.
    let mut fancy = style(&yaml, "aqua");
    fancy.shadow_radius = 8;
    fancy.shadow_color = 0x6000_0000;
    fancy.shadow_offset_x = 0;
    fancy.shadow_offset_y = 4;
    fancy.border = 1;
    fancy.border_color = 0xffc0_c0c0u32 as i32;
    fancy.round_corner = 6;
    fancy.round_corner_ex = 10;
    fancy.hilite_padding_x = 8;
    fancy.hilite_padding_y = 4;
    fancy.candidate_spacing = 12;
    fancy.prevpage_color = 0xff30_30f0u32 as i32;
    fancy.nextpage_color = 0xff30_30f0u32 as i32;
    fancy.hilited_candidate_shadow_color = 0x8000_0000u32 as i32;
    fancy.candidate_back_color = 0x20ff_0000;
    fancy.candidate_border_color = 0xffd0_b0b0u32 as i32;
    fancy.hilited_candidate_border_color = 0xff00_60ffu32 as i32;
    fancy.hilited_mark_color = 0xff00_d0ffu32 as i32;
    fancy.font_face = w("Segoe UI Emoji:1f000:1ffff, Microsoft YaHei:bold");
    for (name, layout) in LAYOUTS {
        let mut shots = Vec::new();
        for dpi in [96, 144, 192] {
            let icon_size = 32 * dpi as i32 / 96;
            let style = with_layout(fancy.clone(), layout);
            let view = View { dpi, icon_size, ..view };
            shots.push(s.shoot(&style, &page(&PLAIN, 1), &status, &view));
            shots.push(s.shoot(&style, &page(&MIXED, 0), &status, &view));
        }
        s.save(&format!("fancy_{name}"), &shots, 1500);
    }

    // The highlight reaches the window edge and takes over its corners.
    let mut edge = fancy.clone();
    edge.margin_x = 8;
    edge.margin_y = 4;
    edge.hilited_mark_color = 0;
    edge.candidate_back_color = 0;
    edge.candidate_border_color = 0;
    edge.hilited_candidate_shadow_color = 0;
    edge.hilited_candidate_border_color = 0;
    let mut shots = Vec::new();
    for (_, layout) in LAYOUTS {
        for inline in [false, true] {
            for highlighted in [0, 2, 4] {
                let mut style = with_layout(edge.clone(), layout);
                style.inline_preedit = inline;
                shots.push(s.shoot(&style, &page(&PLAIN, highlighted), &status, &view));
            }
        }
    }
    s.save("hemispherical", &shots, 1500);

    // Options one by one.
    let base = with_layout(style(&yaml, "luna"), LayoutType::Vertical);
    let row = with_layout(style(&yaml, "luna"), LayoutType::Horizontal);
    let column = with_layout(style(&yaml, "luna"), LayoutType::VerticalText);
    let mut shots = Vec::new();
    let mut add = |style: UIStyle, ctx: Context, status: Status, view: View| {
        shots.push(s.shoot(&style, &ctx, &status, &view));
    };
    add(UIStyle { max_width: 260, ..row.clone() }, page(&PLAIN, 3), status.clone(), view);
    add(UIStyle { max_width: 200, ..base.clone() }, page(&MIXED, 2), status.clone(), view);
    add(UIStyle { vertical_right_to_left: true, ..base.clone() }, page(&PLAIN, 0), status.clone(), view);
    for align in [LayoutAlignType::Top, LayoutAlignType::Center, LayoutAlignType::Bottom] {
        let mixed = UIStyle { align_type: align, label_font_point: 9, comment_font_point: 9, ..row.clone() };
        add(mixed, page(&PLAIN, 0), status.clone(), view);
    }
    add(
        UIStyle { vertical_auto_reverse: true, ..base.clone() },
        page(&PLAIN, 0),
        status.clone(),
        View { reversed: true, ..view },
    );
    add(
        UIStyle { mark_text: w("→"), hilited_mark_color: 0xff00_00ffu32 as i32, ..base.clone() },
        page(&PLAIN, 0),
        status.clone(),
        view,
    );
    add(base.clone(), page(&PLAIN, 0), status.clone(), View { hover: Some(2), ..view });
    add(UIStyle { linespacing: 150, baseline: 110, ..base.clone() }, page(&PLAIN, 0), status.clone(), view);
    for mode in [AntiAliasMode::ClearType, AntiAliasMode::Grayscale, AntiAliasMode::Aliased] {
        add(UIStyle { antialias_mode: mode, ..row.clone() }, page(&PLAIN, 0), status.clone(), view);
    }
    add(
        UIStyle { vertical_text_left_to_right: true, ..column.clone() },
        page(&PLAIN, 0),
        status.clone(),
        view,
    );
    for left_to_right in [false, true] {
        let wrap = UIStyle {
            vertical_text_with_wrap: true,
            vertical_text_left_to_right: left_to_right,
            max_height: 260,
            ..column.clone()
        };
        add(wrap, page(&PLAIN, 0), status.clone(), view);
    }
    let tips = Context { aux: Text::new(w("正在部署 RIME")), ..Default::default() };
    let server = View { in_server: true, ..view };
    let idle = Status::default();
    add(base.clone(), tips, idle.clone(), server);
    for (ascii_mode, full_shape, ty, disabled) in [
        (false, false, IconType::Schema, false),
        (true, false, IconType::Schema, false),
        (false, true, IconType::FullShape, false),
        (false, false, IconType::FullShape, false),
        (false, false, IconType::Schema, true),
    ] {
        let st = Status { ascii_mode, full_shape, ty, disabled, ..Default::default() };
        add(base.clone(), Context::default(), st, server);
    }
    add(base.clone(), page(&PLAIN, 0), Status { ascii_mode: true, ..status.clone() }, view);
    add(row.clone(), page(&PLAIN, 0), Status { ascii_mode: true, ..status.clone() }, view);
    s.save("options", &shots, 1500);

    // Full-screen layouts on a small screen.
    let mut shots = Vec::new();
    for layout in [
        LayoutType::VerticalFullscreen,
        LayoutType::HorizontalFullscreen,
        LayoutType::VerticalTextFullscreen,
    ] {
        let style = with_layout(style(&yaml, "ink"), layout);
        let view = View { screen: (640, 400), ..view };
        shots.push(s.shoot(&style, &page(&PLAIN, 1), &status, &view));
    }
    s.save("fullscreen", &shots, 1500);
}
