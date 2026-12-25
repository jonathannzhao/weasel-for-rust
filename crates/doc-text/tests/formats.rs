// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Every ending that FORMATS promises is read here, from bytes made by the
//! test itself where that is possible.
use doc_text::{extract, extract_bytes, Error, Progress, Text, MAX_CHARS};
use std::io::{Cursor, Write};
use std::path::Path;

fn read(ending: &str, bytes: &[u8]) -> Result<Text, Error> {
    extract_bytes(bytes, ending, &Progress::default())
}

fn ok(ending: &str, bytes: &[u8]) -> Text {
    match read(ending, bytes) {
        Ok(t) => t,
        Err(e) => panic!("{ending}: {e:?}"),
    }
}

fn has(t: &Text, needle: &str) {
    assert!(t.text.contains(needle), "missing {needle:?} in {:?}", t.text);
}

fn hasnt(t: &Text, needle: &str) {
    assert!(!t.text.contains(needle), "unexpected {needle:?} in {:?}", t.text);
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn zip_deflate(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn a_zip_bomb_is_cut_at_max_chars() {
    let mut xml = String::from("<?xml version=\"1.0\"?><w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>");
    xml.push_str(&"A".repeat(30_000_000));
    xml.push_str("</w:t></w:r></w:p></w:body></w:document>");
    let bytes = zip_deflate(&[("word/document.xml", xml.as_bytes())]);
    assert!(bytes.len() < 1_000_000, "the bomb should be small: {}", bytes.len());
    let t = ok("docx", &bytes);
    assert!(t.cut);
    assert_eq!(t.text.chars().count(), MAX_CHARS);
}

fn utf16le(s: &str, bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if bom {
        out.extend_from_slice(&[0xFF, 0xFE]);
    }
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn utf16be(s: &str, bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if bom {
        out.extend_from_slice(&[0xFE, 0xFF]);
    }
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

// ------------------------------------------------------------------- plain

#[test]
fn plain_text_endings() {
    for ending in ["txt", "text", "log", "yaml", "yml", "ini"] {
        let t = ok(ending, "第一段：中文与 English 混排。\n第二段。\n".as_bytes());
        has(&t, "第一段");
        has(&t, "English");
        has(&t, "第二段");
    }
}

#[test]
fn every_encoding_is_read() {
    let gbk = [0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
    let t = ok("txt", &gbk);
    has(&t, "中文测试");

    let big5 = [0xA4, 0xA4, 0xA4, 0xE5, 0xB4, 0xFA, 0xB8, 0xD5];
    let t = ok("txt", &big5);
    has(&t, "中文測試");

    let sjis = [0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA];
    let t = ok("txt", &sjis);
    has(&t, "日本語");

    let text = "中文 UTF-16 文本";
    for bytes in [utf16le(text, true), utf16le(text, false), utf16be(text, true), utf16be(text, false)] {
        let t = ok("txt", &bytes);
        has(&t, "中文");
        has(&t, "UTF-16");
        has(&t, "文本");
    }

    let mut bom8 = vec![0xEF, 0xBB, 0xBF];
    bom8.extend_from_slice("带 BOM 的中文".as_bytes());
    has(&ok("txt", &bom8), "带 BOM 的中文");
}

#[test]
fn csv_and_tsv_cells_are_lines_and_numbers_go() {
    let t = ok("csv", "姓名,年龄,备注\n张三,42,工程师\n\"李,四\",7,医生\n".as_bytes());
    has(&t, "姓名");
    has(&t, "张三");
    has(&t, "工程师");
    has(&t, "李,四");
    has(&t, "医生");
    hasnt(&t, "42");
    assert_eq!(t.text.lines().filter(|l| l == &"张三").count(), 1);

    let t = ok("tsv", "标题\t数量\n苹果\t3\n香蕉\t5\n".as_bytes());
    has(&t, "苹果");
    has(&t, "香蕉");
    hasnt(&t, "3");
}

#[test]
fn json_keeps_values_not_keys() {
    let t = ok("json", r#"{"name":"张三","age":42,"nested":{"title":"标题","tag":["甲","乙"]},"ok":true}"#.as_bytes());
    has(&t, "张三");
    has(&t, "标题");
    has(&t, "甲");
    has(&t, "乙");
    hasnt(&t, "name");
    hasnt(&t, "title");
    hasnt(&t, "42");
    hasnt(&t, "true");
}

#[test]
fn notebook_keeps_markdown_and_drops_code() {
    let ipynb = r##"{"cells":[
      {"cell_type":"markdown","source":["# 标题 Head\n","正文 **粗体**\n"]},
      {"cell_type":"code","source":["print('CODE_BAD')\n"]},
      {"cell_type":"markdown","source":"另一段 Another\n"}
    ]}"##;
    let t = ok("ipynb", ipynb.as_bytes());
    has(&t, "标题 Head");
    has(&t, "正文");
    has(&t, "粗体");
    has(&t, "另一段 Another");
    hasnt(&t, "CODE_BAD");
    assert_eq!(t.pages, 3);
}

#[test]
fn subtitles_keep_only_what_is_said() {
    let srt = "1\n00:00:01,000 --> 00:00:03,000\n<i>你好 Hello</i>\n\n2\n00:00:04,000 --> 00:00:05,000\n世界 World\n";
    let t = ok("srt", srt.as_bytes());
    has(&t, "你好 Hello");
    has(&t, "世界 World");
    hasnt(&t, "00:00");
    hasnt(&t, "<i>");

    let ass = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\i1}中文台词{\\i0}\\N第二行\n";
    let t = ok("ass", ass.as_bytes());
    has(&t, "中文台词");
    has(&t, "第二行");
    hasnt(&t, "Dialogue");
    assert!(read("ssa", ass.as_bytes()).is_ok());

    let vtt = "WEBVTT\n\n00:00.000 --> 00:02.000\n<v 张三>你好 VTT</v>\nNOTE 不要\n";
    let t = ok("vtt", vtt.as_bytes());
    has(&t, "你好 VTT");
    hasnt(&t, "NOTE");
    hasnt(&t, "00:00");

    let lrc = "[ti:歌名]\n[00:12.34]第一句歌词\n[00:20.00]第二句\n";
    let t = ok("lrc", lrc.as_bytes());
    has(&t, "第一句歌词");
    has(&t, "第二句");
    hasnt(&t, "00:12");
    hasnt(&t, "歌名");
}

// ------------------------------------------------------------------ markup

#[test]
fn markdown_endings() {
    let md = r#"---
title: FM_BAD
---
# 标题 Head

第一段 **粗体** 和 [链接文字](https://example.com/URL_BAD)。

| 甲 | 乙 |
|---|---|
| 单元格 A | 单元格 B |

```rust
fn CODE_BAD() {}
```

<!-- COMMENT_BAD -->

- 列表项 Item
"#;
    for ending in ["md", "markdown", "mdx"] {
        let t = ok(ending, md.as_bytes());
        has(&t, "标题 Head");
        has(&t, "粗体");
        has(&t, "链接文字");
        has(&t, "单元格 A");
        has(&t, "单元格 B");
        has(&t, "列表项 Item");
        hasnt(&t, "CODE_BAD");
        hasnt(&t, "COMMENT_BAD");
        hasnt(&t, "URL_BAD");
        hasnt(&t, "FM_BAD");
    }
}

#[test]
fn latex_endings() {
    let tex = r#"\documentclass[12pt]{article}
\usepackage{geometry}
\title{文章标题 Title}
\author{作者 AUTHOR}
\begin{document}
\maketitle
\section{第一节 Section}
正文 text with \textbf{粗体 Bold} and \emph{强调 Emph}.
\caption{图注 Caption}
\footnote{脚注 Footnote}
\cite{CITE_BAD} \ref{REF_BAD} \label{LABEL_BAD}
\address{ADDRESS_BAD}
% COMMENT_BAD
行内公式 $x^2+1$ 后文 After.
\begin{equation}
E = mc^2 EQUATION_BAD
\end{equation}
\begin{verbatim}
VERBATIM_BAD
\end{verbatim}
\begin{lstlisting}
CODE_BAD
\end{lstlisting}
\end{document}
"#;
    for ending in ["tex", "ltx", "latex"] {
        let t = ok(ending, tex.as_bytes());
        has(&t, "文章标题 Title");
        has(&t, "第一节 Section");
        has(&t, "正文 text");
        has(&t, "粗体 Bold");
        has(&t, "强调 Emph");
        has(&t, "图注 Caption");
        has(&t, "脚注 Footnote");
        has(&t, "后文 After");
        for bad in ["CITE_BAD", "REF_BAD", "LABEL_BAD", "ADDRESS_BAD", "COMMENT_BAD", "EQUATION_BAD", "VERBATIM_BAD", "CODE_BAD", "x^2", "documentclass", "usepackage"] {
            hasnt(&t, bad);
        }
    }
}

#[test]
fn bib_keeps_titles_only() {
    let bib = r#"@article{key1,
  author = {作者 AUTHOR_BAD},
  title = {第一篇标题 Title One},
  journal = {JOURNAL_BAD},
  year = {2020}
}
@book{key2,
  editor = {EDITOR_BAD},
  title = {{第二篇}标题 Title Two},
  publisher = {PUBLISHER_BAD}
}
"#;
    let t = ok("bib", bib.as_bytes());
    has(&t, "第一篇标题 Title One");
    has(&t, "第二篇标题 Title Two");
    for bad in ["AUTHOR_BAD", "EDITOR_BAD", "JOURNAL_BAD", "PUBLISHER_BAD", "key1"] {
        hasnt(&t, bad);
    }
}

#[test]
fn typst_rst_org_adoc() {
    let typ = "= 标题 Head\n// COMMENT_BAD\n正文 *粗体 Bold* 和 _强调 Emph_。\n#set page(width: 10cm)\n#link(\"https://example.com/URL_BAD\")[链接文字 Link]\n$ x^2 MATH_BAD $\n```\nCODE_BAD\n```\n";
    let t = ok("typ", typ.as_bytes());
    has(&t, "标题 Head");
    has(&t, "粗体 Bold");
    has(&t, "强调 Emph");
    has(&t, "链接文字 Link");
    hasnt(&t, "COMMENT_BAD");
    hasnt(&t, "URL_BAD");
    hasnt(&t, "MATH_BAD");
    hasnt(&t, "CODE_BAD");
    hasnt(&t, "page(");

    let rst = "标题 Title\n===========\n\n正文 **粗体** 与 :code:`代码 CODE_OK`。\n\n.. code-block:: rust\n\n   CODE_BAD\n\n.. COMMENT_BAD\n\n- 列表 Item\n";
    let t = ok("rst", rst.as_bytes());
    has(&t, "标题 Title");
    has(&t, "粗体");
    has(&t, "代码 CODE_OK");
    has(&t, "列表 Item");
    hasnt(&t, "CODE_BAD");
    hasnt(&t, "COMMENT_BAD");

    let org = "#+TITLE: 文档标题 Doc Title\n#+BEGIN_SRC rust\nCODE_BAD\n#+END_SRC\n* TODO 第一章 Chapter\n正文 *粗体* 与 [[https://example.com][链接文字 Link]]。\n:PROPERTIES:\n:ID: PROP_BAD\n:END:\n";
    let t = ok("org", org.as_bytes());
    has(&t, "文档标题 Doc Title");
    has(&t, "第一章 Chapter");
    has(&t, "粗体");
    has(&t, "链接文字 Link");
    hasnt(&t, "CODE_BAD");
    hasnt(&t, "PROP_BAD");
    hasnt(&t, "TODO");

    let adoc = "= 标题 Title\n:attr: ATTR_BAD\n// COMMENT_BAD\n正文 *粗体* 与 https://example.com[链接文字 Link]。\n\n----\nCODE_BAD\n----\n\n* 列表 Item\n";
    let t = ok("adoc", adoc.as_bytes());
    has(&t, "标题 Title");
    has(&t, "粗体");
    has(&t, "链接文字 Link");
    has(&t, "列表 Item");
    hasnt(&t, "CODE_BAD");
    hasnt(&t, "COMMENT_BAD");
    hasnt(&t, "ATTR_BAD");
}

#[test]
fn html_endings_skip_scripts_styles_nav() {
    let html = r#"<!DOCTYPE html><html><head><title>HEAD_TITLE</title><style>.x{color:red}</style><script>SCRIPT_BAD()</script></head>
<body><nav>导航 NAV_BAD</nav><h1>标题 Head</h1><p>第一段 &amp; entity &lt;ok&gt; &copy;</p>
<div>第二段 <b>粗体</b><br>换行</div><ul><li>项目 Item</li></ul>
<img alt="图片说明 ALT"><!-- COMMENT_BAD --></body></html>"#;
    for ending in ["html", "htm", "xhtml"] {
        let t = ok(ending, html.as_bytes());
        has(&t, "标题 Head");
        has(&t, "第一段 & entity <ok>");
        has(&t, "©");
        has(&t, "第二段");
        has(&t, "粗体");
        has(&t, "换行");
        has(&t, "项目 Item");
        has(&t, "图片说明 ALT");
        for bad in ["SCRIPT_BAD", "NAV_BAD", "COMMENT_BAD", "color:red", "HEAD_TITLE"] {
            hasnt(&t, bad);
        }
    }
}

#[test]
fn mhtml_endings() {
    let body = "<html><body><h1>标题 MHTML</h1><p>正文 Text</p><script>BAD()</script></body></html>";
    let qp = quoted_printable(body.as_bytes());
    let mime = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"BOUND\"\r\n\r\n--BOUND\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{qp}\r\n--BOUND--\r\n"
    );
    for ending in ["mhtml", "mht"] {
        let t = ok(ending, mime.as_bytes());
        has(&t, "标题 MHTML");
        has(&t, "正文 Text");
        hasnt(&t, "BAD()");
    }
}

fn quoted_printable(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'<' | b'>' | b'/' | b'=' | b'-' | b'"') {
            out.push(b as char);
        } else {
            out.push_str(&format!("={b:02X}"));
        }
    }
    out
}

