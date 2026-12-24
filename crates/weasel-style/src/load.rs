// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Port of `LoadWeaselUIStyle` and `_UpdateUIStyleColor` from RimeWithWeasel.cpp.
use crate::Config;
use crate::color::{ColorFormat, blend_colors, parse_color_value};
use std::borrow::Cow;
use std::path::Path;
use weasel_ipc::*;

/// The original reads strings through librime's C API into buffers of this size, so a longer
/// value reaches the window cut off.
const LONG_STRING: usize = 2047;
const SHORT_STRING: usize = 255;

fn get_str<'a>(cfg: &'a Config, path: &str, max: usize) -> Option<Cow<'a, str>> {
    let s = cfg.get_str(path)?;
    let bytes = s.as_bytes();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len()).min(max);
    Some(if end == bytes.len() { Cow::Borrowed(s) } else { String::from_utf8_lossy(&bytes[..end]) })
}

fn read_wide(cfg: &Config, path: &str, out: &mut WString) -> bool {
    match get_str(cfg, path, LONG_STRING) {
        Some(s) => {
            *out = w(&s);
            true
        }
        None => false,
    }
}

fn read_int(cfg: &Config, path: &str, fallback: &str, out: &mut i32) {
    let v = cfg.get_int(path);
    if let Some(v) = if v.is_none() && !fallback.is_empty() { cfg.get_int(fallback) } else { v } {
        *out = v;
    }
}
/// The sign is dropped even when nothing was configured, i.e. from the value already there.
fn read_abs(cfg: &Config, path: &str, fallback: &str, out: &mut i32) {
    read_int(cfg, path, fallback, out);
    *out = out.wrapping_abs();
}

/// `initialize` turns a missing key into `false`; otherwise it keeps the present value.
fn read_bool(cfg: &Config, path: &str, initialize: bool, out: &mut bool) {
    match cfg.get_bool(path) {
        Some(v) => *out = v,
        None if initialize => *out = false,
        None => {}
    }
}

/// An unknown name keeps the present value.
fn read_enum<T: Copy>(cfg: &Config, path: &str, names: &[(&str, T)], out: &mut T) {
    if let Some(s) = get_str(cfg, path, SHORT_STRING)
        && let Some((_, v)) = names.iter().find(|(n, _)| *n == s)
    {
        *out = *v;
    }
}

/// `regex_replace(str, L"\\s*(,|:|^|$)\\s*", L"$1")`: white space goes away at both ends and
/// around commas and colons, so that `"A : bold , B"` names the fonts `A:bold` and `B`.
pub fn remove_space_around(s: &[u16]) -> WString {
    let is_sep = |c: u16| c == b',' as u16 || c == b':' as u16;
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if !is_space(s[i]) {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let end = i + s[i..].iter().take_while(|&&c| is_space(c)).count();
        let run = &s[i..end];
        let at_border = i == 0 || end == s.len() || is_sep(s[i - 1]) || is_sep(s[end]);
        // `^` and `$` also match at line breaks
        if !at_border && !run.contains(&(b'\n' as u16)) {
            out.extend_from_slice(run);
        }
        i = end;
    }
    out
}

/// What `\s` matches in MSVC: Unicode white space and two characters that used to be some.
fn is_space(c: u16) -> bool {
    matches!(c, 0x180e | 0xfeff) || char::from_u32(c as u32).is_some_and(char::is_whitespace)
}

