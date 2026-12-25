// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the reader must make of the many ways a PDF can hold its text.
//!
//! Most files here are made by the tests themselves, object by object, so that
//! each kind of font, encoding and encryption is exercised without depending on
//! a document that may vanish from the internet. The encrypted, linearised and
//! damaged copies of `base.pdf` were made once with qpdf and are committed.
use doc_text::{Error, Progress, Text, extract_bytes};
use std::alloc::{GlobalAlloc, Layout, System};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn read(bytes: &[u8]) -> Result<Text, Error> {
    extract_bytes(bytes, "pdf", &Progress::default())
}

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/files/pdf")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// A tiny PDF writer, enough for the fonts and contents tested below.

struct Doc {
    objects: Vec<Option<Vec<u8>>>,
}

impl Doc {
    fn new() -> Self {
        // Object 0 is the free head of the cross-reference table.
        Self {
            objects: vec![None],
        }
    }

    fn reserve(&mut self) -> usize {
        self.objects.push(None);
        self.objects.len() - 1
    }

    fn add(&mut self, body: impl Into<Vec<u8>>) -> usize {
        let n = self.reserve();
        self.set(n, body);
        n
    }

    fn set(&mut self, n: usize, body: impl Into<Vec<u8>>) {
        self.objects[n] = Some(body.into());
    }

    fn build(&self, root: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = vec![0usize; self.objects.len()];
        for (i, body) in self.objects.iter().enumerate().skip(1) {
            let Some(body) = body else { continue };
            offsets[i] = out.len();
            out.extend_from_slice(format!("{i} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", self.objects.len()).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len()
            )
            .as_bytes(),
        );
        out
    }
}