// --------------------------------------------------------------- Word files

const DOCX_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
<w:body>
<w:p><w:r><w:t>第一段 中文 Text</w:t></w:r></w:p>
<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>隐藏 HIDDEN</w:t></w:r><w:r><w:t>可见 VISIBLE</w:t></w:r></w:p>
<w:p><w:del><w:r><w:delText>删除 DELETED</w:delText></w:r></w:del><w:r><w:t>保留 KEPT</w:t></w:r></w:p>
<w:p><w:r><w:instrText>PAGE FIELD</w:instrText></w:r><w:r><w:t>结果 RESULT</w:t></w:r></w:p>
<w:p><w:r><w:pict><w:textbox><w:txbxContent><w:p><w:r><w:t>文本框 BOX</w:t></w:r></w:p></w:txbxContent></w:textbox></w:pict></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>单元格 CELL</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;

fn docx_bytes() -> Vec<u8> {
    zip(&[
        ("word/document.xml", DOCX_XML.as_bytes()),
        (
            "word/footnotes.xml",
            r#"<w:footnotes xmlns:w="w"><w:footnote w:id="1"><w:p><w:r><w:t>脚注 FOOTNOTE</w:t></w:r></w:p></w:footnote></w:footnotes>"#.as_bytes(),
        ),
        (
            "word/comments.xml",
            r#"<w:comments xmlns:w="w"><w:comment w:id="1"><w:p><w:r><w:t>批注 COMMENT</w:t></w:r></w:p></w:comment></w:comments>"#.as_bytes(),
        ),
    ])
}

