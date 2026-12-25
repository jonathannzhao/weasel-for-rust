// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Markup languages: what a person wrote, not the orders given to a program.
use super::util::{decode, decode_entities, is_cjk, Out};
use crate::{Error, Input, Text};

pub fn read(input: &Input) -> Result<Text, Error> {
    if matches!(
        super::util::kind(input.bytes),
        super::util::Kind::Zip
            | super::util::Kind::Compound
            | super::util::Kind::Rtf
            | super::util::Kind::Palm
            | super::util::Kind::Html
    ) {
        if let Some(result) = super::content(input) {
            return result;
        }
    }
    let s = decode(input.bytes);
    let mut out = Out::with_capacity(s.len() / 2);
    match input.ending {
        "tex" | "ltx" | "latex" => tex(&s, &mut out),
        "bib" => bib(&s, &mut out),
        "typ" => typst(&s, &mut out),
        "rst" => rst(&s, &mut out),
        "org" => org(&s, &mut out),
        "adoc" => adoc(&s, &mut out),
        _ => markdown(&s, &mut out),
    }
    out.finish_wrapped_with(input.progress)
}

// ---------------------------------------------------------------- Markdown

fn markdown(s: &str, out: &mut Out) {
    let mut para = String::new();
    let mut fence: Option<char> = None;
    let mut in_front = false;
    let mut in_comment = false;
    let mut indented = false;
    let mut first_line = true;

    let flush = |para: &mut String, out: &mut Out| {
        if !para.trim().is_empty() {
            out.push(para);
            out.end_line();
        }
        para.clear();
    };

    let mut lines = s.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if first_line {
            first_line = false;
            if trimmed == "---" {
                in_front = true;
                continue;
            }
        }
        if in_front {
            if trimmed == "---" || trimmed == "..." {
                in_front = false;
            }
            continue;
        }
        if in_comment {
            if trimmed.contains("-->") {
                in_comment = false;
            }
            continue;
        }
        if let Some(f) = fence {
            if trimmed.starts_with(&f.to_string().repeat(3)) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush(&mut para, out);
            fence = trimmed.chars().next();
            continue;
        }
        if trimmed.starts_with("<!--") {
            flush(&mut para, out);
            if !trimmed.contains("-->") {
                in_comment = true;
            }
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, out);
            indented = false;
            continue;
        }
        // An indented code block, but not an indented continuation of a list.
        if line.starts_with("    ") || line.starts_with('\t') {
            if para.is_empty() {
                indented = true;
            }
            if indented {
                continue;
            }
        } else {
            indented = false;
        }
        if trimmed.starts_with("import ") || trimmed.starts_with("export ") {
            flush(&mut para, out);
            continue;
        }
        // A link reference definition is an address.
        if trimmed.starts_with('[') && trimmed.contains("]:") {
            flush(&mut para, out);
            continue;
        }
        if trimmed.chars().all(|c| c == '=' || c == '-') && trimmed.len() >= 3 {
            // The underline of a setext heading; the heading itself is kept.
            continue;
        }
        if trimmed.chars().all(|c| c == '*' || c == '_' || c == '-') && trimmed.len() >= 3 {
            flush(&mut para, out);
            continue;
        }
        let mut t = trimmed;
        if t.starts_with('>') {
            t = t.trim_start_matches('>').trim_start();
        }
        if t.starts_with('#') {
            t = t.trim_start_matches('#').trim_start();
        }
        // List markers, including task boxes.
        t = strip_list_marker(t);
        if t.starts_with("|") || t.contains('|') {
            flush(&mut para, out);
            if t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
                continue;
            }
            for cell in t.split('|') {
                let c = md_inline(cell.trim());
                if !c.is_empty() {
                    out.push(&c);
                    out.end_line();
                }
            }
            continue;
        }
        // Prose without any markdown punctuation needs no per-character
        // pass; this is the common case in a Chinese document.
        if !t.as_bytes().iter().any(|b| matches!(b, b'\\' | b'`' | b'!' | b'[' | b'<' | b'*' | b'_' | b'~' | b'&')) {
            if !t.is_empty() {
                if !para.is_empty() {
                    let a = para.chars().last();
                    let b = t.chars().next();
                    if !(a.is_some_and(is_cjk) && b.is_some_and(is_cjk)) {
                        para.push(' ');
                    }
                }
                para.push_str(t);
            }
            continue;
        }
        let cleaned = md_inline(t);
        if cleaned.is_empty() {
            continue;
        }
        if !para.is_empty() {
            let a = para.chars().last();
            let b = cleaned.chars().next();
            if !(a.is_some_and(is_cjk) && b.is_some_and(is_cjk)) {
                para.push(' ');
            }
        }
        para.push_str(&cleaned);
    }
    flush(&mut para, out);
}