/// Loads the `style` section of `cfg` into `style`. With `initialize` missing keys get their
/// defaults, without it they keep what `style` already holds (a schema on top of weasel.yaml).
/// `color_scheme` overrides the active scheme.
pub fn load_ui_style(cfg: &Config, style: &mut UIStyle, initialize: bool, color_scheme: Option<&str>) {
    let color_scheme = color_scheme.filter(|c| !c.is_empty());

    read_wide(cfg, "style/font_face", &mut style.font_face);
    style.font_face = remove_space_around(&style.font_face);
    for (path, label) in [("style/label_font_face", true), ("style/comment_font_face", false)] {
        let main = style.font_face.clone();
        let face = if label { &mut style.label_font_face } else { &mut style.comment_font_face };
        if !read_wide(cfg, path, face) && initialize {
            *face = main.clone();
        }
        *face = remove_space_around(face);
        if face.is_empty() {
            *face = main;
        }
    }

    read_int(cfg, "style/font_point", "", &mut style.font_point);
    if style.font_point <= 0 {
        style.font_point = 12;
    }
    // These two fall back to the configured size, not to the corrected one: `font_point: 0`
    // gives 12-point candidates without labels and comments.
    read_abs(cfg, "style/label_font_point", "style/font_point", &mut style.label_font_point);
    read_abs(cfg, "style/comment_font_point", "style/font_point", &mut style.comment_font_point);
    read_abs(cfg, "style/candidate_abbreviate_length", "", &mut style.candidate_abbreviate_length);

    read_bool(cfg, "style/inline_preedit", initialize, &mut style.inline_preedit);
    read_bool(cfg, "style/vertical_auto_reverse", initialize, &mut style.vertical_auto_reverse);
    read_enum(
        cfg,
        "style/preedit_type",
        &[
            ("composition", PreeditType::Composition),
            ("preview", PreeditType::Preview),
            ("preview_all", PreeditType::PreviewAll),
        ],
        &mut style.preedit_type,
    );
    read_enum(
        cfg,
        "style/antialias_mode",
        &[
            ("force_dword", AntiAliasMode::ForceDword),
            ("cleartype", AntiAliasMode::ClearType),
            ("grayscale", AntiAliasMode::Grayscale),
            ("aliased", AntiAliasMode::Aliased),
            ("default", AntiAliasMode::Default),
        ],
        &mut style.antialias_mode,
    );
    read_enum(
        cfg,
        "style/hover_type",
        &[("none", HoverType::None), ("semi_hilite", HoverType::SemiHilite), ("hilite", HoverType::Hilite)],
        &mut style.hover_type,
    );
    read_enum(
        cfg,
        "style/layout/align_type",
        &[("top", LayoutAlignType::Top), ("center", LayoutAlignType::Center), ("bottom", LayoutAlignType::Bottom)],
        &mut style.align_type,
    );
    read_bool(cfg, "style/display_tray_icon", initialize, &mut style.display_tray_icon);
    read_bool(cfg, "style/ascii_tip_follow_cursor", initialize, &mut style.ascii_tip_follow_cursor);

    match cfg.get_bool("style/horizontal") {
        Some(true) => style.layout_type = LayoutType::Horizontal,
        Some(false) => style.layout_type = LayoutType::Vertical,
        None if initialize => style.layout_type = LayoutType::Vertical,
        None => {}
    }
    read_bool(cfg, "style/paging_on_scroll", initialize, &mut style.paging_on_scroll);
    read_bool(cfg, "style/click_to_capture", initialize, &mut style.click_to_capture);
    let fullscreen = cfg.get_bool("style/fullscreen").unwrap_or(false);
    let vertical_text = cfg.get_bool("style/vertical_text").unwrap_or(false);
    let text_layout =
        if fullscreen { LayoutType::VerticalTextFullscreen } else { LayoutType::VerticalText };
    if vertical_text {
        style.layout_type = text_layout;
    } else if fullscreen {
        style.layout_type = if style.layout_type == LayoutType::Horizontal {
            LayoutType::HorizontalFullscreen
        } else {
            LayoutType::VerticalFullscreen
        };
    }
    read_bool(cfg, "style/vertical_text_left_to_right", false, &mut style.vertical_text_left_to_right);
    read_bool(cfg, "style/vertical_text_with_wrap", false, &mut style.vertical_text_with_wrap);
    read_bool(cfg, "style/vertical_right_to_left", initialize, &mut style.vertical_right_to_left);
    let mut vertical_orientation = false;
    read_enum(
        cfg,
        "style/text_orientation",
        &[("horizontal", false), ("vertical", true)],
        &mut vertical_orientation,
    );
    if vertical_orientation {
        style.layout_type = text_layout;
    }

    read_wide(cfg, "style/label_format", &mut style.label_text_format);
    read_wide(cfg, "style/mark_text", &mut style.mark_text);
    read_abs(cfg, "style/layout/baseline", "", &mut style.baseline);
    read_abs(cfg, "style/layout/linespacing", "", &mut style.linespacing);
    read_abs(cfg, "style/layout/min_width", "", &mut style.min_width);
    read_abs(cfg, "style/layout/max_width", "", &mut style.max_width);
    read_abs(cfg, "style/layout/min_height", "", &mut style.min_height);
    read_abs(cfg, "style/layout/max_height", "", &mut style.max_height);
    // `layout/type` wins over `horizontal` and `vertical_text` ...
    read_enum(
        cfg,
        "style/layout/type",
        &[
            ("vertical", LayoutType::Vertical),
            ("horizontal", LayoutType::Horizontal),
            ("vertical_text", LayoutType::VerticalText),
            ("vertical+fullscreen", LayoutType::VerticalFullscreen),
            ("horizontal+fullscreen", LayoutType::HorizontalFullscreen),
            ("vertical_text+fullscreen", LayoutType::VerticalTextFullscreen),
        ],
        &mut style.layout_type,
    );
    // ... except over full screen together with vertical text
    if fullscreen && (vertical_text || vertical_orientation) {
        style.layout_type = LayoutType::VerticalTextFullscreen;
    }
    if matches!(style.layout_type, LayoutType::HorizontalFullscreen | LayoutType::VerticalFullscreen) {
        style.max_width = 0;
        style.inline_preedit = false;
    }

    read_abs(cfg, "style/layout/border", "style/layout/border_width", &mut style.border);
    // the sign of the margins and shadow offsets is meaningful
    read_int(cfg, "style/layout/margin_x", "", &mut style.margin_x);
    read_int(cfg, "style/layout/margin_y", "", &mut style.margin_y);
    read_abs(cfg, "style/layout/spacing", "", &mut style.spacing);
    read_abs(cfg, "style/layout/candidate_spacing", "", &mut style.candidate_spacing);
    read_abs(cfg, "style/layout/hilite_spacing", "", &mut style.hilite_spacing);
    read_abs(cfg, "style/layout/hilite_padding_x", "style/layout/hilite_padding", &mut style.hilite_padding_x);
    read_abs(cfg, "style/layout/hilite_padding_y", "style/layout/hilite_padding", &mut style.hilite_padding_y);
    read_abs(cfg, "style/layout/shadow_radius", "", &mut style.shadow_radius);
    read_int(cfg, "style/layout/shadow_offset_x", "", &mut style.shadow_offset_x);
    read_int(cfg, "style/layout/shadow_offset_y", "", &mut style.shadow_offset_y);
    read_abs(cfg, "style/layout/hilited_corner_radius", "style/layout/round_corner", &mut style.round_corner);
    read_abs(cfg, "style/layout/corner_radius", "style/layout/round_corner", &mut style.round_corner_ex);

    fit_spacing(style);
    read_bool(cfg, "style/enhanced_position", initialize, &mut style.enhanced_position);

    if (initialize && cfg.get_string("style/color_scheme").is_some()) || color_scheme.is_some() {
        update_ui_style_color(cfg, style, color_scheme);
    }
}