#[test]
fn docx_family() {
    let bytes = docx_bytes();
    for ending in ["docx", "docm", "dotx", "dotm"] {
        let t = ok(ending, &bytes);
        has(&t, "第一段 中文 Text");
        has(&t, "可见 VISIBLE");
        has(&t, "保留 KEPT");
        has(&t, "结果 RESULT");
        has(&t, "文本框 BOX");
        has(&t, "单元格 CELL");
        has(&t, "脚注 FOOTNOTE");
        has(&t, "批注 COMMENT");
        for bad in ["HIDDEN", "DELETED", "PAGE FIELD"] {
            hasnt(&t, bad);
        }
    }
}

#[test]
fn odt_and_fodt() {
    let content = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0">
<office:automatic-styles><style:style xmlns:style="s">STYLE_BAD</style:style></office:automatic-styles>
<text:tracked-changes><text:changed-region text:id="ct1"><text:deletion><text:p>删除 DELETED</text:p></text:deletion></text:changed-region></text:tracked-changes>
<office:body><office:text>
<text:h text:outline-level="1">标题 Head</text:h>
<text:p>正文<text:change-start text:change-id="ct1"/>删除 DELETED<text:change-end text:change-id="ct1"/>保留 KEPT<text:s text:c="2"/>文字 Text</text:p>
<text:p>注释<text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>脚注 NOTE</text:p></text:note-body></text:note></text:p>
<table:table><table:table-row><table:table-cell><text:p>格 CELL</text:p></table:table-cell></table:table-row></table:table>
</office:text></office:body></office:document-content>"#;
    let bytes = zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("content.xml", content.as_bytes()),
    ]);
    let t = ok("odt", &bytes);
    has(&t, "标题 Head");
    has(&t, "正文");
    has(&t, "文字 Text");
    has(&t, "脚注 NOTE");
    has(&t, "格 CELL");
    hasnt(&t, "STYLE_BAD");
    hasnt(&t, "DELETED");
    has(&t, "保留 KEPT");

    let flat = content.replace("office:document-content", "office:document");
    let t = ok("fodt", flat.as_bytes());
    has(&t, "标题 Head");
    has(&t, "脚注 NOTE");
    has(&t, "格 CELL");
}

#[test]
fn rtf_reads_gbk_unicode_hidden_and_deleted() {
    let rtf = r"{\rtf1\ansi\ansicpg936\deff0
{\fonttbl{\f0\fnil SimSun;}}
{\colortbl;}
\pard GBK: \'d6\'d0\'ce\'c4\par
Unicode: \u20013?\u25991?\par
{\v hidden HIDDEN}visible VISIBLE\par
{\deleted deleted DELETED}kept KEPT\par
Field: {\field{\*\fldinst PAGE}{\fldrslt 结果 RESULT}}\par
}";
    let t = ok("rtf", rtf.as_bytes());
    has(&t, "GBK: 中文");
    has(&t, "Unicode: 中文");
    has(&t, "VISIBLE");
    has(&t, "KEPT");
    has(&t, "结果 RESULT");
    for bad in ["HIDDEN", "DELETED", "PAGE", "SimSun"] {
        hasnt(&t, bad);
    }
}

// ----------------------------------------------------------- slides, sheets

const SLIDE1: &str = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:txBody><a:p><a:r><a:t>幻灯片一 Slide</a:t></a:r></a:p><a:p><a:r><a:t>第二段 Second</a:t></a:r></a:p></p:txBody></p:sp>
<p:graphicFrame><a:graphic><a:graphicData><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>表格 TABLE</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>
</p:spTree></p:cSld></p:sld>"#;

const SLIDE2: &str = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:txBody><a:p><a:r><a:t>幻灯片二 Second Slide</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#;