fn strip_list_marker(s: &str) -> &str {
    let t = s.trim_start();
    let mut rest = t;
    if let Some(r) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")).or_else(|| rest.strip_prefix("+ ")) {
        rest = r;
    } else {
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let after = &rest[digits..];
            if let Some(r) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
                rest = r;
            }
        }
    }
    rest = rest.strip_prefix("[ ] ").or_else(|| rest.strip_prefix("[x] ")).or_else(|| rest.strip_prefix("[X] ")).unwrap_or(rest);
    rest
}

fn md_inline(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '`' => {
                let n = chars[i..].iter().take_while(|c| **c == '`').count();
                i += n;
                // Inline code is still a word; only its ticks go.
                while i < chars.len() && chars[i] != '`' {
                    out.push(chars[i]);
                    i += 1;
                }
                while i < chars.len() && chars[i] == '`' {
                    i += 1;
                }
            }
            '!' if i + 1 < chars.len() && chars[i + 1] == '[' => {
                if let Some((text, end)) = link_text(&chars, i + 1) {
                    out.push_str(&md_inline(&text));
                    i = skip_target(&chars, end);
                } else {
                    i += 1;
                }
            }
            '[' => {
                if let Some((text, end)) = link_text(&chars, i) {
                    out.push_str(&md_inline(&text));
                    i = skip_target(&chars, end);
                } else {
                    i += 1;
                }
            }
            '<' => {
                if let Some(end) = chars[i..].iter().position(|c| *c == '>') {
                    let inside: String = chars[i + 1..i + end].iter().collect();
                    let inside_t = inside.trim();
                    if inside_t.contains("://") || inside_t.contains('@') || is_tag(&inside_t) {
                        i += end + 1;
                        continue;
                    }
                }
                out.push('<');
                i += 1;
            }
            '*' | '_' | '~' => i += 1,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    decode_entities(&out).into_owned()
}

fn is_tag(s: &str) -> bool {
    let first = s.chars().next().unwrap_or(' ');
    first.is_ascii_alphabetic() || first == '/' || first == '!'
}

fn link_text(chars: &[char], at: usize) -> Option<(String, usize)> {
    if chars.get(at) != Some(&'[') {
        return None;
    }
    let mut depth = 0usize;
    for i in at..chars.len() {
        match chars[i] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((chars[at + 1..i].iter().collect(), i + 1));
                }
            }
            _ => {}
        }
    }
    None
}

fn skip_target(chars: &[char], at: usize) -> usize {
    if chars.get(at) == Some(&'(') {
        let mut depth = 0usize;
        for (i, c) in chars.iter().enumerate().skip(at) {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
        }
        return chars.len();
    }
    if chars.get(at) == Some(&'[') {
        if let Some(end) = chars[at..].iter().position(|c| *c == ']') {
            return at + end + 1;
        }
    }
    at
}

// --------------------------------------------------------------------- TeX

const SKIP_ENVS: &[&str] = &[
    "equation", "equation*", "align", "align*", "alignat", "alignat*", "gather", "gather*",
    "multline", "multline*", "eqnarray", "eqnarray*", "math", "displaymath", "split", "array",
    "matrix", "pmatrix", "bmatrix", "vmatrix", "Vmatrix", "cases", "tikzpicture", "pgfpicture",
    "lstlisting", "verbatim", "Verbatim", "minted", "comment", "filecontents", "filecontents*",
    "theindex", "song", "figure*",
];

const BLOCK_ENVS: &[&str] = &[
    "document", "itemize", "enumerate", "description", "center", "flushleft", "flushright",
    "quote", "quotation", "verse", "abstract", "table", "table*", "figure", "tabular", "tabular*",
    "thebibliography", "titlepage", "appendix", "multicols", "minipage",
];

