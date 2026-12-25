// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The words of a document, whatever program has written it.
//!
//! The input method learns from what somebody has written. Nobody should have to know what a "plain text" is for that: he drops
//! his thesis, a folder, or a whole book on the window. This crate turns each of these into lines of running text.
//!
//! What is wanted is only what a person would read aloud: sentences, headings, table cells. Orders to TeX, addresses, program code,
//! page numbers and the like are left out. A line of the result is a paragraph: words that a page has divided between two
//! lines are whole again, because the words are what is learned.
//!
//! One interface for all formats: [`extract`]. A format is one entry of [`FORMATS`] and one function `fn(&Input) -> Result<Text, Error>`.
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

mod formats;
mod pdf;

/// Larger files are refused before they are read.
pub const MAX_BYTES: u64 = 1 << 30;
/// Characters kept of one document. What unpacks to more than that is cut, so that no file can fill the memory.
pub const MAX_CHARS: usize = 20_000_000;

/// What stands in a document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    /// Paragraphs, divided by '\n'.
    pub text: String,
    /// Pages, slides, sheets or chapters, 0 if the format has none.
    pub pages: u32,
    /// Pages that are only pictures, so that nothing could be read there.
    pub pictures: u32,
    /// More than [`MAX_CHARS`]; the rest is missing.
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The name does not end like that of any format we know, and it is no plain text either.
    Unknown,
    /// It wants a password.
    Locked,
    /// All of it is pictures: a scanned book. The number of its pages.
    Scanned(u32),
    /// Not what its name says, or damaged. For the log, in English.
    Damaged(String),
    TooLarge,
    Io(String),
    /// Somebody has said stop.
    Stopped,
}

/// How far it is, and whether it shall go on. Shared between threads.
#[derive(Default)]
pub struct Progress {
    done: AtomicU32,
    stop: AtomicBool,
}
impl Progress {
    /// 0 to 1000.
    pub fn done(&self) -> u32 {
        self.done.load(Ordering::Relaxed)
    }
    pub fn set(&self, done: usize, all: usize) {
        self.done.store((done * 1000 / all.max(1)).min(1000) as u32, Ordering::Relaxed);
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    /// To be asked at every page or chapter.
    pub fn go_on(&self) -> Result<(), Error> {
        if self.stop.load(Ordering::Relaxed) { Err(Error::Stopped) } else { Ok(()) }
    }
}

/// What a reader gets.
pub struct Input<'a> {
    pub bytes: &'a [u8],
    /// The ending of the name, in lower case, without the dot.
    pub ending: &'a str,
    pub progress: &'a Progress,
}

/// A kind of documents.
pub struct Format {
    /// For people: "PDF", "Word".
    pub name: &'static str,
    /// Endings of names, in lower case.
    pub endings: &'static [&'static str],
    pub read: fn(&Input) -> Result<Text, Error>,
}