/// Highlight padding is drawn inside spacing and margins, so these must be at least as large.
fn fit_spacing(style: &mut UIStyle) {
    let twice = |v: i32| v.wrapping_mul(2);
    let (px, py) = (style.hilite_padding_x, style.hilite_padding_y);
    // vertical_text+fullscreen counts as horizontal here, as in the original
    if style.layout_type != LayoutType::VerticalText {
        style.spacing = style.spacing.max(twice(py));
        let along = match style.layout_type {
            LayoutType::Vertical | LayoutType::VerticalFullscreen => py,
            _ => px,
        };
        style.candidate_spacing = style.candidate_spacing.max(twice(along));
        if !style.inline_preedit {
            style.hilite_spacing = style.hilite_spacing.max(px);
        }
    } else {
        style.spacing = style.spacing.max(twice(px));
        style.candidate_spacing = style.candidate_spacing.max(twice(px));
        if style.vertical_text_with_wrap {
            style.candidate_spacing = style.candidate_spacing.max(twice(py));
        }
        if !style.inline_preedit {
            style.hilite_spacing = style.hilite_spacing.max(py);
        }
    }
    if style.layout_type == LayoutType::VerticalTextFullscreen {
        style.max_height = 0;
    }
    let fit = |margin: i32, padding: i32| {
        let size = padding.max(margin.wrapping_abs());
        if margin < 0 { size.wrapping_neg() } else { size }
    };
    style.margin_x = fit(style.margin_x, px);
    style.margin_y = fit(style.margin_y, py);
}