const KEEP_ARG: &[&str] = &[
    "section", "subsection", "subsubsection", "paragraph", "subparagraph", "chapter", "part",
    "title", "author", "date", "thanks", "textbf", "textit", "textsl", "textsc", "textrm",
    "textsf", "texttt", "textup", "textmd", "emph", "underline", "uline", "mbox", "fbox",
    "caption", "footnote", "footnotetext", "text", "ensuremath", "hbox", "centerline",
    "MakeUppercase", "MakeLowercase", "uppercase", "lowercase", "so", "enquote", "foreignlanguage",
    "begin", "end",
];

const DROP_ARG: &[&str] = &[
    "cite", "citep", "citet", "citealp", "citeauthor", "citeyear", "ref", "pageref", "eqref",
    "autoref", "nameref", "label", "includegraphics", "url", "href", "address", "bibliography",
    "bibliographystyle", "index", "glossary", "hypersetup", "input", "include", "graphicspath",
    "documentclass", "usepackage", "RequirePackage", "newcommand", "renewcommand", "providecommand",
    "def", "gdef", "edef", "xdef", "let", "newenvironment", "renewenvironment", "setlength",
    "addtolength", "setcounter", "addtocounter", "pagestyle", "thispagestyle", "pagenumbering",
    "vspace", "hspace", "rule", "vskip", "hskip", "kern", "mkern", "phantom", "vphantom",
    "hphantom", "lstinputlisting", "inputminted", "todo", "marginpar", "color", "definecolor",
    "geometry", "linespread", "fontsize", "selectfont", "cline", "hline", "toprule", "midrule",
    "bottomrule", "multicolumn", "multirow", "raisebox", "parbox", "scalebox", "resizebox",
    "rotatebox", "linebreak", "nolinebreak", "pagebreak", "newpage", "clearpage", "tableofcontents",
    "listoffigures", "listoftables", "printbibliography", "nocite", "keywords", "maketitle",
    "abstractname", "appendixname",
];