#[test]
fn pptx_family() {
    let bytes = zip(&[
        ("[Content_Types].xml", b"<Types/>"),
        ("ppt/presentation.xml", b"<p:presentation xmlns:p=\"p\"/>"),
        ("ppt/slides/slide1.xml", SLIDE1.as_bytes()),
        ("ppt/slides/slide2.xml", SLIDE2.as_bytes()),
    ]);
    for ending in ["pptx", "pptm", "ppsx"] {
        let t = ok(ending, &bytes);
        has(&t, "幻灯片一 Slide");
        has(&t, "第二段 Second");
        has(&t, "表格 TABLE");
        has(&t, "幻灯片二 Second Slide");
        assert_eq!(t.pages, 2);
    }
}

#[test]
fn odp_is_read() {
    let content = r#"<?xml version="1.0"?>
<office:document-content xmlns:office="o" xmlns:draw="d" xmlns:text="t"><office:body><office:presentation>
<draw:page draw:name="p1"><draw:frame><draw:text-box><text:p>第一页 Page One</text:p></draw:text-box></draw:frame></draw:page>
<draw:page draw:name="p2"><draw:frame><draw:text-box><text:p>第二页 Page Two</text:p></draw:text-box></draw:frame></draw:page>
</office:presentation></office:body></office:document-content>"#;
    let bytes = zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.presentation"),
        ("content.xml", content.as_bytes()),
    ]);
    let t = ok("odp", &bytes);
    has(&t, "第一页 Page One");
    has(&t, "第二页 Page Two");
    assert_eq!(t.pages, 2);
}

fn xlsx_bytes() -> Vec<u8> {
    zip(&[
        ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#),
        ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#),
        ("xl/sharedStrings.xml", r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="3" uniqueCount="3"><si><t>中文表头</t></si><si><t>Word Cell</t></si><si><t>12345</t></si></sst>"#.as_bytes()),
        ("xl/worksheets/sheet1.xml", br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2"><v>42</v></c><c r="B2" t="s"><v>1</v></c></row></sheetData></worksheet>"#),
    ])
}

#[test]
fn xlsx_and_xlsm() {
    let bytes = xlsx_bytes();
    for ending in ["xlsx", "xlsm"] {
        let t = ok(ending, &bytes);
        has(&t, "中文表头");
        has(&t, "Word Cell");
        hasnt(&t, "12345");
        hasnt(&t, "42");
        assert_eq!(t.text.matches("Word Cell").count(), 1, "shared string once");
        assert_eq!(t.pages, 1);
    }
}

#[test]
fn ods_is_read() {
    let content = r#"<?xml version="1.0"?>
<office:document-content xmlns:office="o" xmlns:table="t" xmlns:text="x"><office:body><office:spreadsheet>
<table:table table:name="Sheet1">
<table:table-row><table:table-cell office:value-type="string"><text:p>中文表头</text:p></table:table-cell></table:table-row>
<table:table-row><table:table-cell office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Word Cell</text:p></table:table-cell></table:table-row>
</table:table></office:spreadsheet></office:body></office:document-content>"#;
    let bytes = zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        ("content.xml", content.as_bytes()),
    ]);
    let t = ok("ods", &bytes);
    has(&t, "中文表头");
    has(&t, "Word Cell");
    hasnt(&t, "42");
}

// ------------------------------------------------------- binary office files

fn cfb(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut compound = cfb::OpenOptions::new()
        .create_with(Cursor::new(Vec::new()))
        .expect("create compound");
    for (name, data) in files {
        let mut stream = compound.create_stream(*name).expect("stream");
        stream.write_all(data).expect("write");
        stream.flush().expect("flush");
    }
    compound.flush().expect("flush compound");
    compound.into_inner().into_inner()
}

fn biff8_string(t: &str) -> Vec<u8> {
    let units: Vec<u16> = t.encode_utf16().collect();
    let utf16: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&(units.len() as u16).to_le_bytes());
    out.extend_from_slice(&1u8.to_le_bytes());
    out.extend_from_slice(&utf16);
    out
}

fn biff8() -> Vec<u8> {
    // Globals: BOF, BOUNDSHEET, EOF. One sheet: BOF, LABEL, EOF.
    let mut globals = Vec::new();
    let mut bof = vec![0x09, 0x08, 16, 0];
    bof.extend_from_slice(&0x0600u16.to_le_bytes());
    bof.extend_from_slice(&0x0005u16.to_le_bytes());
    bof.extend_from_slice(&0x0DBBu16.to_le_bytes());
    bof.extend_from_slice(&0x07CCu16.to_le_bytes());
    bof.extend_from_slice(&0u32.to_le_bytes());
    bof.extend_from_slice(&0u32.to_le_bytes());
    globals.extend_from_slice(&bof);
    let lb_at = globals.len() + 4;
    // The sheet begins after globals and the boundsheet record itself.
    let mut sheet = Vec::new();
    let mut sbof = vec![0x09, 0x08, 16, 0];
    sbof.extend_from_slice(&0x0600u16.to_le_bytes());
    sbof.extend_from_slice(&0x0010u16.to_le_bytes());
    sbof.extend_from_slice(&0x0DBBu16.to_le_bytes());
    sbof.extend_from_slice(&0x07CCu16.to_le_bytes());
    sbof.extend_from_slice(&0u32.to_le_bytes());
    sbof.extend_from_slice(&0u32.to_le_bytes());
    sheet.extend_from_slice(&sbof);
    let mut label = Vec::new();
    label.extend_from_slice(&0x0204u16.to_le_bytes()); // LABEL
    let mut body = Vec::new();
    body.extend_from_slice(&0u16.to_le_bytes()); // row
    body.extend_from_slice(&0u16.to_le_bytes()); // col
    body.extend_from_slice(&0u16.to_le_bytes()); // xf
    body.extend_from_slice(&biff8_string("中文表头 Word"));
    label.extend_from_slice(&(body.len() as u16).to_le_bytes());
    label.extend_from_slice(&body);
    sheet.extend_from_slice(&label);
    sheet.extend_from_slice(&[0x0A, 0x00, 0x00, 0x00]);
    let mut boundsheet = Vec::new();
    boundsheet.extend_from_slice(&0x85u16.to_le_bytes());
    let name = "Sheet1";
    let mut bb = Vec::new();
    bb.extend_from_slice(&0u32.to_le_bytes()); // patched below
    bb.extend_from_slice(&0u16.to_le_bytes());
    bb.push(name.len() as u8);
    bb.push(0);
    bb.extend_from_slice(name.as_bytes());
    boundsheet.extend_from_slice(&(bb.len() as u16).to_le_bytes());
    boundsheet.extend_from_slice(&bb);
    globals.extend_from_slice(&boundsheet);
    globals.extend_from_slice(&[0x0A, 0x00, 0x00, 0x00]);
    let sheet_offset = globals.len() as u32;
    globals[lb_at..lb_at + 4].copy_from_slice(&sheet_offset.to_le_bytes());
    globals.extend_from_slice(&sheet);
    globals
}