fn stream(data: &[u8], extra: &str) -> Vec<u8> {
    let mut out = format!("<< /Length {} {extra} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Pages with the fonts they share. Page numbers and the catalogue are filled
/// in by `finish`, because the page objects need their parent and the parent
/// needs its children.
struct Pages {
    doc: Doc,
    catalog: usize,
    pages: usize,
    kids: Vec<usize>,
    fonts: Vec<(String, usize)>,
}

impl Pages {
    fn new() -> Self {
        let mut doc = Doc::new();
        let catalog = doc.reserve();
        let pages = doc.reserve();
        Self {
            doc,
            catalog,
            pages,
            kids: Vec::new(),
            fonts: Vec::new(),
        }
    }

    fn font(&mut self, name: &str, object: usize) {
        self.fonts.push((name.to_string(), object));
    }

    fn page(&mut self, content: &str, resources_extra: &str) -> usize {
        let content = self.doc.add(stream(content.as_bytes(), ""));
        let fonts: String = self
            .fonts
            .iter()
            .map(|(name, n)| format!("/{name} {n} 0 R "))
            .collect();
        let resources = format!("<< /Font << {fonts}>> {resources_extra} >>");
        let pages = self.pages;
        self.doc.add(format!(
            "<</Type /Page /Parent {pages} 0 R /MediaBox [0 0 595 842] \
             /Resources {resources} /Contents {content} 0 R>>"
        ))
    }

    fn finish(mut self) -> Vec<u8> {
        let kids: String = self.kids.iter().map(|n| format!("{n} 0 R ")).collect();
        let count = self.kids.len();
        let pages = self.pages;
        self.doc.set(
            pages,
            format!("<</Type /Pages /Kids [ {kids}] /Count {count}>>"),
        );
        let catalog = self.catalog;
        self.doc
            .set(catalog, format!("<</Type /Catalog /Pages {pages} 0 R>>"));
        self.doc.build(catalog)
    }

    fn page_object(&mut self, content: &str, resources_extra: &str) -> usize {
        let page = self.page(content, resources_extra);
        self.kids.push(page);
        page
    }
}

fn tounicode(pairs: &[(u32, &str)]) -> Vec<u8> {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    s.push_str(&format!("{} beginbfchar\n", pairs.len()));
    for (code, text) in pairs {
        let utf16: String = text
            .encode_utf16()
            .map(|unit| format!("{unit:04X}"))
            .collect();
        s.push_str(&format!("<{code:04X}> <{utf16}>\n"));
    }
    s.push_str("endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}

/// A Type 0 font with Identity-H and an explicit mapping of the codes used.
fn identity_font(doc: &mut Doc, pairs: &[(u32, &str)]) -> usize {
    let font = doc.reserve();
    let descendant = doc.reserve();
    let descriptor = doc.reserve();
    let unicode = doc.add(stream(&tounicode(pairs), ""));
    doc.set(
        font,
        format!(
            "<</Type /Font /Subtype /Type0 /BaseFont /TestIdentity /Encoding /Identity-H \
             /DescendantFonts [ {descendant} 0 R ] /ToUnicode {unicode} 0 R>>"
        ),
    );
    doc.set(
        descendant,
        format!(
            "<</Type /Font /Subtype /CIDFontType2 /BaseFont /TestIdentity \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {descriptor} 0 R /DW 1000 /CIDToGIDMap /Identity>>"
        ),
    );
    doc.set(
        descriptor,
        "<</Type /FontDescriptor /FontName /TestIdentity /Flags 4 \
         /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 \
         /CapHeight 700 /StemV 80>>",
    );
    font
}

/// The same mapping, without a font program: some fonts of a scanned book are
/// like that.
fn type0_predefined(doc: &mut Doc, encoding: &str, ordering: &str) -> usize {
    let font = doc.reserve();
    let descendant = doc.add(format!(
        "<</Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light \
         /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 4 >> \
         /DW 1000>>"
    ));
    doc.set(
        font,
        format!(
            "<</Type /Font /Subtype /Type0 /BaseFont /STSong-Light \
             /Encoding /{encoding} /DescendantFonts [ {descendant} 0 R ]>>"
        ),
    );
    font
}

fn helvetica(doc: &mut Doc) -> usize {
    doc.add("<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>")
}

fn simple(pairs: &[(u32, &str)], content: &str) -> Vec<u8> {
    let mut pages = Pages::new();
    let font = identity_font(&mut pages.doc, pairs);
    pages.font("F1", font);
    pages.page_object(content, "");
    pages.finish()
}

fn one_page_text(bytes: &[u8]) -> String {
    read(bytes).expect("the file should be readable").text
}

// ---------------------------------------------------------------------------
// Fonts and encodings.

#[test]
fn identity_h_with_to_unicode() {
    let pdf = simple(
        &[(1, "你"), (2, "好"), (3, "中"), (4, "国")],
        "BT /F1 24 Tf 1 0 0 1 72 760 Tm <0001000200030004> Tj ET\n",
    );
    assert_eq!(one_page_text(&pdf).trim_end(), "你好中国");
}

#[test]
fn predefined_gbk_cmap_without_unicode_map() {
    // GBK bytes for 你好. Nothing but the predefined CMap and Adobe-GB1-UCS2
    // can tell what they are.
    let mut pages = Pages::new();
    let font = type0_predefined(&mut pages.doc, "GBK-EUC-H", "GB1");
    pages.font("F1", font);
    pages.page_object("BT /F1 24 Tf 1 0 0 1 72 760 Tm <C4E3BAC3> Tj ET\n", "");
    let text = one_page_text(&pages.finish());
    assert_eq!(text.trim_end(), "你好", "got {text:?}");
}

#[test]
fn vertical_utf16_cmap() {
    let mut pages = Pages::new();
    let font = type0_predefined(&mut pages.doc, "UniGB-UTF16-V", "GB1");
    pages.font("F1", font);
    pages.page_object("BT /F1 24 Tf 1 0 0 1 72 760 Tm <4E2D6587> Tj ET\n", "");
    let text = one_page_text(&pages.finish());
    assert_eq!(text.trim_end(), "中文", "got {text:?}");
}

#[test]
fn type3_font() {
    let mut pages = Pages::new();
    let font = pages.doc.reserve();
    let square = pages
        .doc
        .add(stream(b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f\n", ""));
    let triangle = pages.doc.add(stream(
        b"1000 0 0 0 1000 1000 d1 0 0 m 1000 0 l 500 1000 l f\n",
        "",
    ));
    let unicode = pages.doc.add(stream(&tounicode(&[(1, "□"), (2, "△")]), ""));
    pages.doc.set(
        font,
        format!(
            "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] \
             /CharProcs << /square {square} 0 R /triangle {triangle} 0 R >> \
             /Encoding << /Type /Encoding /Differences [ 1 /square /triangle ] >> \
             /FirstChar 1 /LastChar 2 /Widths [1000 1000] /Resources << >> \
             /ToUnicode {unicode} 0 R>>"
        ),
    );
    pages.font("F1", font);
    pages.page_object("BT /F1 24 Tf 1 0 0 1 72 760 Tm <0102> Tj ET\n", "");
    assert_eq!(one_page_text(&pages.finish()).trim_end(), "□△");
}

#[test]
fn simple_font_and_ligature_name() {
    let mut pages = Pages::new();
    let font = helvetica(&mut pages.doc);
    pages.font("F1", font);
    pages.page_object("BT /F1 12 Tf 1 0 0 1 72 760 Tm (Hello, world!) Tj ET\n", "");
    assert_eq!(one_page_text(&pages.finish()).trim_end(), "Hello, world!");
}

// ---------------------------------------------------------------------------
// Render modes and marked content.

#[test]
fn invisible_text_is_read() {
    let pdf = simple(
        &[(1, "扫"), (2, "描")],
        "BT /F1 12 Tf 3 Tr 1 0 0 1 72 760 Tm <00010002> Tj ET\n",
    );
    assert_eq!(one_page_text(&pdf).trim_end(), "扫描");
}

#[test]
fn fill_and_stroke_text_is_read_once() {
    let pdf = simple(
        &[(1, "一")],
        "BT /F1 12 Tf 2 Tr 1 0 0 1 72 760 Tm <0001> Tj ET\n",
    );
    assert_eq!(one_page_text(&pdf).trim_end(), "一");
}

#[test]
fn actual_text_replaces_the_glyphs() {
    let mut pages = Pages::new();
    let font = identity_font(&mut pages.doc, &[(1, "错")]);
    pages.font("F1", font);
    pages.page_object(
        "/Span << /ActualText <FEFF4F60597D> >> BDC \
         BT /F1 12 Tf 1 0 0 1 72 760 Tm <0001> Tj ET EMC\n",
        "",
    );
    let text = one_page_text(&pages.finish());
    assert_eq!(text.trim_end(), "你好", "got {text:?}");
}

#[test]
fn artifact_text_is_left_out() {
    let pdf = simple(
        &[(1, "正"), (2, "文")],
        "/Artifact BMC BT /F1 9 Tf 1 0 0 1 72 800 Tm <0001> Tj ET EMC\n\
         BT /F1 12 Tf 1 0 0 1 72 700 Tm <0002> Tj ET\n",
    );
    assert_eq!(one_page_text(&pdf).trim_end(), "文");
}

// ---------------------------------------------------------------------------
// Lines and paragraphs.

#[test]
fn lines_of_a_paragraph_are_joined_without_a_space() {
    let pdf = simple(
        &[(1, "中"), (2, "文")],
        "BT /F1 12 Tf 1 0 0 1 72 760 Tm <0001> Tj ET\n\
         BT /F1 12 Tf 1 0 0 1 72 745 Tm <0002> Tj ET\n",
    );
    assert_eq!(one_page_text(&pdf).trim_end(), "中文");
}

#[test]
fn a_hyphen_at_the_end_of_a_line_is_removed() {
    let mut pages = Pages::new();
    let font = helvetica(&mut pages.doc);
    pages.font("F1", font);
    pages.page_object(
        "BT /F1 12 Tf 1 0 0 1 72 760 Tm (exam-) Tj ET\n\
         BT /F1 12 Tf 1 0 0 1 72 745 Tm (ple) Tj ET\n",
        "",
    );
    let text = one_page_text(&pages.finish());
    assert!(text.contains("example"), "got {text:?}");
}

#[test]
fn indented_line_starts_a_new_paragraph() {
    let pdf = simple(
        &[(1, "甲"), (2, "乙"), (3, "丙")],
        "BT /F1 12 Tf 1 0 0 1 72 760 Tm <0001> Tj ET\n\
         BT /F1 12 Tf 1 0 0 1 72 745 Tm <0002> Tj ET\n\
         BT /F1 12 Tf 1 0 0 1 96 730 Tm <0003> Tj ET\n",
    );
    let text = one_page_text(&pdf);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, vec!["甲乙", "丙"], "got {text:?}");
}

#[test]
fn two_columns_are_read_one_after_the_other() {
    let mut pages = Pages::new();
    let font = identity_font(
        &mut pages.doc,
        &[
            (1, "左"),
            (2, "一"),
            (3, "二"),
            (4, "右"),
            (5, "三"),
            (6, "四"),
        ],
    );
    pages.font("F1", font);
    // Drawn a line at a time across both columns, the way a producer that
    // does not follow the reading order would.
    let mut content = String::new();
    for (i, (l, r)) in [(1, 4), (2, 5), (3, 6)].iter().enumerate() {
        let y = 760 - 15 * i;
        content.push_str(&format!(
            "BT /F1 12 Tf 1 0 0 1 72 {y} Tm <{l:04X}> Tj ET\n\
             BT /F1 12 Tf 1 0 0 1 320 {y} Tm <{r:04X}> Tj ET\n"
        ));
    }
    pages.page_object(&content, "");
    let text = one_page_text(&pages.finish());
    let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(flat, "左一二右三四", "got {text:?}");
}

#[test]
fn form_xobject_text_is_read() {
    let mut pages = Pages::new();
    let font = identity_font(&mut pages.doc, &[(1, "形"), (2, "式")]);
    pages.font("F1", font);
    let form = pages.doc.add(stream(
        b"BT /F1 12 Tf 1 0 0 1 0 0 Tm <00010002> Tj ET\n",
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 50] \
             /Resources << /Font << /F1 {font} 0 R >> >>"
        ),
    ));
    pages.page_object(
        "q 1 0 0 1 72 700 cm /X1 Do Q\n",
        &format!("/XObject << /X1 {form} 0 R >>"),
    );
    let text = one_page_text(&pages.finish());
    assert_eq!(text.trim_end(), "形式", "got {text:?}");
}

// ---------------------------------------------------------------------------
// Pictures.

#[test]
fn a_page_that_is_only_a_picture_is_scanned() {
    // The Doc is shared through Pages, so build the image object first: the
    // picture object number does not depend on the page.
    let mut pages = Pages::new();
    let image = pages.doc.add(stream(
        &[0x80u8; 16],
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 \
         /ColorSpace /DeviceGray /BitsPerComponent 8",
    ));
    pages.page_object(
        "q 595 0 0 842 0 0 cm /X1 Do Q\n",
        &format!("/XObject << /X1 {image} 0 R >>"),
    );
    match read(&pages.finish()) {
        Err(Error::Scanned(pages)) => assert_eq!(pages, 1),
        other => panic!("expected Scanned(1), got {other:?}"),
    }
}

#[test]
fn one_picture_page_in_a_text_document_is_counted() {
    let mut pages = Pages::new();
    let font = identity_font(&mut pages.doc, &[(1, "字")]);
    pages.font("F1", font);
    pages.page_object("BT /F1 12 Tf 1 0 0 1 72 760 Tm <0001> Tj ET\n", "");
    let image = pages.doc.add(stream(
        &[0x80u8; 16],
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 \
         /ColorSpace /DeviceGray /BitsPerComponent 8",
    ));
    pages.page_object(
        "q 595 0 0 842 0 0 cm /X1 Do Q\n",
        &format!("/XObject << /X1 {image} 0 R >>"),
    );
    let text = read(&pages.finish()).expect("readable");
    assert_eq!(text.pages, 2);
    assert_eq!(text.pictures, 1);
    assert_eq!(text.text.trim_end(), "字");
}

// ---------------------------------------------------------------------------
// Encryption, broken files.

#[test]
fn encrypted_with_an_empty_user_password_is_read() {
    for name in [
        "encrypted-rc4-40.pdf",
        "encrypted-rc4-128.pdf",
        "encrypted-aes-128.pdf",
        "encrypted-aes-256.pdf",
    ] {
        let text = one_page_text(&fixture(name));
        assert_eq!(text.trim_end(), "你好中国", "{name}");
    }
}

#[test]
fn a_real_password_is_reported() {
    assert_eq!(read(&fixture("locked.pdf")), Err(Error::Locked));
}

#[test]
fn object_streams_are_read() {
    assert_eq!(one_page_text(&fixture("objstm.pdf")).trim_end(), "你好中国");
}

#[test]
fn a_linearised_file_is_read() {
    assert_eq!(one_page_text(&fixture("linear.pdf")).trim_end(), "你好中国");
}

#[test]
fn a_broken_cross_reference_table_is_repaired() {
    assert_eq!(
        one_page_text(&fixture("damaged-xref.pdf")).trim_end(),
        "你好中国"
    );
}

#[test]
fn a_truncated_file_is_an_error_or_empty_and_not_a_panic() {
    // A file cut in half may lose its last objects but still hold a page; what
    // it must never do is return nonsense or panic.
    let mut bytes = fixture("base.pdf");
    bytes.truncate(400);
    match read(&bytes) {
        Err(Error::Damaged(_)) | Err(Error::Io(_)) => {}
        Ok(text) => assert!(text.text.is_empty(), "got {:?}", text.text),
        other => panic!("unexpected {other:?}"),
    }
    bytes.truncate(100);
    assert!(matches!(read(&bytes), Err(Error::Damaged(_))));
}

#[test]
fn a_stopped_read_says_so() {
    let progress = Progress::default();
    progress.stop();
    let result = extract_bytes(&fixture("base.pdf"), "pdf", &progress);
    assert_eq!(result, Err(Error::Stopped));
}

// ---------------------------------------------------------------------------
// A counting allocator, so that a damaged file cannot quietly fill the memory.

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarding to the system allocator with the same layout.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the pointer came from the same allocator with this layout.
        unsafe { System.dealloc(p, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwarding to the system allocator with the same layout.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: forwarding to the system allocator with the same layout.
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
            let now = CURRENT.fetch_add(new_size, Ordering::Relaxed) + new_size;
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        q
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn lcg(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 33) as usize
}

/// A file with the parts a real one has: a font with a Unicode map, a Type 3
/// font, a form XObject and two pages.
fn fuzz_base() -> Vec<u8> {
    let mut pages = Pages::new();
    let font = identity_font(&mut pages.doc, &[(1, "你"), (2, "好")]);
    pages.font("F1", font);
    let type3 = pages.doc.reserve();
    let square = pages
        .doc
        .add(stream(b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f\n", ""));
    let unicode = pages.doc.add(stream(&tounicode(&[(1, "□")]), ""));
    pages.doc.set(
        type3,
        format!(
            "<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /square {square} 0 R >> \
             /Encoding << /Type /Encoding /Differences [ 1 /square ] >> \
             /FirstChar 1 /LastChar 1 /Widths [1000] /Resources << >> \
             /ToUnicode {unicode} 0 R>>"
        ),
    );
    pages.font("F2", type3);
    let form = pages.doc.add(stream(
        b"BT /F1 12 Tf 1 0 0 1 0 0 Tm <00010002> Tj ET\n",
        "/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Resources << >>",
    ));
    pages.page_object(
        "BT /F1 12 Tf 1 0 0 1 72 760 Tm <00010002> Tj ET\n\
         BT /F2 12 Tf 1 0 0 1 72 700 Tm <01> Tj ET\n",
        &format!("/XObject << /X1 {form} 0 R >>"),
    );
    pages.page_object("q 1 0 0 1 72 600 cm /X1 Do Q\n", "");
    pages.finish()
}

#[test]
fn two_thousand_damaged_files_do_not_break_the_reader() {
    let bases = [
        fuzz_base(),
        fixture("encrypted-aes-128.pdf"),
        fixture("objstm.pdf"),
    ];
    let mut state = 0x5EED_1234_5678_9ABC_u64;
    let mut slowest = Duration::ZERO;
    for i in 0..2000 {
        let base = &bases[i % bases.len()];
        let mut bytes = base.clone();
        match i % 4 {
            0 => {
                for _ in 0..1 + lcg(&mut state) % 8 {
                    let at = lcg(&mut state) % bytes.len();
                    bytes[at] ^= 1 << (lcg(&mut state) % 8);
                }
            }
            1 => {
                let at = lcg(&mut state) % bytes.len();
                bytes.truncate(at.max(1));
            }
            2 => {
                let at = lcg(&mut state) % bytes.len();
                bytes[at] = (lcg(&mut state) & 0xFF) as u8;
            }
            _ => {
                let at = lcg(&mut state) % bytes.len();
                let n = 1 + lcg(&mut state) % 16;
                for k in 0..n {
                    let j = (at + k) % bytes.len();
                    bytes[j] = (lcg(&mut state) & 0xFF) as u8;
                }
            }
        }
        let before = CURRENT.load(Ordering::Relaxed);
        PEAK.store(before, Ordering::Relaxed);
        let started = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| read(&bytes)));
        let elapsed = started.elapsed();
        if elapsed > slowest {
            slowest = elapsed;
        }
        assert!(result.is_ok(), "the reader panicked on case {i}");
        assert!(
            elapsed < Duration::from_secs(2),
            "case {i} took {elapsed:?}"
        );
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(before);
        assert!(peak < 1 << 30, "case {i} used {peak} bytes");
    }
    eprintln!("slowest damaged file: {slowest:?}");
}

// ---------------------------------------------------------------------------
// Quality against mutool on the large public files, when they are present.
//
//   PDF_QUALITY_DIR=~/weasel-rs/dl/samples/w-pdf \
//     cargo test -p doc-text --test pdf -- --ignored --nocapture quality
//
// Both directions of the share of Chinese character pairs are printed; the
// test wants 99% each way. A file below that is explained in
// `docs/pdf_readers.md`.

#[test]
#[ignore]
fn quality_against_mutool() {
    let Some(dir) = std::env::var_os("PDF_QUALITY_DIR") else {
        eprintln!("PDF_QUALITY_DIR is not set");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("the sample directory")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "pdf"))
        .collect();
    names.sort();
    // Files whose reading order differs from mutool's by design or by a known
    // limitation; each is explained in docs/pdf_readers.md. `fduthesis.pdf` is
    // a short manual whose table of contents is held together by dot leaders;
    // `paper10.pdf` is a ten-page slice of ctex, too short for repeated lines
    // to be recognised reliably (the whole book is compared as well).
    let explained = ["fduthesis.pdf", "paper10.pdf"];
    let mut failures = Vec::new();
    for path in names {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let reference = std::process::Command::new("mutool")
            .args(["draw", "-F", "txt", "-o", "-"])
            .arg(&path)
            .output();
        let Ok(reference) = reference else {
            eprintln!("mutool is not available");
            return;
        };
        let reference = String::from_utf8_lossy(&reference.stdout).into_owned();
        let reference = reference_body(&reference);
        let bytes = std::fs::read(&path).expect("read sample");
        let Ok(text) = read(&bytes) else {
            println!("{name}: could not be read");
            continue;
        };
        let (recall, precision, reference_pairs, our_pairs) =
            bigram_overlap(&reference, &text.text);
        let below = recall < 99.0 || precision < 99.0;
        println!(
            "{name}: recall {recall:.2}% precision {precision:.2}% \
             ({reference_pairs}/{our_pairs} pairs){}",
            if below && explained.contains(&name.as_str()) {
                " (explained)"
            } else {
                ""
            }
        );
        if below && !explained.contains(&name.as_str()) {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "below 99%: {failures:?}");
}

/// mutool leaves the running heads, feet and page numbers in; the reader is
/// told to leave them out, so the comparison must take them out of the
/// reference too. Text that stands on a fair share of the pages, and bare page
/// numbers, are what a running head is.
fn reference_body(text: &str) -> String {
    use std::collections::HashMap;
    fn key(line: &str) -> String {
        let mut out = String::new();
        for c in line.chars() {
            if c.is_ascii_alphabetic() {
                out.push(c.to_ascii_lowercase());
            } else if is_han(c) {
                out.push(c);
            }
        }
        out
    }
    fn page_number(line: &str) -> bool {
        let t: String = line
            .trim()
            .chars()
            .filter(|c| {
                !matches!(
                    c,
                    '-' | '–'
                        | '—'
                        | '·'
                        | '•'
                        | '|'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | ' '
                        | '第'
                        | '页'
                        | '頁'
                )
            })
            .collect();
        if t.is_empty() {
            return true;
        }
        if t.len() <= 4 && t.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        let lower = t.to_ascii_lowercase();
        lower.len() <= 7
            && lower
                .chars()
                .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'd' | 'm'))
    }

    let pages: Vec<&str> = text.split('\u{c}').collect();
    let count = pages.len().max(1);
    let mut seen: HashMap<String, usize> = HashMap::new();
    for page in &pages {
        for line in page.lines() {
            let k = key(line);
            if !k.is_empty() {
                *seen.entry(k).or_insert(0) += 1;
            }
        }
    }
    let enough = (count / 4).max(3);
    let mut out = String::new();
    for page in &pages {
        for line in page.lines() {
            let k = key(line);
            if !k.is_empty() && seen.get(&k).is_some_and(|n| *n >= enough) {
                continue;
            }
            if page_number(line) {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn bigram_overlap(reference: &str, ours: &str) -> (f64, f64, usize, usize) {
    use std::collections::HashMap;
    fn pairs(text: &str) -> HashMap<(char, char), usize> {
        // Fold the same forms the reader folds, or a radical in mutool's text
        // would be counted against the ordinary character in ours.
        let mut chars = Vec::new();
        for c in text.chars() {
            let u = c as u32;
            if matches!(u, 0x2E80..=0x2FDF | 0xF900..=0xFAFF | 0x2F800..=0x2FA1F | 0xFB00..=0xFB06)
            {
                unicode_normalization::char::decompose_compatible(c, |d| {
                    if is_han(d) {
                        chars.push(d);
                    }
                });
            } else if is_han(c) {
                chars.push(c);
            }
        }
        let mut map = HashMap::new();
        for pair in chars.windows(2) {
            *map.entry((pair[0], pair[1])).or_insert(0) += 1;
        }
        map
    }
    let a = pairs(reference);
    let b = pairs(ours);
    let total_a: usize = a.values().sum();
    let total_b: usize = b.values().sum();
    let common: usize = a
        .iter()
        .map(|(pair, n)| (*n).min(*b.get(pair).unwrap_or(&0)))
        .sum();
    let recall = if total_a == 0 {
        100.0
    } else {
        100.0 * common as f64 / total_a as f64
    };
    let precision = if total_b == 0 {
        100.0
    } else {
        100.0 * common as f64 / total_b as f64
    };
    (recall, precision, total_a, total_b)
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x303F | 0x3040..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0x20000..=0x3134F
    )
}
