// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! From glyphs at places to the lines and paragraphs a person reads.
//!
//! The hard part of PDF text is not decoding it but putting it in order: a
//! page may have two columns, a floating box, headings above both, footnotes
//! below. The page is therefore cut along white space (the classic XY cut)
//! until only blocks that read straight down remain, and the lines of a block
//! are joined into paragraphs.
use super::collect::{Glyph, RawPage};
use super::normalize::{self, is_closing, is_wide};

pub struct Line {
    pub text: String,
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
    pub baseline: f32,
    pub size: f32,
    pub vertical: bool,
    /// Where the first glyph of the line was drawn.
    pub sequence: u32,
}

/// Width of a glyph's text: the font's own advance where the font gave one,
/// and a guess from the kind of character otherwise (an ActualText string).
fn width(g: &Glyph) -> f32 {
    if g.advance > 0.0 {
        return g.advance;
    }
    let mut em = 0.0;
    for c in g.text.chars() {
        em += if c == ' ' {
            0.3
        } else if is_wide(c) {
            1.0
        } else {
            0.52
        };
    }
    g.size * em
}

fn first(g: &Glyph) -> Option<char> {
    g.text.first()
}

fn last(g: &Glyph) -> Option<char> {
    g.text.last()
}

/// Whether a gap between two glyphs is a space and not the even spreading of
/// a justified line. Between Chinese characters only a gap the width of a
/// character or more is a space (a table cell, not justification).
fn space_gap(prev: char, next: char, size: f32) -> f32 {
    if is_wide(prev) && is_wide(next) {
        0.9 * size
    } else if is_wide(prev) || is_wide(next) {
        0.2 * size
    } else {
        0.17 * size
    }
}

fn push_text(s: &mut String, g: &Glyph) {
    for c in g.text.chars() {
        normalize::fold(c, s);
    }
}

/// The lines of a page, in the order the glyphs were drawn. Columns are
/// separated here already, so that the XY cut of the page sees blocks.
pub fn lines(page: &RawPage) -> Vec<Line> {
    let mut out = Vec::new();
    // A page may mix directions: a title in horizontal type above columns of
    // vertical type, as some Japanese and Taiwanese books have.
    out.extend(vertical_columns(page));
    out.extend(horizontal_lines(page));
    out
}

