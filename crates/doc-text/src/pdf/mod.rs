// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! PDF.
//!
//! Reading is done by `hayro-syntax` (objects, streams, encryption, a broken
//! cross-reference table repaired from the objects themselves) and
//! `hayro-interpret` (content streams, fonts, CMaps, Type 3 glyphs). Both are
//! pure Rust and do the work a renderer needs; this module takes the glyphs
//! they produce and makes the lines and paragraphs of a document, because a
//! renderer has no notion of a paragraph, a column or a running head.
mod collect;
mod layout;
mod normalize;

use crate::{Error, Input, Text};
use hayro_interpret::InterpreterCache;
use hayro_interpret::hayro_syntax::{LoadPdfError, Pdf};
use rayon::prelude::*;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub fn read(input: &Input) -> Result<Text, Error> {
    let pdf = Pdf::new(input.bytes.to_vec()).map_err(load_error)?;
    let pages = pdf.pages();
    let count = pages.len();
    if count == 0 {
        return Ok(Text::default());
    }

    let raw = collect_pages(&pdf, count, input);
    if input.progress.go_on().is_err() {
        return Err(Error::Stopped);
    }

    // Text that no font could map to Unicode is not text but noise; the page
    // is then what a picture would be.
    let mut pictures = 0_usize;
    let mut usable = Vec::with_capacity(count);
    for page in &raw {
        let page = page.as_ref();
        let glyphs = page.map(|p| p.glyphs.len()).unwrap_or(0);
        let unmapped = page.map(|p| p.unmapped as usize).unwrap_or(0);
        let garbage = unmapped > glyphs;
        let empty = glyphs == 0;
        let picture = page
            .map(|p| garbage || (empty && p.picture_share >= 0.5))
            .unwrap_or(false);
        if picture {
            pictures += 1;
        }
        usable.push(!picture);
    }
    if pictures * 10 >= count * 9 {
        return Err(Error::Scanned(count as u32));
    }

    // Lines are made in parallel; the pages keep their order.
    let mut page_lines: Vec<Vec<layout::Line>> = raw
        .par_iter()
        .zip(usable.par_iter())
        .map(|(page, usable)| match page {
            Some(page) if *usable => layout::lines(page),
            _ => Vec::new(),
        })
        .collect();

    drop_repeated_margins(&mut page_lines, &raw, count);

    let vertical_page: Vec<bool> = raw
        .iter()
        .map(|p| {
            p.as_ref().is_some_and(|p| {
                let v = p.glyphs.iter().filter(|g| g.vertical).count();
                v * 2 >= p.glyphs.len() && v > 0
            })
        })
        .collect();

    let mut text = String::new();
    for (mut lines, vertical) in page_lines.into_iter().zip(vertical_page) {
        let blocks = if layout::content_in_order(&lines) {
            lines.sort_by_key(|l| l.sequence);
            vec![lines]
        } else {
            layout::blocks(lines, vertical)
        };
        for block in blocks {
            for paragraph in layout::paragraphs(&block) {
                if !paragraph.is_empty() {
                    text.push_str(&paragraph);
                    text.push('\n');
                }
            }
        }
    }
    input.progress.set(count, count);
    Ok(Text {
        text,
        pages: count as u32,
        pictures: pictures as u32,
        cut: false,
    })
}

fn load_error(error: LoadPdfError) -> Error {
    match error {
        LoadPdfError::Decryption(_) => Error::Locked,
        LoadPdfError::Invalid => Error::Damaged("the PDF could not be read".into()),
    }
}

/// Interprets every page, in parallel, with one font cache for each thread.
fn collect_pages(pdf: &Pdf, count: usize, input: &Input) -> Vec<Option<collect::RawPage>> {
    let mut raw: Vec<Option<collect::RawPage>> = (0..count).map(|_| None).collect();
    let threads = rayon::current_num_threads().clamp(1, count);
    let chunk = count.div_ceil(threads);
    let stopped = AtomicBool::new(false);
    let done = AtomicUsize::new(0);
    let pages = pdf.pages();

    rayon::scope(|scope| {
        let mut start = 0;
        for slice in raw.chunks_mut(chunk) {
            let len = slice.len();
            let page_slice = &pages[start..start + len];
            let stopped = &stopped;
            let done = &done;
            scope.spawn(move |_| {
                let cache = InterpreterCache::new();
                for (page, slot) in page_slice.iter().zip(slice.iter_mut()) {
                    if stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    if input.progress.go_on().is_err() {
                        stopped.store(true, Ordering::Relaxed);
                        break;
                    }
                    // These files come from strangers. A page that makes the
                    // interpreter panic is one page lost, not the document.
                    let result = catch_unwind(AssertUnwindSafe(|| collect::page(page, &cache)));
                    *slot = Some(result.unwrap_or_default());
                    let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                    input.progress.set(finished, count);
                }
            });
            start += len;
        }
    });
    raw
}

/// Running heads, feet and page numbers stand at the edges of many pages,
/// nearly the same on each. What repeats on a fair share of the pages is
/// decoration, not words, and is left out before the paragraphs are made.
fn drop_repeated_margins(
    pages: &mut [Vec<layout::Line>],
    raw: &[Option<collect::RawPage>],
    count: usize,
) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut keys: Vec<Vec<Option<String>>> = Vec::with_capacity(pages.len());
    for (lines, page) in pages.iter().zip(raw) {
        let height = page.as_ref().map(|p| p.height).unwrap_or(0.0);
        let mut page_keys = Vec::with_capacity(lines.len());
        for line in lines.iter() {
            let margin = height > 0.0 && (line.y1 <= height * 0.12 || line.y0 >= height * 0.88);
            let key = if margin {
                let key = normalize::margin_key(&line.text);
                if !key.is_empty() {
                    *seen.entry(key.clone()).or_insert(0) += 1;
                    Some(key)
                } else {
                    Some(String::new())
                }
            } else {
                None
            };
            page_keys.push(key);
        }
        keys.push(page_keys);
    }

    let enough = (count / 4).max(3);
    for ((lines, page_keys), page) in pages.iter_mut().zip(keys).zip(raw) {
        let height = page.as_ref().map(|p| p.height).unwrap_or(0.0);
        let mut keep = Vec::with_capacity(lines.len());
        for (line, key) in lines.drain(..).zip(page_keys) {
            let drop = normalize::is_number_line(&line.text)
                || match key {
                    Some(key) => {
                        let in_margin =
                            height > 0.0 && (line.y1 <= height * 0.12 || line.y0 >= height * 0.88);
                        in_margin
                            && (normalize::is_page_number(&line.text)
                                || (!key.is_empty() && *seen.get(&key).unwrap_or(&0) >= enough))
                    }
                    None => false,
                };
            if !drop {
                keep.push(line);
            }
        }
        *lines = keep;
    }
}
