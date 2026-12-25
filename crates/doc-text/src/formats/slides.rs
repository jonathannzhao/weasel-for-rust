// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Slides: pptx/pptm/ppsx. (odp is read with the ODF reader; ppt is binary.)
use super::archive::Archive;
use super::util::{decode_entities, decode_xml, Kind, Out};
use crate::{Error, Input, Progress, Text};
use quick_xml::events::Event;
use quick_xml::Reader;

pub fn pptx(input: &Input) -> Result<Text, Error> {
    if super::util::kind(input.bytes) != Kind::Zip {
        return super::content(input).unwrap_or_else(|| Err(Error::Damaged("pptx: not a zip".into())));
    }
    let mut archive = Archive::new(input.bytes)?;
    let mut slides: Vec<(u64, String)> = archive
        .names()
        .into_iter()
        .filter_map(|name| {
            let rest = name.strip_prefix("ppt/slides/slide")?;
            let number = rest.strip_suffix(".xml")?;
            number.parse::<u64>().ok().map(|n| (n, name))
        })
        .collect();
    if slides.is_empty() {
        // A presentation with no readable slide parts is empty, not another
        // format; going back to the content dispatcher here would loop.
        if archive.names().iter().any(|n| n == "ppt/presentation.xml") {
            return Ok(Text::default());
        }
        return super::from_zip(input);
    }
    slides.sort_by_key(|(n, _)| *n);
    let mut out = Out::new();
    out.pages = slides.len().min(u32::MAX as usize) as u32;
    for (i, (_, name)) in slides.iter().enumerate() {
        input.progress.go_on()?;
        input.progress.set(i, slides.len());
        let Some(bytes) = archive.read(name)? else { continue };
        slide_part(&bytes, &mut out, input.progress)?;
        out.end_para();
        if out.cut {
            break;
        }
    }
    Ok(out.finish())
}

fn slide_part(bytes: &[u8], out: &mut Out, progress: &Progress) -> Result<(), Error> {
    let decoded = decode_xml(bytes);
    let mut reader = Reader::from_reader(decoded.as_bytes());
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut in_text = 0usize;
    let mut field = 0usize;
    let mut events = 0usize;
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(_) => break,
        };
        events += 1;
        if events % 4096 == 0 {
            progress.go_on()?;
        }
        match event {
            Event::Start(e) => match e.name().as_ref() {
                "a:t" => in_text += 1,
                "a:fld" => field += 1,
                _ => {}
            },
            Event::Empty(e) => match e.name().as_ref() {
                "a:br" => out.end_line(),
                "a:tab" => out.space(),
                "a:p" | "a:tc" => out.end_line(),
                _ => {}
            },
            Event::End(e) => match e.name().as_ref() {
                "a:t" => in_text = in_text.saturating_sub(1),
                "a:fld" => field = field.saturating_sub(1),
                "a:p" | "a:tc" | "a:tr" => out.end_line(),
                _ => {}
            },
            Event::Text(e) => {
                if in_text > 0 && field == 0 {
                    out.push(&decode_entities(e.as_ref()));
                }
            }
            Event::CData(e) => {
                if in_text > 0 && field == 0 {
                    out.push(&e.as_ref());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}
