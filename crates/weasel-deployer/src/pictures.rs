// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The words of a scanned book, whose pages are nothing but pictures. Windows can draw the pages of a PDF, and it can read
//! printed characters; both run on this computer and send nothing anywhere. Which languages it can read depends on the
//! languages that are installed in Windows, so this can fail where everything else works.
use doc_text::{Error, Progress, Text};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapDecoder, BitmapEncoder};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::FileAccessMode;
use windows::Storage::Streams::{IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::WinRT::CreateRandomAccessStreamOnFile;
use windows::core::{HSTRING, Result};

/// Dots for an inch; below that small print is not recognized, above it only takes longer.
const DPI: f32 = 200.0;
/// Pages have sizes in 1/96 inch.
const UNIT: f32 = 96.0;

struct Apartment;
impl Apartment {
    fn enter() -> Apartment {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Apartment
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn engine() -> Option<OcrEngine> {
    // Chinese first: it reads the English words in between as well, the other way round it does not
    let chinese = ["zh-Hans-CN", "zh-Hans", "zh-Hant-TW", "zh-Hant-HK"].into_iter().find_map(|tag| {
        let l = Language::CreateLanguage(&HSTRING::from(tag)).ok()?;
        OcrEngine::IsLanguageSupported(&l).ok()?.then(|| OcrEngine::TryCreateFromLanguage(&l).ok())?
    });
    chinese.or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
}

fn open(file: &Path) -> Result<PdfDocument> {
    let stream: IRandomAccessStream = unsafe { CreateRandomAccessStreamOnFile(&HSTRING::from(file.as_os_str()), FileAccessMode::Read.0 as u32)? };
    PdfDocument::LoadFromStreamAsync(&stream)?.join()
}

/// The lines of one page.
fn page(document: &PdfDocument, engine: &OcrEngine, number: u32) -> Result<Vec<(String, f32)>> {
    let page = document.GetPage(number)?;
    let size = page.Size()?;
    let most = OcrEngine::MaxImageDimension()? as f32;
    let scale = (DPI / UNIT).min(most / size.Width.max(size.Height).max(1.0));
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth((size.Width * scale) as u32)?;
    options.SetDestinationHeight((size.Height * scale) as u32)?;
    // a picture that is thrown away at once need not be made small
    options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
    let bitmap = BitmapDecoder::CreateAsync(&stream)?.join()?.GetSoftwareBitmapAsync()?.join()?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut end = 0.0f32;
        for word in line.Words()? {
            let b = word.BoundingRect()?;
            end = end.max(b.X + b.Width);
        }
        lines.push((String::from_utf16_lossy(&line.Text()?), end / (size.Width * scale)));
    }
    Ok(lines)
}

/// Between Chinese characters there are no spaces, but the engine puts one after each.
fn without_gaps(line: &str) -> String {
    let wide = |c: char| ('\u{2e80}'..='\u{9fff}').contains(&c) || ('\u{f900}'..='\u{ffef}').contains(&c) || ('\u{2010}'..='\u{2030}').contains(&c);
    let c: Vec<char> = line.chars().collect();
    let keep = |&i: &usize| c[i] != ' ' || !(i > 0 && wide(c[i - 1]) || c.get(i + 1).is_some_and(|n| wide(*n)));
    let line: String = (0..c.len()).filter(keep).map(|i| c[i]).collect();
    // letters that stand far apart come one by one: u s e s
    let single = |w: &&&str| w.len() == 1 && w.bytes().all(|b| b.is_ascii_lowercase());
    let words: Vec<&str> = line.split(' ').collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < words.len() {
        let n = words[i..].iter().take_while(single).count();
        let n = if n >= 3 { n } else { 1 };
        out.push(words[i..i + n].concat());
        i += n;
    }
    out.join(" ")
}
/// Lines that reach the right edge go on in the next one.
fn paragraphs(lines: &[(String, f32)]) -> String {
    let edge = lines.iter().map(|l| l.1).fold(0.0, f32::max);
    let mut out = String::new();
    for (text, end) in lines {
        let text = without_gaps(text.trim());
        // the number of the page, or a line
        if text.chars().filter(|c| c.is_alphabetic()).count() == 0 {
            continue;
        }
        if out.ends_with(|c: char| c.is_ascii_alphanumeric()) && text.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            out.push(' ');
        }
        out.push_str(&text);
        if *end < edge - 0.06 {
            out.push('\n');
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Reads all pages of a PDF as pictures.
pub fn read(file: &Path, progress: &Progress) -> std::result::Result<Text, Error> {
    // WinRT PDF rendering and OCR require Windows 10+; degrade cleanly on Windows 7.
    if !win7_compat::has_winrt() {
        return Err(Error::Scanned(0));
    }
    let failed = |e: windows::core::Error| Error::Damaged(format!("pictures: {e}"));
    let count = std::thread::scope(|s| {
        let ask = s.spawn(|| {
            let _here = Apartment::enter();
            engine().ok_or(Error::Scanned(0))?;
            open(file).and_then(|d| d.PageCount()).map_err(failed)
        });
        ask.join().unwrap_or(Err(Error::Scanned(0)))
    })?;
    // each page takes a core for a moment; the user goes on with his work meanwhile
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8);
    let (next, done) = (AtomicU32::new(0), AtomicUsize::new(0));
    let pages: Mutex<Vec<(u32, String)>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..threads.min(count as usize) {
            s.spawn(|| {
                let _here = Apartment::enter();
                let (Some(engine), Ok(document)) = (engine(), open(file)) else { return };
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= count || progress.go_on().is_err() {
                        break;
                    }
                    // a page that cannot be read is one page less
                    if let Ok(lines) = page(&document, &engine, i)
                        && let Ok(mut all) = pages.lock()
                    {
                        all.push((i, paragraphs(&lines)));
                    }
                    progress.set(done.fetch_add(1, Ordering::Relaxed) + 1, count as usize);
                }
            });
        }
    });
    progress.go_on()?;
    let mut pages = pages.into_inner().unwrap_or_default();
    pages.sort();
    let text: String = pages.into_iter().map(|p| p.1).collect();
    match text.trim().is_empty() {
        true => Err(Error::Scanned(count)),
        false => Ok(Text { text, pages: count, pictures: 0, cut: false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_become_paragraphs() {
        assert_eq!(without_gaps("The test u s e s it"), "The test uses it");
        assert_eq!(without_gaps("春 暖 花 开 ， Hello World 你 好"), "春暖花开，Hello World你好");
        let l = |t: &str, end: f32| (t.to_string(), end);
        let page = [l("春 天 来 了 的 时", 0.9), l("候", 0.2), l("12", 0.5), l("the quick", 0.88), l("fox", 0.3)];
        assert_eq!(paragraphs(&page), "春天来了的时候\nthe quick fox\n");
    }
}