#[test]
fn xls_and_et() {
    let bytes = cfb(&[("Workbook", &biff8())]);
    for ending in ["xls", "et"] {
        let t = ok(ending, &bytes);
        has(&t, "中文表头 Word");
    }
}

fn ppt_binary() -> Vec<u8> {
    fn record(kind: u16, ver_inst: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&ver_inst.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }
    fn text_atom(t: &str) -> Vec<u8> {
        let utf16: Vec<u8> = t.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        record(0x0FA0, 0, &utf16)
    }
    let slide1 = {
        let mut inner = text_atom("第一页 PPT\r第二段");
        inner.extend_from_slice(&record(0x0FA8, 0, "ANSI Text".as_bytes()));
        record(0x03EE, 0xF, &inner)
    };
    let slide2 = record(0x03EE, 0xF, &text_atom("第二页 Page Two"));
    let mut document = Vec::new();
    document.extend_from_slice(&slide1);
    document.extend_from_slice(&slide2);
    cfb(&[("PowerPoint Document", &record(0x03E8, 0xF, &document))])
}

#[test]
fn ppt_pps_dps() {
    let bytes = ppt_binary();
    for ending in ["ppt", "pps", "dps"] {
        let t = ok(ending, &bytes);
        has(&t, "第一页 PPT");
        has(&t, "第二段");
        has(&t, "ANSI Text");
        has(&t, "第二页 Page Two");
        assert_eq!(t.pages, 2);
    }
}

fn cp_of(chars: &[char], needle: &str) -> usize {
    let n: Vec<char> = needle.chars().collect();
    chars.windows(n.len()).position(|w| w == n.as_slice()).expect("needle")
}

fn doc_binary() -> Vec<u8> {
    let text = "正文段落 First\r可见 VISIBLE\r隐藏 HIDDEN\r删除 DELETED\r\u{13} PAGE FIELD \u{14}结果 RESULT\u{15}结束 END\r";
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let h0 = cp_of(&chars, "隐藏 HIDDEN");
    let h1 = h0 + "隐藏 HIDDEN".chars().count();
    let d0 = cp_of(&chars, "删除 DELETED");
    let d1 = d0 + "删除 DELETED".chars().count();
    let text_at = 0x800usize;
    let fkp_at = 0x1000usize;
    let mut word = vec![0u8; fkp_at + 512];
    word[0..2].copy_from_slice(&0xA5ECu16.to_le_bytes());
    word[0x0A..0x0C].copy_from_slice(&0x0200u16.to_le_bytes()); // use 1Table
    word[0x18..0x1C].copy_from_slice(&(text_at as u32).to_le_bytes());
    word[0x1C..0x20].copy_from_slice(&((text_at + n * 2) as u32).to_le_bytes());
    word[0x4C..0x50].copy_from_slice(&(n as u32).to_le_bytes());
    let mut at = text_at;
    for u in text.encode_utf16() {
        word[at..at + 2].copy_from_slice(&u.to_le_bytes());
        at += 2;
    }

    // CHPX FKP: five runs, the second hidden (sprmCFVanish) and the fourth
    // deleted (sprmCFRMarkDel).
    let bounds = [0usize, h0, h1, d0, d1, n];
    for (i, cp) in bounds.iter().enumerate() {
        let fc = (text_at + 2 * cp) as u32;
        word[fkp_at + 4 * i..fkp_at + 4 * i + 4].copy_from_slice(&fc.to_le_bytes());
    }
    let rgb = [0u8, 0x40, 0, 0x48, 0];
    word[fkp_at + 4 * 6..fkp_at + 4 * 6 + 5].copy_from_slice(&rgb);
    word[fkp_at + 0x40] = 3;
    word[fkp_at + 0x41..fkp_at + 0x44].copy_from_slice(&[0x3C, 0x08, 0x01]);
    word[fkp_at + 0x48] = 3;
    word[fkp_at + 0x49..fkp_at + 0x4C].copy_from_slice(&[0x01, 0x08, 0x01]);
    word[fkp_at + 511] = 5;

    let mut clx = Vec::new();
    clx.push(0x02);
    let lcb = 4 * 2 + 8;
    clx.extend_from_slice(&(lcb as u32).to_le_bytes());
    clx.extend_from_slice(&0u32.to_le_bytes());
    clx.extend_from_slice(&(n as u32).to_le_bytes());
    clx.extend_from_slice(&[0, 0]);
    clx.extend_from_slice(&(text_at as u32).to_le_bytes());
    clx.extend_from_slice(&[0, 0]);
    word[0x1A2..0x1A6].copy_from_slice(&0u32.to_le_bytes());
    word[0x1A6..0x1AA].copy_from_slice(&(clx.len() as u32).to_le_bytes());
    // PlcfBteChpx in the table stream: one FC range, one FKP page (8).
    let mut table = vec![0u8; 0x40 + 12];
    table[..clx.len()].copy_from_slice(&clx);
    table[0x40..0x44].copy_from_slice(&(text_at as u32).to_le_bytes());
    table[0x44..0x48].copy_from_slice(&((text_at + n * 2) as u32).to_le_bytes());
    table[0x48..0x4C].copy_from_slice(&8u32.to_le_bytes());
    word[0xFA..0xFE].copy_from_slice(&0x40u32.to_le_bytes());
    word[0xFE..0x102].copy_from_slice(&12u32.to_le_bytes());
    cfb(&[("WordDocument", &word), ("1Table", &table)])
}

#[test]
fn doc_dot_wps() {
    let bytes = doc_binary();
    for ending in ["doc", "dot", "wps"] {
        let t = ok(ending, &bytes);
        has(&t, "正文段落 First");
        has(&t, "可见 VISIBLE");
        has(&t, "结果 RESULT");
        has(&t, "结束 END");
        for bad in ["PAGE FIELD", "隐藏 HIDDEN", "删除 DELETED"] {
            hasnt(&t, bad);
        }
    }
}

// ------------------------------------------------------------------- books

fn epub_bytes() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>书名 EPUB Title</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="ch2.xhtml" media-type="application/xhtml+xml"/><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;
    let ch1 = r#"<html><body><h1>第一章 Chapter One</h1><p>正文 &amp; 内容</p><script>BAD()</script><nav>目录 NAV_BAD</nav></body></html>"#;
    let ch2 = r#"<html><body><h1>第二章 Chapter Two</h1><p>第二段 Text</p></body></html>"#;
    zip(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container.as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        ("OEBPS/ch1.xhtml", ch1.as_bytes()),
        ("OEBPS/ch2.xhtml", ch2.as_bytes()),
        ("OEBPS/nav.xhtml", b"<html><body><nav>NAV_BAD</nav></body></html>"),
    ])
}