fn tex(s: &str, out: &mut Out) {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    let mut skip_env: Option<String> = None;
    while i < c.len() {
        if let Some(env) = skip_env.clone() {
            if c[i] == '\\' && word_at(&c, i + 1, "end") {
                let mut j = i + 4;
                while j < c.len() && c[j].is_whitespace() {
                    j += 1;
                }
                if c.get(j) == Some(&'{') {
                    if let Some((name, end)) = group(&c, j) {
                        if name.trim() == env {
                            skip_env = None;
                            i = end;
                            continue;
                        }
                    }
                }
            }
            i += 1;
            continue;
        }
        match c[i] {
            '%' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '$' => {
                let double = c.get(i + 1) == Some(&'$');
                i += if double { 2 } else { 1 };
                while i < c.len() {
                    if c[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    if c[i] == '$' {
                        if double && c.get(i + 1) == Some(&'$') {
                            i += 2;
                            break;
                        }
                        if !double {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            '\\' => {
                i = tex_command(&c, i, out, &mut skip_env);
            }
            '\n' => {
                let mut j = i;
                let mut newlines = 0usize;
                while j < c.len() && (c[j] == '\n' || c[j] == ' ' || c[j] == '\t' || c[j] == '\r') {
                    if c[j] == '\n' {
                        newlines += 1;
                    }
                    j += 1;
                }
                if newlines >= 2 {
                    out.end_line();
                } else {
                    out.space();
                }
                i = j;
            }
            '~' => {
                out.space();
                i += 1;
            }
            '&' => {
                out.end_line();
                i += 1;
            }
            '{' | '}' => i += 1,
            '\u{00A0}' => {
                out.space();
                i += 1;
            }
            ch => {
                out.push_char(ch);
                i += 1;
            }
        }
    }
    out.end_line();
}

fn word_at(c: &[char], at: usize, word: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    c.len() >= at + w.len() && c[at..at + w.len()] == w[..]
}

fn group(c: &[char], at: usize) -> Option<(String, usize)> {
    if c.get(at) != Some(&'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = at;
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((c[at + 1..i].iter().collect(), i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn skip_optional(c: &[char], mut i: usize) -> usize {
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    if c.get(i) != Some(&'[') {
        return i;
    }
    let mut depth = 0usize;
    while i < c.len() {
        match c[i] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn tex_command(c: &[char], at: usize, out: &mut Out, skip_env: &mut Option<String>) -> usize {
    let mut i = at + 1;
    if i >= c.len() {
        return i;
    }
    if !c[i].is_alphabetic() {
        let ch = c[i];
        i += 1;
        return match ch {
            '\\' => {
                out.end_line();
                skip_optional(c, i)
            }
            '%' | '&' | '_' | '#' | '$' | '{' | '}' => {
                out.push_char(ch);
                i
            }
            ' ' | ',' | ';' | ':' | '!' => {
                out.space();
                i
            }
            '(' | '[' => {
                // Inline or display math opened with a control symbol.
                let close = if ch == '(' { ')' } else { ']' };
                let mut j = i;
                while j + 1 < c.len() {
                    if c[j] == '\\' && c[j + 1] == close {
                        return j + 2;
                    }
                    j += 1;
                }
                c.len()
            }
            '\'' | '`' | '^' | '"' | '~' | '=' | '.' | 'u' | 'v' | 'H' | 'c' | 'k' | 'r' | 'b' | 'd' => {
                // An accent: the base letter follows, in a group or alone.
                if c.get(i) == Some(&'{') {
                    i
                } else if i < c.len() && !c[i].is_whitespace() {
                    out.push_char(c[i]);
                    i + 1
                } else {
                    i
                }
            }
            '-' => {
                out.push_char('–');
                i
            }
            _ => i,
        };
    }
    let start = i;
    while i < c.len() && c[i].is_alphabetic() {
        i += 1;
    }
    let name: String = c[start..i].iter().collect();
    match name.as_str() {
        "begin" => {
            let j = skip_optional(c, i);
            if let Some((env, end)) = group(c, j) {
                let env = env.trim().to_string();
                if SKIP_ENVS.contains(&env.as_str()) {
                    *skip_env = Some(env);
                } else if BLOCK_ENVS.contains(&env.as_str()) {
                    out.end_line();
                }
                return end;
            }
            i
        }
        "end" => {
            let j = skip_optional(c, i);
            if let Some((env, end)) = group(c, j) {
                if BLOCK_ENVS.contains(&env.trim()) {
                    out.end_line();
                }
                return end;
            }
            i
        }
        "par" | "newline" | "linebreak" | "newpage" | "clearpage" | "pagebreak" | "item" => {
            out.end_line();
            i
        }
        "href" => {
            let j = skip_optional(c, i);
            let Some((_, after_url)) = group(c, j) else { return i };
            // The first group is the address; the second is what is read.
            if c.get(after_url) == Some(&'{') {
                after_url
            } else {
                after_url
            }
        }
        "textcolor" | "colorbox" => {
            // The first argument is a colour; the second is text.
            let j = skip_optional(c, i);
            let Some((_, after)) = group(c, j) else { return i };
            after
        }
        "fcolorbox" | "multicolumn" | "multirow" => {
            // Two formatting arguments, then the text.
            let j = skip_optional(c, i);
            let Some((_, after)) = group(c, j) else { return i };
            let j = skip_optional(c, after);
            let Some((_, after)) = group(c, j) else { return after };
            after
        }
        "raisebox" | "parbox" | "scalebox" | "resizebox" | "rotatebox" => {
            // A length or factor, then the text.
            let j = skip_optional(c, i);
            let Some((_, after)) = group(c, j) else { return i };
            after
        }
        "verb" | "lstinline" => {
            let Some(&delim) = c.get(i) else { return i };
            let mut j = i + 1;
            while j < c.len() && c[j] != delim {
                j += 1;
            }
            j + 1
        }
        "textbackslash" => {
            out.push_char('\\');
            i
        }
        "ldots" | "dots" | "textellipsis" => {
            out.push("…");
            i
        }
        "textendash" => {
            out.push_char('–');
            i
        }
        "textemdash" => {
            out.push_char('—');
            i
        }
        "textquoteleft" => {
            out.push_char('‘');
            i
        }
        "textquoteright" => {
            out.push_char('’');
            i
        }
        "textquotedblleft" => {
            out.push_char('“');
            i
        }
        "textquotedblright" => {
            out.push_char('”');
            i
        }
        "textbullet" => {
            out.push_char('•');
            i
        }
        "ss" => {
            out.push("ß");
            i
        }
        "ae" => {
            out.push("æ");
            i
        }
        "AE" => {
            out.push("Æ");
            i
        }
        "oe" => {
            out.push("œ");
            i
        }
        "OE" => {
            out.push("Œ");
            i
        }
        "o" => {
            out.push_char('ø');
            i
        }
        "O" => {
            out.push_char('Ø');
            i
        }
        "aa" => {
            out.push_char('å');
            i
        }
        "AA" => {
            out.push_char('Å');
            i
        }
        "l" => {
            out.push_char('ł');
            i
        }
        "L" => {
            out.push_char('Ł');
            i
        }
        "i" => {
            out.push_char('ı');
            i
        }
        "j" => {
            out.push_char('ȷ');
            i
        }
        "quad" | "qquad" | "enspace" | "thinspace" | "space" | "nobreakspace" => {
            out.space();
            i
        }
        _ => {
            if DROP_ARG.contains(&name.as_str()) {
                return skip_args(c, skip_optional(c, i));
            }
            if KEEP_ARG.contains(&name.as_str()) {
                return skip_optional(c, i);
            }
            // An unknown command: if a group follows it, that group is
            // usually the text (or a length); keep it, since losing a word is
            // worse than keeping a number.
            skip_optional(c, i)
        }
    }
}

/// Skips every group that follows a command whose arguments are all code.
fn skip_args(c: &[char], mut i: usize) -> usize {
    loop {
        while i < c.len() && c[i].is_whitespace() {
            i += 1;
        }
        if c.get(i) == Some(&'{') {
            i = skip_balanced(c, i, '{', '}');
        } else if c.get(i) == Some(&'[') {
            i = skip_balanced(c, i, '[', ']');
        } else {
            return i;
        }
    }
}

fn bib(s: &str, out: &mut Out) {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < c.len() {
        if c[i] != '@' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        let ns = j;
        while j < c.len() && c[j].is_alphabetic() {
            j += 1;
        }
        let kind: String = c[ns..j].iter().collect::<String>().to_ascii_lowercase();
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        if !matches!(c.get(j), Some('{') | Some('(')) {
            i += 1;
            continue;
        }
        let close = if c[j] == '{' { '}' } else { ')' };
        let open = c[j];
        j += 1;
        if matches!(kind.as_str(), "comment" | "string" | "preamble") {
            i = skip_balanced(&c, j - 1, open, close);
            continue;
        }
        // Key up to the first comma at depth zero.
        let mut depth = 0usize;
        while j < c.len() {
            match c[j] {
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                ',' if depth == 0 => {
                    j += 1;
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        while j < c.len() {
            while j < c.len() && (c[j].is_whitespace() || c[j] == ',') {
                j += 1;
            }
            if j >= c.len() || c[j] == close {
                j += 1;
                break;
            }
            let fs = j;
            while j < c.len() && (c[j].is_alphanumeric() || c[j] == '-' || c[j] == '_') {
                j += 1;
            }
            let field: String = c[fs..j].iter().collect::<String>().to_ascii_lowercase();
            if j == fs {
                // Not a field name (damaged input): step over it, never spin.
                j += 1;
                continue;
            }
            while j < c.len() && c[j].is_whitespace() {
                j += 1;
            }
            if c.get(j) != Some(&'=') {
                break;
            }
            j += 1;
            while j < c.len() && c[j].is_whitespace() {
                j += 1;
            }
            let value = if c.get(j) == Some(&'{') {
                let (v, end) = group(&c, j).unwrap_or((String::new(), j + 1));
                j = end;
                v
            } else if c.get(j) == Some(&'"') {
                let vs = j + 1;
                let mut k = vs;
                while k < c.len() && c[k] != '"' {
                    if c[k] == '\\' {
                        k += 1;
                    }
                    k += 1;
                }
                let v: String = c[vs..k.min(c.len())].iter().collect();
                j = (k + 1).min(c.len());
                v
            } else {
                let vs = j;
                while j < c.len() && c[j] != ',' && c[j] != close {
                    j += 1;
                }
                c[vs..j].iter().collect()
            };
            if field == "title" {
                let plain = tex_plain(&value);
                if !plain.trim().is_empty() {
                    out.push(plain.trim());
                    out.end_line();
                }
            }
            // Skip to the next comma at this level.
            let mut d = 0usize;
            while j < c.len() {
                match c[j] {
                    '{' => d += 1,
                    '}' if d > 0 => d -= 1,
                    ',' if d == 0 => {
                        j += 1;
                        break;
                    }
                    _ => {}
                }
                if d == 0 && c[j] == close {
                    break;
                }
                j += 1;
            }
        }
        i = j;
    }
}

fn skip_balanced(c: &[char], at: usize, open: char, close: char) -> usize {
    let mut depth = 0usize;
    let mut i = at;
    while i < c.len() {
        let ch = c[i];
        if ch == '\\' {
            i += 2;
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    c.len()
}

fn tex_plain(s: &str) -> String {
    let mut o = Out::new();
    tex(s, &mut o);
    o.finish().text
}

// ------------------------------------------------------------------- Typst

fn typst(s: &str, out: &mut Out) {
    let mut in_code = false;
    let mut in_comment = false;
    let mut para = String::new();
    let flush = |para: &mut String, out: &mut Out| {
        if !para.trim().is_empty() {
            out.push(para);
            out.end_line();
        }
        para.clear();
    };
    for line in s.lines() {
        let t = line.trim();
        if in_comment {
            if t.contains("*/") {
                in_comment = false;
            }
            continue;
        }
        if t.starts_with("/*") {
            flush(&mut para, out);
            if !t.contains("*/") {
                in_comment = true;
            }
            continue;
        }
        if t.starts_with("```") {
            flush(&mut para, out);
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let line = typst_line(line);
        if line.trim().is_empty() {
            flush(&mut para, out);
            continue;
        }
        let mut t = line.trim();
        if t.starts_with('=') {
            flush(&mut para, out);
            t = t.trim_start_matches('=').trim_start();
        }
        t = strip_list_marker(t);
        if !para.is_empty() && !t.is_empty() {
            let a = para.chars().last();
            let b = t.chars().next();
            if !(a.is_some_and(is_cjk) && b.is_some_and(is_cjk)) {
                para.push(' ');
            }
        }
        para.push_str(t);
    }
    flush(&mut para, out);
}

fn typst_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut math = false;
    while i < chars.len() {
        // Comments run to the end of the line.
        if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        }
        if chars[i] == '$' {
            math = !math;
            i += 1;
            continue;
        }
        if math {
            i += 1;
            continue;
        }
        if chars[i] == '#' {
            i += 1;
            if i < chars.len() && chars[i] == '[' {
                // #[] is content: keep it.
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '-') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            if matches!(
                name.as_str(),
                "set" | "show" | "let" | "import" | "include" | "export" | "if" | "for" | "while" | "return" | "context"
            ) {
                // A statement: the rest of the line is code, not prose.
                break;
            }
            // Function arguments are code; a following content block is text.
            while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '(') {
                if chars[i] == '(' {
                    i = skip_parens(&chars, i);
                } else {
                    i += 1;
                }
            }
            if i < chars.len() && chars[i] == '[' {
                i += 1;
            }
            continue;
        }
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '*' | '_' | '`' | '[' | ']' => i += 1,
            '<' => {
                // A label <name> is not a word.
                if let Some(end) = chars[i..].iter().position(|c| *c == '>') {
                    if end < 40 && !chars[i + 1..i + end].contains(&' ') {
                        i += end + 1;
                        continue;
                    }
                }
                out.push('<');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn skip_parens(c: &[char], at: usize) -> usize {
    let mut depth = 0usize;
    let mut i = at;
    while i < c.len() {
        match c[i] {
            '"' => {
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

// --------------------------------------------------------------------- RST

fn rst(s: &str, out: &mut Out) {
    let lines: Vec<&str> = s.lines().collect();
    let mut i = 0usize;
    let mut skipped_indent: Option<usize> = None;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if let Some(ind) = skipped_indent {
            if t.is_empty() || indent_of(line) > ind {
                i += 1;
                continue;
            }
            skipped_indent = None;
        }
        if t.is_empty() {
            i += 1;
            continue;
        }
        if t.starts_with("..") {
            // A directive, a comment or a footnote target; skip its indented body.
            let ind = indent_of(line);
            skipped_indent = Some(ind);
            i += 1;
            continue;
        }
        if t.ends_with("::") {
            out.push(t.trim_end_matches(':'));
            out.end_line();
            skipped_indent = Some(indent_of(line));
            i += 1;
            continue;
        }
        if is_rst_adornment(t) {
            i += 1;
            continue;
        }
        let mut text = t;
        text = strip_list_marker(text);
        let clean = rst_inline(text);
        if !clean.is_empty() {
            out.push(&clean);
            out.end_line();
        }
        i += 1;
    }
}

fn indent_of(s: &str) -> usize {
    s.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

fn is_rst_adornment(t: &str) -> bool {
    t.len() >= 3
        && t.chars().all(|c| {
            matches!(c, '=' | '-' | '`' | ':' | '.' | '\'' | '"' | '~' | '^' | '_' | '*' | '+' | '#')
        })
        && !t.chars().next().is_some_and(|c| c.is_alphanumeric())
}

fn rst_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == ':' {
            // :role:`text`
            if let Some(close) = chars[i + 1..].iter().position(|c| *c == ':') {
                let name: String = chars[i + 1..i + 1 + close].iter().collect();
                if name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') && !name.is_empty() {
                    i += close + 2;
                    continue;
                }
            }
            out.push(':');
            i += 1;
            continue;
        }
        if chars[i] == '`' {
            let double = chars.get(i + 1) == Some(&'`');
            i += if double { 2 } else { 1 };
            let mut text = String::new();
            while i < chars.len() {
                if double && chars[i] == '`' && chars.get(i + 1) == Some(&'`') {
                    i += 2;
                    break;
                }
                if !double && chars[i] == '`' {
                    i += 1;
                    break;
                }
                text.push(chars[i]);
                i += 1;
            }
            // A link is `text <url>`_: keep the text, drop the address.
            if let Some(at) = text.rfind(" <") {
                if text.ends_with('>') {
                    text.truncate(at);
                }
            }
            out.push_str(text.trim());
            continue;
        }
        if chars[i] == '*' || chars[i] == '_' {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// --------------------------------------------------------------------- Org

fn org(s: &str, out: &mut Out) {
    let mut block: Option<String> = None;
    let mut drawer = false;
    for line in s.lines() {
        let t = line.trim();
        let upper = t.to_ascii_uppercase();
        if let Some(name) = block.clone() {
            if upper.starts_with("#+END_") {
                block = None;
            } else if !matches!(name.as_str(), "SRC" | "EXAMPLE" | "EXPORT" | "COMMENT") {
                let clean = org_inline(t);
                if !clean.is_empty() {
                    out.push(&clean);
                    out.end_line();
                }
            }
            continue;
        }
        if upper.starts_with("#+BEGIN_") {
            let name = upper.trim_start_matches("#+BEGIN_").trim().to_string();
            block = Some(name);
            continue;
        }
        if drawer {
            if upper.starts_with(":END:") {
                drawer = false;
            }
            continue;
        }
        if upper.starts_with(":PROPERTIES:")
            || upper.starts_with(":LOGBOOK:")
            || upper.starts_with(":CLOCK:")
        {
            drawer = true;
            continue;
        }
        if t.starts_with("#+TITLE:") || t.starts_with("#+title:") {
            let rest = t.split_once(':').map(|(_, r)| r.trim()).unwrap_or("");
            if !rest.is_empty() {
                out.push(rest);
                out.end_line();
            }
            continue;
        }
        if t.starts_with("#+") || t.starts_with('#') || t.starts_with("SCHEDULED:") || t.starts_with("DEADLINE:") {
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let mut text = t;
        if text.starts_with('*') {
            text = text.trim_start_matches('*').trim_start();
            for kw in ["TODO ", "DONE ", "WAITING ", "NEXT "] {
                if let Some(r) = text.strip_prefix(kw) {
                    text = r;
                }
            }
            if let Some(idx) = text.find(" :") {
                if text[idx..].trim_end().ends_with(':') {
                    text = text[..idx].trim_end();
                }
            }
        }
        text = strip_list_marker(text);
        if text.starts_with('|') {
            for cell in text.split('|') {
                let c = org_inline(cell.trim());
                if !c.is_empty() && !c.chars().all(|x| x == '-') {
                    out.push(&c);
                    out.end_line();
                }
            }
            continue;
        }
        let clean = org_inline(text);
        if !clean.is_empty() {
            out.push(&clean);
            out.end_line();
        }
    }
}

fn org_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '[' && chars.get(i + 1) == Some(&'[') {
            if let Some(end) = find_pair(&chars, i + 2, ']', ']') {
                let inside: String = chars[i + 2..end].iter().collect();
                // [[url][text]] or [[url]]
                if let Some(sep) = inside.find("][") {
                    out.push_str(&inside[sep + 2..]);
                }
                i = end + 2;
                continue;
            }
        }
        if chars[i] == '\\' && i + 1 < chars.len() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if matches!(chars[i], '*' | '/' | '_' | '+' | '=' | '~') {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn find_pair(c: &[char], from: usize, a: char, b: char) -> Option<usize> {
    let mut i = from;
    while i + 1 < c.len() {
        if c[i] == a && c[i + 1] == b {
            return Some(i);
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------- AsciiDoc

fn adoc(s: &str, out: &mut Out) {
    let mut delimited: Option<char> = None;
    let mut comment_block = false;
    for line in s.lines() {
        let t = line.trim();
        if comment_block {
            if t == "////" {
                comment_block = false;
            }
            continue;
        }
        if t == "////" {
            comment_block = true;
            continue;
        }
        if t.starts_with("//") {
            continue;
        }
        if let Some(d) = delimited {
            if t.len() >= 4 && t.chars().all(|c| c == d) {
                delimited = None;
            } else if d == '|' {
                for cell in t.trim_matches('|').split('|') {
                    let c = adoc_inline(cell.trim());
                    if !c.is_empty() {
                        out.push(&c);
                        out.end_line();
                    }
                }
            } else if d == '_' {
                let c = adoc_inline(t);
                if !c.is_empty() {
                    out.push(&c);
                    out.end_line();
                }
            }
            continue;
        }
        if t.len() >= 4 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '.') || t.chars().all(|c| c == '+')) {
            delimited = t.chars().next();
            continue;
        }
        if t == "|===" {
            delimited = Some('|');
            continue;
        }
        if t == "____" {
            delimited = Some('_');
            continue;
        }
        if t.is_empty() {
            continue;
        }
        if t.starts_with(':') && t.contains(':') && !t.starts_with("::") {
            // An attribute line.
            continue;
        }
        if t.starts_with("include::")
            || t.starts_with("image::")
            || t.starts_with("toc::")
            || t.starts_with("ifdef::")
            || t.starts_with("ifndef::")
            || t.starts_with("endif::")
            || t.starts_with("footnote:[")
        {
            continue;
        }
        let mut text = t;
        if text.starts_with('=') {
            text = text.trim_start_matches('=').trim_start();
        }
        if text.starts_with('.') && !text.starts_with("..") {
            text = text[1..].trim_start();
        }
        text = strip_list_marker(text);
        let clean = adoc_inline(text);
        if !clean.is_empty() {
            out.push(&clean);
            out.end_line();
        }
    }
}

fn adoc_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        // url[text]
        if chars[i].is_ascii_alphanumeric() || chars[i] == 'h' {
            let rest: String = chars[i..].iter().take(8).collect();
            if rest.starts_with("http://") || rest.starts_with("https://") {
                let mut j = i;
                while j < chars.len() && chars[j] != '[' && !chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == '[' {
                    if let Some(end) = chars[j..].iter().position(|c| *c == ']') {
                        let text: String = chars[j + 1..j + end].iter().collect();
                        out.push_str(&text);
                        i = j + end + 1;
                        continue;
                    }
                }
                i = j;
                continue;
            }
        }
        if chars[i] == '<' && chars.get(i + 1) == Some(&'<') {
            if let Some(end) = chars[i + 2..].iter().position(|c| *c == '>') {
                let inside: String = chars[i + 2..i + 2 + end].iter().collect();
                if let Some(comma) = inside.find(',') {
                    out.push_str(&inside[comma + 1..]);
                } else {
                    out.push_str(&inside);
                }
                i += end + 4;
                continue;
            }
        }
        if matches!(chars[i], '*' | '_' | '`' | '+') {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