/// Fills all 22 colors from `preset_color_schemes/<color>`, or from the scheme that
/// `style/color_scheme` names when `color` is absent. Returns false when neither is given.
/// An unknown scheme is not an error: it yields the default black on white.
pub fn update_ui_style_color(cfg: &Config, style: &mut UIStyle, color: Option<&str>) -> bool {
    let configured = get_str(cfg, "style/color_scheme", SHORT_STRING);
    let color = color.filter(|c| !c.is_empty());
    let Some(name) = color.or(configured.as_deref()) else {
        return false;
    };
    let prefix = format!("preset_color_schemes/{name}");
    let format = get_str(cfg, &format!("{prefix}/color_format"), SHORT_STRING);
    let format = ColorFormat::from_name(format.as_deref().unwrap_or(""));
    let get = |key: &str, fallback: u32| -> i32 {
        get_str(cfg, &format!("{prefix}/{key}"), 256)
            .and_then(|s| parse_color_value(&s, format))
            .unwrap_or(fallback) as i32
    };

    // The order matters: later colors fall back to earlier ones.
    style.back_color = get("back_color", 0xffff_ffff);
    style.shadow_color = get("shadow_color", 0);
    style.prevpage_color = get("prevpage_color", 0);
    style.nextpage_color = get("nextpage_color", 0);
    style.text_color = get("text_color", 0xff00_0000);
    style.candidate_text_color = get("candidate_text_color", style.text_color as u32);
    style.candidate_back_color = get("candidate_back_color", 0);
    style.border_color = get("border_color", style.text_color as u32);
    style.hilited_text_color = get("hilited_text_color", style.text_color as u32);
    style.hilited_back_color = get("hilited_back_color", style.back_color as u32);
    style.hilited_candidate_text_color = get("hilited_candidate_text_color", style.hilited_text_color as u32);
    style.hilited_candidate_back_color = get("hilited_candidate_back_color", style.hilited_back_color as u32);
    style.hilited_candidate_shadow_color = get("hilited_candidate_shadow_color", 0);
    style.hilited_shadow_color = get("hilited_shadow_color", 0);
    style.candidate_shadow_color = get("candidate_shadow_color", 0);
    style.candidate_border_color = get("candidate_border_color", 0);
    style.hilited_candidate_border_color = get("hilited_candidate_border_color", 0);
    style.label_text_color = get(
        "label_color",
        blend_colors(style.candidate_text_color as u32, style.candidate_back_color as u32),
    );
    style.hilited_label_text_color = get(
        "hilited_label_color",
        blend_colors(style.hilited_candidate_text_color as u32, style.hilited_candidate_back_color as u32),
    );
    style.comment_text_color = get("comment_text_color", style.label_text_color as u32);
    style.hilited_comment_text_color = get("hilited_comment_text_color", style.hilited_label_text_color as u32);
    style.hilited_mark_color = get("hilited_mark_color", 0);
    true
}

/// The look of every new session: weasel.yaml, plus its dark scheme when Windows is in dark mode.
pub fn load_base_style(weasel: &Config, dark: bool) -> UIStyle {
    let mut style = UIStyle::default();
    load_ui_style(weasel, &mut style, true, None);
    if dark && let Some(name) = get_str(weasel, "style/color_scheme_dark", SHORT_STRING) {
        update_ui_style_color(weasel, &mut style, Some(&name));
    }
    style
}