#[test]
fn epub_is_read() {
    let t = ok("epub", &epub_bytes());
    has(&t, "书名 EPUB Title");
    has(&t, "第一章 Chapter One");
    has(&t, "正文 & 内容");
    has(&t, "第二章 Chapter Two");
    has(&t, "第二段 Text");
    hasnt(&t, "BAD()");
    hasnt(&t, "NAV_BAD");
    assert_eq!(t.pages, 2);
}

#[test]
fn fb2_is_read() {
    let fb2 = r#"<?xml version="1.0" encoding="UTF-8"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><description><title-info><book-title>书名 FB2 Title</book-title></title-info></description><body><section><title><p>第一章 Chapter</p></title><p>正文 Text</p><empty-line/><p>第二段 Two</p></section></body><binary>BASE64_BAD</binary></FictionBook>"#;
    let t = ok("fb2", fb2.as_bytes());
    has(&t, "书名 FB2 Title");
    has(&t, "第一章 Chapter");
    has(&t, "正文 Text");
    has(&t, "第二段 Two");
    hasnt(&t, "BASE64_BAD");
}

fn mobi_bytes(encryption: u16, text: &str) -> Vec<u8> {
    mobi_with(encryption, 1, text, Vec::new())
}

/// Builds a Palm database around the given content records. With
/// `compression` 17480 the caller supplies HUFF and CDIC records after the
/// first record.
fn mobi_with(encryption: u16, compression: u16, text: &str, extra_records: Vec<Vec<u8>>) -> Vec<u8> {
    const HEADER_LEN: u32 = 232;
    let title = b"Mobi Title";
    let mut record0 = Vec::new();
    record0.extend_from_slice(&compression.to_be_bytes());
    record0.extend_from_slice(&0u16.to_be_bytes());
    record0.extend_from_slice(&(text.len() as u32).to_be_bytes());
    record0.extend_from_slice(&(extra_records.len().saturating_add(1) as u16).to_be_bytes());
    record0.extend_from_slice(&4096u16.to_be_bytes());
    record0.extend_from_slice(&encryption.to_be_bytes());
    record0.extend_from_slice(&0u16.to_be_bytes());
    let mut mobi = Vec::new();
    mobi.extend_from_slice(b"MOBI");
    mobi.extend_from_slice(&HEADER_LEN.to_be_bytes());
    let mut fields = Vec::new();
    let push32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_be_bytes());
    push32(&mut fields, 2); // book
    push32(&mut fields, 65001); // UTF-8
    push32(&mut fields, 0); // id
    push32(&mut fields, 6); // version
    push32(&mut fields, 0xFFFF_FFFF); // ortho
    push32(&mut fields, 0xFFFF_FFFF); // inflect
    push32(&mut fields, 0xFFFF_FFFF); // index names
    push32(&mut fields, 0xFFFF_FFFF); // index keys
    for _ in 0..6 {
        push32(&mut fields, 0);
    }
    let huff_records = extra_records.len() as u32;
    push32(&mut fields, 1 + huff_records + 1); // first non-book index
    push32(&mut fields, 16 + HEADER_LEN); // name offset from record 0
    push32(&mut fields, title.len() as u32);
    fields.extend_from_slice(&0u16.to_be_bytes());
    fields.push(9); // locale
    fields.push(0); // language
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 6);
    push32(&mut fields, 0xFFFF_FFFF);
    push32(&mut fields, 1); // first huffman record
    push32(&mut fields, huff_records);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0); // no EXTH
    fields.extend_from_slice(&[0u8; 32]);
    push32(&mut fields, 0);
    push32(&mut fields, 0xFFFF_FFFF); // no DRM
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    fields.extend_from_slice(&[0u8; 8]);
    fields.extend_from_slice(&(1u16 + huff_records as u16).to_be_bytes()); // first content record
    fields.extend_from_slice(&(2u16 + huff_records as u16).to_be_bytes());
    push32(&mut fields, 0);
    push32(&mut fields, 0xFFFF_FFFF);
    push32(&mut fields, 0);
    push32(&mut fields, 0xFFFF_FFFF);
    push32(&mut fields, 0);
    fields.extend_from_slice(&[0u8; 8]);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0);
    push32(&mut fields, 0xFFFF_FFFF);
    assert_eq!(fields.len() as u32, HEADER_LEN - 8);
    mobi.extend_from_slice(&fields);
    record0.extend_from_slice(&mobi);
    record0.extend_from_slice(title);

    let mut records = vec![record0];
    records.extend(extra_records);
    records.push(text.as_bytes().to_vec());
    let n = records.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&[0u8; 32]);
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(b"BOOK");
    out.extend_from_slice(b"MOBI");
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&n.to_be_bytes());
    let rec0 = 78 + 8 * n as usize + 2;
    let mut at = rec0;
    for r in &records {
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        at += r.len();
    }
    out.extend_from_slice(&0u16.to_be_bytes()); // extra bytes
    assert_eq!(out.len(), rec0);
    for r in &records {
        out.extend_from_slice(r);
    }
    out
}

fn mobi_huff_bytes() -> Vec<u8> {
    // A HUFF table whose every byte code maps to dictionary entry 0, and one
    // CDIC phrase "A". Decoding one zero byte yields "A".
    let mut huff = vec![0u8; 0x18 + 1024 + 256];
    huff[..4].copy_from_slice(b"HUFF");
    huff[4..8].copy_from_slice(&0x18u32.to_be_bytes());
    huff[8..12].copy_from_slice(&0x18u32.to_be_bytes());
    huff[12..16].copy_from_slice(&0x418u32.to_be_bytes());
    for i in 0..256 {
        let v: u32 = 0x88; // codelen 8, terminator, maxcode high bits 0
        huff[0x18 + 4 * i..0x18 + 4 * i + 4].copy_from_slice(&v.to_be_bytes());
    }
    let mut cdic = vec![0u8; 21];
    cdic[..4].copy_from_slice(b"CDIC");
    cdic[4..8].copy_from_slice(&0x10u32.to_be_bytes());
    cdic[8..12].copy_from_slice(&1u32.to_be_bytes()); // phrases
    cdic[12..16].copy_from_slice(&0u32.to_be_bytes()); // bits
    cdic[16..18].copy_from_slice(&2u16.to_be_bytes()); // phrase offset
    cdic[18..20].copy_from_slice(&0x8001u16.to_be_bytes()); // literal, one byte
    cdic[20] = b'A';
    mobi_with(0, 17480, "\0", vec![huff, cdic])
}

