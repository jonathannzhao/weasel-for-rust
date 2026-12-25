// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Everything but PDF, one family of formats per file.
use crate::{Error, Input, Text};
use util::Kind;

pub mod archive;
pub mod binary;
pub mod books;
pub mod html;
pub mod mail;
pub mod markup;
pub mod mobi;
pub mod plain;
pub mod sheets;
pub mod slides;
pub mod util;
pub mod word;

// The names in FORMATS. Every family dispatches on the ending, because a
// subtitle is not a spreadsheet even when both are plain bytes.
pub use binary::{doc, ppt};
pub use books::read as books;
pub use html::read as html_file;
pub use mail::read as mail;
pub use markup::read as markup;
pub use plain::read as plain;
pub use sheets::read as sheets;
pub use slides::pptx;
pub use word::{docx, odp, odt, rtf};

/// What a reader falls back to when the name lied about the contents.
///
/// `None` means "the bytes are plain text, or too little to tell"; the caller
/// knows whether that should be read as its own markup or refused.
pub fn content(input: &Input) -> Option<Result<Text, Error>> {
    match util::kind(input.bytes) {
        Kind::Zip => Some(from_zip(input)),
        Kind::Compound => Some(from_compound(input)),
        Kind::Rtf => Some(word::rtf(input)),
        Kind::Html => Some(html::read(input)),
        Kind::Xml => from_xml(input),
        Kind::Palm => Some(books::read(input)),
        _ => None,
    }
}

pub fn from_zip(input: &Input) -> Result<Text, Error> {
    let mut archive = archive::Archive::new(input.bytes)?;
    let names = archive.names();
    let has = |name: &str| names.iter().any(|n| n == name);
    if has("word/document.xml") {
        return word::docx(input);
    }
    if has("ppt/presentation.xml") || names.iter().any(|n| n.starts_with("ppt/slides/slide")) {
        return slides::pptx(input);
    }
    if has("xl/workbook.xml") {
        return sheets::read(input);
    }
    if has("META-INF/container.xml") {
        return books::epub(input);
    }
    if let Some(mime) = archive.read("mimetype")? {
        let mime = String::from_utf8_lossy(&mime).to_ascii_lowercase();
        if mime.contains("epub") {
            return books::epub(input);
        }
        if mime.contains("spreadsheet") && has("content.xml") {
            return sheets::read(input);
        }
        if mime.contains("presentation") && has("content.xml") {
            return word::odp(input);
        }
        if mime.contains("text") && has("content.xml") {
            return word::odt(input);
        }
    }
    if has("content.xml") {
        // An ODF file without a mimetype member (some tools omit it).
        return word::odt(input);
    }
    Err(Error::Damaged("zip: no document inside".into()))
}

pub fn from_compound(input: &Input) -> Result<Text, Error> {
    let c = cfb::OpenOptions::new()
        .open_with(std::io::Cursor::new(input.bytes))
        .map_err(|e| Error::Damaged(format!("compound: {e}")))?;
    if c.exists("EncryptedPackage") || c.exists("EncryptionInfo") {
        return Err(Error::Locked);
    }
    if c.is_stream("WordDocument") {
        return binary::doc(input);
    }
    if c.is_stream("PowerPoint Document") {
        return binary::ppt(input);
    }
    if c.is_stream("Workbook") || c.is_stream("Book") {
        return sheets::read(input);
    }
    Err(Error::Damaged("compound: no document inside".into()))
}

fn from_xml(input: &Input) -> Option<Result<Text, Error>> {
    let head = util::decode_xml(&input.bytes[..input.bytes.len().min(8192)]);
    let lower = head.to_ascii_lowercase();
    if lower.contains("<office:document") {
        return Some(word::odt(input));
    }
    if lower.contains("<fictionbook") {
        return Some(books::fb2(input));
    }
    if lower.contains("<en-export") {
        return Some(mail::enex(input));
    }
    None
}