/// The look of a session under one schema (`_LoadSchemaSpecificSettings`): the schema may
/// carry its own `style` section, color schemes and icons. `icon_dirs` are searched in order,
/// user data directory first.
pub fn load_schema_style(
    schema: &Config,
    weasel: Option<&Config>,
    base: &UIStyle,
    dark: bool,
    icon_dirs: &[&Path],
) -> UIStyle {
    let mut style = base.clone();
    load_ui_style(schema, &mut style, false, None);
    let key = if dark { "style/color_scheme_dark" } else { "style/color_scheme" };
    if let Some(name) = get_str(schema, key, SHORT_STRING) {
        if schema.get_map(&format!("preset_color_schemes/{name}")).is_some() {
            update_ui_style_color(schema, &mut style, Some(&name));
        } else if let Some(weasel) = weasel {
            update_ui_style_color(weasel, &mut style, Some(&name));
        }
    }
    let icon = |key: &str, alias: Option<&str>| -> WString {
        get_str(schema, key, SHORT_STRING)
            .or_else(|| get_str(schema, alias?, SHORT_STRING))
            .and_then(|file| icon_dirs.iter().map(|d| d.join(&*file)).find(|p| p.is_file()))
            .map(|p| w(&p.to_string_lossy()))
            .unwrap_or_default()
    };
    style.current_zhung_icon = icon("schema/icon", Some("schema/zhung_icon"));
    style.current_ascii_icon = icon("schema/ascii_icon", None);
    style.current_full_icon = icon("schema/full_icon", None);
    style.current_half_icon = icon("schema/half_icon", None);
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(yaml: &str) -> Config {
        Config::from_yaml(yaml).unwrap()
    }
    const WEASEL: &str = "
style: {color_scheme: day, color_scheme_dark: night, font_face: Main, font_point: 14, inline_preedit: true}
preset_color_schemes:
  day: {back_color: 0x111111}
  night: {back_color: 0x222222}
  own: {back_color: 0x333333}
";

    #[test]
    fn dark_mode_replaces_only_the_colors() {
        let weasel = config(WEASEL);
        let (light, dark) = (load_base_style(&weasel, false), load_base_style(&weasel, true));
        assert_eq!(light.back_color as u32, 0xff111111);
        assert_eq!(dark.back_color as u32, 0xff222222);
        assert_eq!(UIStyle { back_color: light.back_color, hilited_back_color: light.hilited_back_color,
            hilited_candidate_back_color: light.hilited_candidate_back_color, ..dark }, light);
        // without a dark scheme the light one stays
        assert_eq!(load_base_style(&config("style: {color_scheme: day}"), true), load_base_style(&config("style: {color_scheme: day}"), false));
    }

    #[test]
    fn schema_on_top_of_weasel_yaml() {
        let weasel = config(WEASEL);
        let base = load_base_style(&weasel, false);
        let load = |schema: &str, dark: bool| load_schema_style(&config(schema), Some(&weasel), &base, dark, &[]);

        assert_eq!(load("schema: {name: x}", false), base, "a schema without settings changes nothing");
        let s = load("style: {font_point: 20, horizontal: true}", false);
        assert_eq!((s.font_point, s.layout_type, s.inline_preedit), (20, LayoutType::Horizontal, true));
        assert_eq!(s.label_font_point, 20, "labels follow the size of the schema");
        assert_eq!((&s.font_face, s.back_color), (&base.font_face, base.back_color));

        // the scheme comes from the schema itself if it is defined there, else from weasel.yaml
        assert_eq!(load("style: {color_scheme: own}", false).back_color as u32, 0xff333333);
        let own = "style: {color_scheme: own}\npreset_color_schemes: {own: {back_color: 0x444444}}";
        assert_eq!(load(own, false).back_color as u32, 0xff444444);
        assert_eq!(load("style: {color_scheme: own}", true).back_color, base.back_color, "dark mode asks for another key");
        assert_eq!(load("style: {color_scheme_dark: own}", true).back_color as u32, 0xff333333);
    }

    #[test]
    fn icons_come_from_the_user_first() {
        let root = std::env::temp_dir().join(format!("weasel-style-icons-{}", std::process::id()));
        let (user, shared) = (root.join("user"), root.join("shared"));
        for (dir, files) in [(&user, &["a.ico"][..]), (&shared, &["a.ico", "b.ico"][..])] {
            std::fs::create_dir_all(dir).unwrap();
            files.iter().for_each(|f| std::fs::write(dir.join(f), "").unwrap());
        }
        let schema = config("schema: {zhung_icon: a.ico, ascii_icon: b.ico, full_icon: c.ico}");
        let s = load_schema_style(&schema, None, &UIStyle::default(), false, &[&user, &shared]);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(from_w(&s.current_zhung_icon), user.join("a.ico").to_string_lossy());
        assert_eq!(from_w(&s.current_ascii_icon), shared.join("b.ico").to_string_lossy());
        assert!(s.current_full_icon.is_empty() && s.current_half_icon.is_empty());
    }

    #[test]
    fn long_values_are_cut_like_the_original_does() {
        let long = "字".repeat(1000);
        let mut s = UIStyle::default();
        load_ui_style(&config(&format!("style: {{mark_text: {long}}}")), &mut s, true, None);
        // 2047 bytes hold 682 characters of three bytes and one byte of the next
        assert_eq!(s.mark_text.len(), 683);
        assert_eq!(s.mark_text[682], 0xfffd);
    }
}