#[test]
fn mobi_huff_cdic_is_read() {
    let bytes = mobi_huff_bytes();
    for ending in ["mobi", "azw3"] {
        let t = ok(ending, &bytes);
        has(&t, "A");
    }
}

#[test]
fn mobi_family() {
    let html = "<html><body><h1>书 HTML</h1><p>正文 Mobi text</p></body></html>";
    let bytes = mobi_bytes(0, html);
    for ending in ["mobi", "azw", "azw3", "prc"] {
        let t = ok(ending, &bytes);
        has(&t, "书 HTML");
        has(&t, "正文 Mobi text");
    }
    let locked = mobi_bytes(1, html);
    assert_eq!(read("mobi", &locked).unwrap_err(), Error::Locked);
}

fn chm_bytes() -> Vec<u8> {
    // An uncompressed CHM: ITSF/ITSP header, one PMGL leaf, then the data.
    fn cword(mut v: u64) -> Vec<u8> {
        let mut groups = vec![(v & 0x7F) as u8];
        v >>= 7;
        while v > 0 {
            groups.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
        groups.reverse();
        groups
    }
    let files: &[(&str, &str)] = &[
        ("/a.html", "<html><body><p>第一页 CHM One</p><script>BAD()</script></body></html>"),
        ("/index.html", "<html><body><h1>首页 CHM Index</h1><p>第二页 Two</p></body></html>"),
    ];
    let mut data = Vec::new();
    let mut entries = Vec::new();
    for (name, content) in files {
        entries.push((*name, data.len() as u64, content.len() as u64));
        data.extend_from_slice(content.as_bytes());
    }
    let mut body = Vec::new();
    for (name, start, len) in &entries {
        body.extend_from_slice(&cword(name.len() as u64));
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(&cword(0));
        body.extend_from_slice(&cword(*start));
        body.extend_from_slice(&cword(*len));
    }
    let block_len = 0x1000usize;
    let mut pmgl = vec![0u8; block_len];
    pmgl[..4].copy_from_slice(b"PMGL");
    let used = 0x14 + body.len();
    pmgl[4..8].copy_from_slice(&((block_len - used) as u32).to_le_bytes());
    pmgl[0x10..0x14].copy_from_slice(&(-1i32).to_le_bytes());
    pmgl[0x14..used].copy_from_slice(&body);

    let itsp_at = 0x60usize;
    let pmgl_at = itsp_at + 0x54;
    let data_at = pmgl_at + block_len;
    let mut out = vec![0u8; data_at];
    out[..4].copy_from_slice(b"ITSF");
    out[4..8].copy_from_slice(&3u32.to_le_bytes());
    out[8..12].copy_from_slice(&0x60u32.to_le_bytes());
    out[0x48..0x50].copy_from_slice(&(itsp_at as u64).to_le_bytes());
    out[0x50..0x58].copy_from_slice(&((0x54 + block_len) as u64).to_le_bytes());
    out[0x58..0x60].copy_from_slice(&(data_at as u64).to_le_bytes());
    out[itsp_at..itsp_at + 4].copy_from_slice(b"ITSP");
    out[itsp_at + 4..itsp_at + 8].copy_from_slice(&1u32.to_le_bytes());
    out[itsp_at + 8..itsp_at + 12].copy_from_slice(&0x54u32.to_le_bytes());
    out[itsp_at + 0x10..itsp_at + 0x14].copy_from_slice(&(block_len as u32).to_le_bytes());
    out[itsp_at + 0x1C..itsp_at + 0x20].copy_from_slice(&(-1i32).to_le_bytes());
    out[itsp_at + 0x20..itsp_at + 0x24].copy_from_slice(&0i32.to_le_bytes());
    out[pmgl_at..pmgl_at + block_len].copy_from_slice(&pmgl);
    out.extend_from_slice(&data);
    out
}

#[test]
fn chm_is_read() {
    let t = ok("chm", &chm_bytes());
    has(&t, "首页 CHM Index");
    has(&t, "第二页 Two");
    has(&t, "第一页 CHM One");
    hasnt(&t, "BAD()");
    assert!(t.pages >= 2);
}

// ------------------------------------------------------------- mail, notes

#[test]
fn eml_is_read() {
    // Subject is UTF-8 base64: 邮件主题
    let subject = base64("邮件主题".as_bytes());
    let plain = base64("邮件正文 Plain body".as_bytes());
    let eml = format!(
        "From: a@example.com\r\nTo: b@example.com\r\nSubject: =?UTF-8?B?{subject}?=\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{plain}\r\n--B\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><p>HTML 部分</p><script>BAD()</script></body></html>\r\n--B\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"x.bin\"\r\n\r\nATTACHMENT_BAD\r\n--B--\r\n"
    );
    let t = ok("eml", eml.as_bytes());
    has(&t, "邮件主题");
    has(&t, "邮件正文 Plain body");
    has(&t, "HTML 部分");
    hasnt(&t, "BAD()");
    hasnt(&t, "ATTACHMENT_BAD");
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

#[test]
fn enex_is_read() {
    let enex = r#"<?xml version="1.0" encoding="UTF-8"?>
<en-export><note><title>笔记 Title</title><content><![CDATA[<html><body><h1>标题 HEAD</h1><p>正文 ENEX</p><script>BAD()</script></body></html>]]></content><resource><data>RESOURCE_BAD</data></resource></note></en-export>"#;
    let t = ok("enex", enex.as_bytes());
    has(&t, "笔记 Title");
    has(&t, "标题 HEAD");
    has(&t, "正文 ENEX");
    hasnt(&t, "RESOURCE_BAD");
    hasnt(&t, "BAD()");
    assert_eq!(t.pages, 1);
}

// ---------------------------------------------------------------- misnamed

#[test]
fn contents_win_over_the_name() {
    let docx = docx_bytes();
    let t = ok("doc", &docx);
    has(&t, "第一段 中文 Text");
    has(&t, "脚注 FOOTNOTE");

    let html = b"<html><body><p>HTML called doc</p></body></html>";
    let t = ok("doc", html);
    has(&t, "HTML called doc");

    let rtf = b"{\\rtf1\\ansi RTF called doc\\par}";
    let t = ok("doc", rtf);
    has(&t, "RTF called doc");

    let gbk = [0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
    let t = ok("md", &gbk);
    has(&t, "中文测试");
}

// ---------------------------------------------------------------- locked

#[test]
fn encrypted_office_is_locked() {
    let bytes = cfb(&[("EncryptedPackage", b"whatever")]);
    for ending in ["doc", "xls", "ppt"] {
        assert_eq!(read(ending, &bytes).unwrap_err(), Error::Locked, "{ending}");
    }
}

// ---------------------------------------------------------------- damaged

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0
    }
}

fn damaged_inputs() -> Vec<(&'static str, Vec<u8>)> {
    let md = "# 标题\n\n正文 **粗体** 与 English text。\n".as_bytes().to_vec();
    let html = b"<html><body><h1>Title</h1><p>Text &amp; more</p><script>x</script></body></html>".to_vec();
    vec![
        ("txt", "中文文本 text\r\n第二段 paragraph\r\n".as_bytes().to_vec()),
        ("md", md),
        ("html", html),
        ("docx", docx_bytes()),
        ("odt", zip(&[("content.xml", b"<office:document-content xmlns:office=\"o\" xmlns:text=\"t\"><office:body><office:text><text:p>Text</text:p></office:text></office:body></office:document-content>")])),
        ("pptx", zip(&[("ppt/presentation.xml", b"<p/>"), ("ppt/slides/slide1.xml", SLIDE1.as_bytes())])),
        ("xlsx", xlsx_bytes()),
        ("doc", doc_binary()),
        ("xls", cfb(&[("Workbook", &biff8())])),
        ("ppt", ppt_binary()),
        ("rtf", "{\\rtf1\\ansi 中文 text\\par}".as_bytes().to_vec()),
        ("epub", epub_bytes()),
        ("fb2", b"<FictionBook><body><section><p>Text</p></section></body></FictionBook>".to_vec()),
        ("mobi", mobi_bytes(0, "<html><body>Text</body></html>")),
        ("chm", chm_bytes()),
        ("eml", b"Subject: Test\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nBody text\r\n".to_vec()),
    ]
}

#[test]
fn two_thousand_damaged_versions_per_sample() {
    let mut rng = Rng(0x5EED_1234_ABCD_0001);
    for (ending, sample) in damaged_inputs() {
        for round in 0..2000 {
            let mut bytes = sample.clone();
            match rng.next() % 4 {
                0 => {
                    if !bytes.is_empty() {
                        let at = (rng.next() as usize) % bytes.len();
                        bytes[at] ^= (rng.next() as u8) | 1;
                    }
                }
                1 => {
                    let cut = (rng.next() as usize) % (bytes.len() + 1);
                    bytes.truncate(cut);
                }
                2 => {
                    if !bytes.is_empty() {
                        let at = (rng.next() as usize) % bytes.len();
                        bytes[at] = (rng.next() & 0xFF) as u8;
                    }
                }
                _ => {
                    if !bytes.is_empty() {
                        let at = (rng.next() as usize) % bytes.len();
                        bytes.insert(at, 0);
                    }
                }
            }
            let start = std::time::Instant::now();
            let result = std::panic::catch_unwind(|| {
                let progress = Progress::default();
                let _ = extract_bytes(&bytes, ending, &progress);
            });
            assert!(result.is_ok(), "{ending} panicked in round {round}");
            let elapsed = start.elapsed();
            assert!(
                elapsed < std::time::Duration::from_secs(2),
                "{ending} took {elapsed:?} in round {round}"
            );
        }
    }
}

#[test]
fn stop_is_honoured() {
    let progress = Progress::default();
    progress.stop();
    let docx = docx_bytes();
    let pptx = zip(&[
        ("ppt/presentation.xml", b"<p/>"),
        ("ppt/slides/slide1.xml", SLIDE1.as_bytes()),
        ("ppt/slides/slide2.xml", SLIDE2.as_bytes()),
    ]);
    let cases: [(&str, Vec<u8>); 5] = [
        ("txt", "中文 text\n".repeat(1000).into_bytes()),
        ("md", "# 标题\n\n正文\n".repeat(1000).into_bytes()),
        ("docx", docx),
        ("pptx", pptx),
        ("epub", epub_bytes()),
    ];
    for (ending, bytes) in cases {
        assert_eq!(
            extract_bytes(&bytes, ending, &progress).unwrap_err(),
            Error::Stopped,
            "{ending} did not stop"
        );
    }
    assert_eq!(extract_bytes(b"x\0", "", &progress).unwrap_err(), Error::Unknown);
}

#[test]
fn a_document_is_cut_at_max_chars() {
    let big = "中".repeat(MAX_CHARS + 1000);
    let t = ok("txt", big.as_bytes());
    assert!(t.cut);
    assert_eq!(t.text.chars().count(), MAX_CHARS);
}

#[test]
fn real_public_samples() {
    // Samples are not committed; set DOC_TEXT_SAMPLES to the directory that
    // holds real files made by Word, Excel, PowerPoint, KindleGen and so on.
    let Ok(dir) = std::env::var("DOC_TEXT_SAMPLES") else { return };
    let cases = [
        ("changes-in-footnote.doc", "newly added text here"),
        ("bug-fixes.xls", "Bug Number"),
        ("tdf168736-1.ppt", "Grundstruktur"),
        ("pg11.mobi", "Alice's Adventures in Wonderland"),
        ("pg11.epub", "Alice's Adventures in Wonderland"),
        ("sct-inner-content.docx", "P1"),
        ("tdf122471.xlsx", "Mennyiség"),
        ("narrow-placeholder-no-wrap.pptx", "First contact"),
        ("hello.odt", "Hello world!"),
    ];
    for (name, needle) in cases {
        let path = Path::new(&dir).join(name);
        if !path.is_file() {
            continue;
        }
        let t = extract(&path, &Progress::default()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        has(&t, needle);
    }
}

#[test]
fn format_table_covers_the_brief() {
    let mut endings: Vec<&str> = doc_text::FORMATS.iter().flat_map(|f| f.endings.iter().copied()).collect();
    endings.sort_unstable();
    for wanted in [
        "txt", "text", "log", "csv", "tsv", "json", "yaml", "yml", "ini", "srt", "ass", "ssa", "vtt",
        "lrc", "md", "markdown", "mdx", "tex", "ltx", "latex", "bib", "typ", "rst", "org", "adoc",
        "html", "htm", "xhtml", "mhtml", "mht", "ipynb", "docx", "docm", "dotx", "dotm", "doc",
        "dot", "wps", "rtf", "odt", "fodt", "pptx", "pptm", "ppsx", "ppt", "pps", "dps", "odp",
        "xlsx", "xlsm", "xls", "et", "ods", "epub", "fb2", "mobi", "azw", "azw3", "prc", "chm",
        "eml", "enex",
    ] {
        assert!(endings.contains(&wanted), "endings lack {wanted}");
    }
}