/// All that can be read, the usual ones first.
pub static FORMATS: &[Format] = &[
    Format { name: "PDF", endings: &["pdf"], read: pdf::read },
    Format { name: "TXT", endings: &["txt"], read: formats::plain },
    Format { name: "Word", endings: &["docx", "docm", "dotx", "dotm"], read: formats::docx },
    Format { name: "Word 97", endings: &["doc", "dot", "wps"], read: formats::doc },
    Format { name: "Excel", endings: &["xlsx", "xlsm"], read: formats::sheets },
    Format { name: "Excel 97", endings: &["xls", "et"], read: formats::sheets },
    Format { name: "PowerPoint", endings: &["pptx", "pptm", "ppsx"], read: formats::pptx },
    Format { name: "PowerPoint 97", endings: &["ppt", "pps", "dps"], read: formats::ppt },
    Format { name: "Markdown", endings: &["md", "markdown", "mdx"], read: formats::markup },
    Format { name: "HTML", endings: &["html", "htm", "xhtml"], read: formats::html_file },
    Format { name: "EPUB", endings: &["epub"], read: formats::books },
    Format { name: "Text", endings: &["text", "log"], read: formats::plain },
    Format { name: "CSV", endings: &["csv", "tsv"], read: formats::plain },
    Format { name: "JSON", endings: &["json"], read: formats::plain },
    Format { name: "YAML", endings: &["yaml", "yml"], read: formats::plain },
    Format { name: "INI", endings: &["ini"], read: formats::plain },
    Format { name: "Subtitles", endings: &["srt", "ass", "ssa", "vtt", "lrc"], read: formats::plain },
    Format { name: "LaTeX", endings: &["tex", "ltx", "latex"], read: formats::markup },
    Format { name: "BibTeX", endings: &["bib"], read: formats::markup },
    Format { name: "Typst", endings: &["typ"], read: formats::markup },
    Format { name: "reStructuredText", endings: &["rst"], read: formats::markup },
    Format { name: "Org", endings: &["org"], read: formats::markup },
    Format { name: "AsciiDoc", endings: &["adoc"], read: formats::markup },
    Format { name: "Notebook", endings: &["ipynb"], read: formats::plain },
    Format { name: "RTF", endings: &["rtf"], read: formats::rtf },
    Format { name: "OpenDocument Text", endings: &["odt", "fodt"], read: formats::odt },
    Format { name: "OpenDocument Presentation", endings: &["odp"], read: formats::odp },
    Format { name: "OpenDocument Spreadsheet", endings: &["ods"], read: formats::sheets },
    Format { name: "MHTML", endings: &["mhtml", "mht"], read: formats::mail },
    Format { name: "Mail", endings: &["eml"], read: formats::mail },
    Format { name: "Evernote", endings: &["enex"], read: formats::mail },
    Format { name: "FictionBook", endings: &["fb2"], read: formats::books },
    Format { name: "Mobipocket", endings: &["mobi", "azw", "azw3", "prc"], read: formats::books },
    Format { name: "CHM", endings: &["chm"], read: formats::books },
];

fn ending(file: &Path) -> String {
    file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
/// Going by its name.
pub fn format_of(file: &Path) -> Option<&'static Format> {
    let ending = ending(file);
    FORMATS.iter().find(|f| f.endings.contains(&ending.as_str()))
}

/// Reads a document.
pub fn extract(file: &Path, progress: &Progress) -> Result<Text, Error> {
    let io = |e: std::io::Error| Error::Io(e.to_string());
    let size = std::fs::metadata(file).map_err(io)?.len();
    if size > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let bytes = std::fs::read(file).map_err(io)?;
    extract_bytes(&bytes, &ending(file), progress)
}
/// Is this a text, going by its beginning? Pictures and programs have zeros and other bytes that nobody can type.
fn is_text(bytes: &[u8]) -> bool {
    let start = &bytes[..bytes.len().min(1 << 16)];
    let wide = start.starts_with(b"\xff\xfe") || start.starts_with(b"\xfe\xff");
    !start.is_empty() && (wide || start.iter().all(|b| *b >= 0x20 || matches!(b, b'\t' | b'\n' | b'\r' | 0x0c)))
}
/// The same for the contents of a file, whose name ends like that.
pub fn extract_bytes(bytes: &[u8], ending: &str, progress: &Progress) -> Result<Text, Error> {
    let input = Input { bytes, ending, progress };
    let mut text = match FORMATS.iter().find(|f| f.endings.contains(&ending)) {
        Some(format) => (format.read)(&input)?,
        // a name that says nothing: a plain text, or nothing for us
        None if is_text(bytes) => formats::plain(&input)?,
        None => return Err(Error::Unknown),
    };
    if let Some((at, _)) = text.text.char_indices().nth(MAX_CHARS) {
        text.text.truncate(at);
        text.cut = true;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_name_that_says_nothing() {
        let read = |bytes: &[u8]| extract_bytes(bytes, "notes", &Progress::default()).map(|t| t.text.trim().to_string());
        assert_eq!(read("春暖花开".as_bytes()), Ok("春暖花开".into()));
        assert_eq!(read(b"\xb4\xba\xc5\xaf\xbb\xa8\xbf\xaa\xa3\xac\xc3\xe6\xb3\xaf\xb4\xf3\xba\xa3"), Ok("春暖花开，面朝大海".into()), "GBK");
        assert_eq!(read(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), Err(Error::Unknown));
        assert_eq!(read(b""), Err(Error::Unknown));
    }
}