fn horizontal_lines(page: &RawPage) -> Vec<Line> {
    let mut glyphs: Vec<&Glyph> = page.glyphs.iter().filter(|g| !g.vertical).collect();
    if glyphs.is_empty() {
        return Vec::new();
    }
    glyphs.sort_by(|a, b| {
        a.y.partial_cmp(&b.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });

    // Rows: glyphs whose baselines are the same line. The tolerance goes by
    // the smaller size so that a title does not swallow the body below it.
    let mut rows: Vec<Vec<&Glyph>> = Vec::new();
    let mut baselines: Vec<f32> = Vec::new();
    for g in glyphs {
        if let Some(row) = rows.last_mut() {
            let base = *baselines.last().unwrap_or(&g.y);
            let size = row.iter().map(|q| q.size).fold(g.size, f32::min);
            if (g.y - base).abs() <= 0.4 * size {
                row.push(g);
                continue;
            }
        }
        baselines.push(g.y);
        rows.push(vec![g]);
    }

    // A superscript or a footnote mark is its own row a little above the
    // line; put it back with the line whose height it overlaps.
    let mut i = 0;
    while i < rows.len() {
        let mut merged = false;
        let mut j = i + 1;
        while j < rows.len() {
            let a = row_box(&rows[i]);
            let b = row_box(&rows[j]);
            let size = a.3.min(b.3);
            let overlap = a.0 < b.1 && b.0 < a.1;
            if overlap && (a.2 - b.2).abs() <= 0.5 * size {
                let taken = rows.remove(j);
                rows[i].extend(taken);
                merged = true;
                break;
            }
            j += 1;
        }
        if !merged {
            i += 1;
        }
    }

    for row in rows.iter_mut() {
        row.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    }
    let mut lines = Vec::new();
    let mut sizes: Vec<f32> = rows.iter().map(|r| row_box(r).3).collect();
    sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let size = sizes.get(sizes.len() / 2).copied().unwrap_or(10.0).max(1.0);
    let gutters = page_gutters(&rows, size);
    for row in rows {
        let mut start = 0;
        for k in 1..=row.len() {
            let split = k == row.len() || split_row(&row, k, &gutters);
            if split {
                if let Some(line) = make_line(&row[start..k]) {
                    lines.push(line);
                }
                start = k;
            }
        }
    }
    lines.sort_by(|a, b| {
        a.y0.partial_cmp(&b.y0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.x0.partial_cmp(&b.x0).unwrap_or(std::cmp::Ordering::Equal))
    });
    lines
}

/// (x0, x1, baseline, size) of a row of glyphs.
fn row_box(row: &[&Glyph]) -> (f32, f32, f32, f32) {
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut baseline = 0.0_f32;
    let mut size = 0.0_f32;
    for g in row {
        x0 = x0.min(g.x);
        x1 = x1.max(g.x + width(g));
        baseline += g.y;
        size = size.max(g.size);
    }
    (x0, x1, baseline / row.len() as f32, size)
}

/// Vertical strips of the page that no text touches: the gutters between
/// columns. A heading that runs across the whole page is not counted, because
/// it would close the gutter it crosses; a table row or a line of a table of
/// contents does count, because its cells are separated. The rows must be
/// sorted by x already.
fn page_gutters(rows: &[Vec<&Glyph>], size: f32) -> Vec<(f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for row in rows {
        let (x0, x1, _, _) = row_box(row);
        min_x = min_x.min(x0);
        max_x = max_x.max(x1);
    }
    let page_width = (max_x - min_x).max(1.0);
    let mut spans: Vec<(f32, f32)> = Vec::new();
    for row in rows {
        let (x0, x1, _, _) = row_box(row);
        let mut widest = 0.0_f32;
        for k in 1..row.len() {
            let gap = row[k].x - (row[k - 1].x + width(row[k - 1]));
            if gap.is_finite() && gap > widest {
                widest = gap;
            }
        }
        if x1 - x0 > 0.75 * page_width && widest < 0.5 * size {
            continue;
        }
        for g in row {
            spans.push((g.x, g.x + width(g)));
        }
    }
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut gaps = Vec::new();
    let mut reach = f32::NEG_INFINITY;
    for (a, b) in spans {
        if reach.is_finite() && a - reach > 0.5 * size {
            gaps.push((reach, a));
        }
        reach = reach.max(b);
    }
    gaps.retain(|(a, b)| *a > min_x + 0.5 * size && *b < max_x - 0.5 * size);
    gaps
}

/// Whether the row is cut before glyph `k`: only where the space is a column
/// gutter (or a very wide table cell gap), so that the words of a justified
/// line are not cut apart one by one.
fn split_row(row: &[&Glyph], k: usize, gutters: &[(f32, f32)]) -> bool {
    let start = row[k - 1].x + width(row[k - 1]);
    let end = row[k].x;
    let size = row[k].size.max(row[k - 1].size);
    if end - start <= 0.5 * size {
        return false;
    }
    if end - start > 2.5 * size {
        return true;
    }
    gutters.iter().any(|(a, b)| {
        let overlap = end.min(*b) - start.max(*a);
        overlap > 0.5 * (b - a)
    })
}

fn make_line(glyphs: &[&Glyph]) -> Option<Line> {
    if glyphs.is_empty() {
        return None;
    }
    let mut raw = String::new();
    let mut prev_end = f32::NEG_INFINITY;
    let mut prev_char: Option<char> = None;
    for g in glyphs {
        if let Some(pc) = prev_char
            && g.x - prev_end > space_gap(pc, first(g).unwrap_or(' '), g.size.max(1.0))
            && !raw.ends_with(' ')
        {
            raw.push(' ');
        }
        push_text(&mut raw, g);
        prev_end = g.x + width(g);
        prev_char = last(g);
    }
    let text = normalize::clean(&raw);
    if text.is_empty() {
        return None;
    }
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut baseline = 0.0_f32;
    let mut size = 0.0_f32;
    let mut sequence = u32::MAX;
    for g in glyphs {
        x0 = x0.min(g.x);
        x1 = x1.max(g.x + width(g));
        baseline += g.y;
        size = size.max(g.size);
        sequence = sequence.min(g.sequence);
    }
    let baseline = baseline / glyphs.len() as f32;
    Some(Line {
        text,
        x0,
        x1,
        y0: baseline - 0.8 * size,
        y1: baseline + 0.3 * size,
        baseline,
        size,
        vertical: false,
        sequence,
    })
}

fn vertical_columns(page: &RawPage) -> Vec<Line> {
    let mut glyphs: Vec<&Glyph> = page.glyphs.iter().filter(|g| g.vertical).collect();
    if glyphs.is_empty() {
        return Vec::new();
    }
    glyphs.sort_by(|a, b| {
        b.x.partial_cmp(&a.x)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut columns: Vec<Vec<&Glyph>> = Vec::new();
    for g in glyphs {
        if let Some(col) = columns.last_mut() {
            let size = col.iter().map(|q| q.size).fold(g.size, f32::min);
            let center = col.iter().map(|q| q.x).sum::<f32>() / col.len() as f32;
            if (g.x - center).abs() <= 0.6 * size {
                col.push(g);
                continue;
            }
        }
        columns.push(vec![g]);
    }
    let mut lines = Vec::new();
    for mut col in columns {
        col.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
        let mut raw = String::new();
        for g in &col {
            push_text(&mut raw, g);
        }
        let text = normalize::clean(&raw);
        if text.is_empty() {
            continue;
        }
        let x = col.iter().map(|g| g.x).sum::<f32>() / col.len() as f32;
        let size = col.iter().map(|g| g.size).fold(0.0, f32::max);
        let y0 = col.iter().map(|g| g.y).fold(f32::INFINITY, f32::min) - size;
        let y1 = col.iter().map(|g| g.y).fold(f32::NEG_INFINITY, f32::max) + size;
        let sequence = col.iter().map(|g| g.sequence).min().unwrap_or(u32::MAX);
        lines.push(Line {
            text,
            x0: x - 0.5 * size,
            x1: x + 0.5 * size,
            y0,
            y1,
            baseline: y0,
            size,
            vertical: true,
            sequence,
        });
    }
    lines
}

/// Whether the order in which the producer drew the lines is already the
/// reading order. Most do write text in reading order; the exception is a
/// two-column page whose columns are drawn a line at a time, which shows as
/// many crossings of the gutter in drawing order. Only then is the page cut
/// into blocks by place instead.
pub fn content_in_order(lines: &[Line]) -> bool {
    let size = median_size(lines);
    let Some((gutter, _)) = vertical_gap(lines, size) else {
        return true;
    };
    let mut sorted: Vec<&Line> = lines.iter().collect();
    sorted.sort_by_key(|l| l.sequence);
    let mut side = None;
    let mut crossings = 0;
    for line in sorted {
        let right = (line.x0 + line.x1) * 0.5 > gutter;
        if side.is_some_and(|side| side != right) {
            crossings += 1;
        }
        side = Some(right);
    }
    crossings <= 4
}

/// Cuts a page into blocks that read straight down, left to right (or right
/// to left for vertical writing).
pub fn blocks(lines: Vec<Line>, vertical_page: bool) -> Vec<Vec<Line>> {
    let mut out = Vec::new();
    cut(lines, 0, vertical_page, &mut out);
    out
}

fn cut(lines: Vec<Line>, depth: usize, vertical_page: bool, out: &mut Vec<Vec<Line>>) {
    if lines.is_empty() {
        return;
    }
    if depth >= 24 || lines.len() <= 1 {
        let mut lines = lines;
        sort_block(&mut lines, vertical_page);
        out.push(lines);
        return;
    }
    let size = median_size(&lines);
    let lines = match vertical_gap(&lines, size) {
        Some((start, _)) => {
            let (left, right): (Vec<_>, Vec<_>) = lines
                .into_iter()
                .partition(|l| (l.x0 + l.x1) * 0.5 <= start);
            if !left.is_empty() && !right.is_empty() {
                if vertical_page {
                    cut(right, depth + 1, vertical_page, out);
                    cut(left, depth + 1, vertical_page, out);
                } else {
                    cut(left, depth + 1, vertical_page, out);
                    cut(right, depth + 1, vertical_page, out);
                }
                return;
            }
            // A partition that left one side empty is no cut; put the lines
            // together again for the horizontal attempt below.
            let mut all = left;
            all.extend(right);
            all
        }
        None => lines,
    };
    let mut lines = match horizontal_gap(&lines, size) {
        Some((start, _)) => {
            let (top, bottom): (Vec<_>, Vec<_>) =
                lines.into_iter().partition(|l| l.y1 <= start + 0.01);
            if !top.is_empty() && !bottom.is_empty() {
                cut(top, depth + 1, vertical_page, out);
                cut(bottom, depth + 1, vertical_page, out);
                return;
            }
            let mut all = top;
            all.extend(bottom);
            all
        }
        None => lines,
    };
    sort_block(&mut lines, vertical_page);
    out.push(lines);
}

fn sort_block(lines: &mut [Line], vertical_page: bool) {
    if vertical_page {
        lines.sort_by(|a, b| {
            b.x0.partial_cmp(&a.x0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.y0.partial_cmp(&b.y0).unwrap_or(std::cmp::Ordering::Equal))
        });
    } else {
        lines.sort_by(|a, b| {
            a.y0.partial_cmp(&b.y0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.x0.partial_cmp(&b.x0).unwrap_or(std::cmp::Ordering::Equal))
        });
    }
}

pub(crate) fn median_size(lines: &[Line]) -> f32 {
    let mut sizes: Vec<f32> = lines.iter().map(|l| l.size).collect();
    sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sizes.get(sizes.len() / 2).copied().unwrap_or(10.0).max(1.0)
}

/// The widest vertical strip of the block that no line touches, if it is wide
/// enough to be a column gutter. It has to be narrower than the gap that
/// separates the words of a line, because two columns may stand close.
pub(crate) fn vertical_gap(lines: &[Line], size: f32) -> Option<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = lines.iter().map(|l| (l.x0, l.x1)).collect();
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut best: Option<(f32, f32)> = None;
    let mut reach = f32::NEG_INFINITY;
    for (a, b) in spans {
        if a.is_finite() && reach.is_finite() && a - reach > 0.5 * size {
            let width = a - reach;
            if best.is_none_or(|(s, e)| width > e - s) {
                best = Some((reach, a));
            }
        }
        reach = reach.max(b);
    }
    best.filter(|(s, e)| {
        let min = lines.iter().map(|l| l.x0).fold(f32::INFINITY, f32::min);
        let max = lines.iter().map(|l| l.x1).fold(f32::NEG_INFINITY, f32::max);
        *s > min + 0.5 * size && *e < max - 0.5 * size
    })
}

/// The widest horizontal strip that no line touches, if it is tall enough to
/// separate a heading, a footnote or a paragraph.
fn horizontal_gap(lines: &[Line], size: f32) -> Option<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = lines.iter().map(|l| (l.y0, l.y1)).collect();
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut best: Option<(f32, f32)> = None;
    let mut reach = f32::NEG_INFINITY;
    for (a, b) in spans {
        if a.is_finite() && reach.is_finite() && a - reach > 0.8 * size {
            let width = a - reach;
            if best.is_none_or(|(s, e)| width > e - s) {
                best = Some((reach, a));
            }
        }
        reach = reach.max(b);
    }
    best
}

/// The paragraphs of one block.
pub fn paragraphs(block: &[Line]) -> Vec<String> {
    let mut out = Vec::new();
    let lines: Vec<&Line> = block.iter().filter(|l| !l.text.is_empty()).collect();
    if lines.is_empty() {
        return out;
    }
    if lines.iter().all(|l| l.vertical) {
        // A vertical block is one column; its characters are already in
        // reading order.
        let mut s = String::new();
        for l in &lines {
            join(&mut s, &l.text);
        }
        if !s.is_empty() {
            out.push(s);
        }
        return out;
    }

    let left = lines.iter().map(|l| l.x0).fold(f32::INFINITY, f32::min);
    let body = median_size_f(&lines.iter().map(|l| l.size).collect::<Vec<_>>());
    // The right edge is taken from lines that begin at the left margin: an
    // indented line is short because it starts a paragraph, not because the
    // text ends there.
    let mut right = lines
        .iter()
        .filter(|l| l.x0 <= left + 0.5 * body)
        .map(|l| l.x1)
        .fold(f32::NEG_INFINITY, f32::max);
    if !right.is_finite() {
        right = lines.iter().map(|l| l.x1).fold(f32::NEG_INFINITY, f32::max);
    }
    let typical = typical_step(&lines);
    let mut current = String::new();
    let mut prev: Option<&Line> = None;
    for line in &lines {
        match prev {
            None => current = line.text.clone(),
            Some(p) => {
                let mixed_direction = p.vertical != line.vertical;
                if mixed_direction || new_paragraph(p, line, left, right, body, typical) {
                    if !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                    }
                    current = line.text.clone();
                } else {
                    join(&mut current, &line.text);
                }
            }
        }
        prev = Some(line);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn median_size_f(sizes: &[f32]) -> f32 {
    let mut v = sizes.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.get(v.len() / 2).copied().unwrap_or(10.0).max(1.0)
}

/// The usual distance between the baselines of neighbouring lines.
fn typical_step(lines: &[&Line]) -> f32 {
    let mut steps = Vec::new();
    for pair in lines.windows(2) {
        let d = pair[1].baseline - pair[0].baseline;
        if d > 0.1 && d < 6.0 * pair[0].size.max(pair[1].size) {
            steps.push(d);
        }
    }
    if steps.is_empty() {
        return 0.0;
    }
    steps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    steps[steps.len() / 2]
}

fn new_paragraph(prev: &Line, cur: &Line, left: f32, right: f32, body: f32, typical: f32) -> bool {
    if (cur.size - prev.size).abs() > 0.12 * prev.size.max(cur.size) {
        return true;
    }
    if prev.size > body * 1.15 {
        // A heading is followed by something new.
        return true;
    }
    let step = cur.baseline - prev.baseline;
    if typical > 0.0 && step > 1.45 * typical {
        return true;
    }
    if prev.x1 < right - 0.9 * prev.size {
        return true;
    }
    if cur.x0 > left + 0.9 * cur.size {
        return true;
    }
    if normalize::starts_block(&cur.text) {
        return true;
    }
    false
}

fn join(p: &mut String, line: &str) {
    let t = line.trim();
    if t.is_empty() {
        return;
    }
    if p.is_empty() {
        p.push_str(t);
        return;
    }
    // A word broken at the end of a line: remove the hyphen, keep the word.
    let mut cur = p.trim_end().to_string();
    if (cur.ends_with('-') || cur.ends_with('‐') || cur.ends_with('‑'))
        && t.chars().next().is_some_and(|c| c.is_ascii_lowercase())
    {
        cur.pop();
        cur.push_str(t);
        *p = cur;
        return;
    }
    let a = cur.chars().next_back();
    let b = t.chars().next();
    let need_space = match (a, b) {
        (Some(a), Some(b)) => !(is_wide(a) || is_wide(b) || is_closing(b) || cur.ends_with(' ')),
        _ => false,
    };
    *p = cur;
    if need_space {
        p.push(' ');
    }
    p.push_str(t);
}
