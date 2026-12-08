//! The Files tab editor's syntax colours: a small hand-written lexer per language family (no grammar crates, no C build), fast enough to
//! run on every keystroke over a few thousand lines. It finds comments, strings, numbers, keywords, types, function names and, for KiCad's
//! and SolidCraft's s-expressions, the head word of each list. Pure; tested below.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok { Kw, Str, Num, Com, Fn, Type, Head, Prop }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang { Rust, C, Py, Js, Shell, Toml, Yaml, Json, Sexpr, Md, Plain }

/// The language of a file name.
pub fn lang_of(name: &str) -> Lang {
    let n = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let ext = n.rsplit_once('.').map_or("", |(_, e)| e);
    if n == "makefile" || n == "dockerfile" { return Lang::Shell }
    match ext {
        "rs" => Lang::Rust,
        "c" | "h" | "cc" | "cpp" | "hpp" | "ino" | "go" | "java" | "kt" | "swift" | "wgsl" | "css" => Lang::C,
        "py" => Lang::Py,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" => Lang::Js,
        "sh" | "bash" | "zsh" => Lang::Shell,
        "toml" | "ini" => Lang::Toml,
        "yaml" | "yml" => Lang::Yaml,
        "json" | "kicad_pro" | "kicad_prl" => Lang::Json,
        "kicad_sch" | "kicad_pcb" | "kicad_sym" | "kicad_mod" | "kicad_dru" | "sc" | "net" => Lang::Sexpr,
        "md" | "markdown" | "mdx" => Lang::Md,
        _ => Lang::Plain,
    }
}
/// The name the status line gives a language.
pub fn lang_name(l: Lang) -> &'static str {
    match l { Lang::Rust => "Rust", Lang::C => "C / C++", Lang::Py => "Python", Lang::Js => "TypeScript / JavaScript", Lang::Shell => "Shell", Lang::Toml => "TOML", Lang::Yaml => "YAML", Lang::Json => "JSON", Lang::Sexpr => "S-expression", Lang::Md => "Markdown", Lang::Plain => "Plain Text" } // i18n-ok: language names
}

fn keywords(l: Lang) -> &'static [&'static str] {
    match l {
        Lang::Rust => &["as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while"], // i18n-ok: language keywords, not words for a person
        Lang::C => &["auto", "break", "case", "char", "class", "const", "continue", "default", "delete", "do", "double", "else", "enum", "extern", "false", "float", "for", "func", "if", "import", "include", "inline", "int", "long", "namespace", "new", "nullptr", "package", "private", "public", "return", "short", "signed", "sizeof", "static", "struct", "switch", "template", "this", "true", "typedef", "union", "unsigned", "using", "var", "void", "volatile", "while", "fn", "let"],
        Lang::Py => &["and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield", "self"], // i18n-ok: language keywords, not words for a person
        Lang::Js => &["as", "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "from", "function", "if", "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "of", "private", "public", "readonly", "return", "static", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "yield"],
        Lang::Shell => &["case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in", "local", "return", "set", "then", "until", "while", "echo", "exit"],
        Lang::Toml | Lang::Yaml | Lang::Json => &["true", "false", "null", "yes", "no"],
        _ => &[],
    }
}

fn line_comment(l: Lang) -> &'static [&'static str] {
    match l { Lang::Rust | Lang::C | Lang::Js => &["//"], Lang::Py | Lang::Shell | Lang::Toml | Lang::Yaml => &["#"], Lang::Sexpr => &[";"], _ => &[] }
}

/// The coloured spans of `text` (byte ranges, in order, never overlapping).
pub fn spans(text: &str, l: Lang) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    if l == Lang::Plain || text.len() > 4 << 20 { return out }
    if l == Lang::Md { return md_spans(text) }
    let b = text.as_bytes();
    let kws = keywords(l);
    let lc = line_comment(l);
    let block = matches!(l, Lang::Rust | Lang::C | Lang::Js);
    let mut i = 0;
    let mut line_start = true;
    let mut prev_open = false; // the last token was `(`: an s-expression's head word comes next
    while i < b.len() {
        let c = b[i];
        if c == b'\n' { line_start = true; i += 1; continue }
        if c == b' ' || c == b'\t' || c == b'\r' { i += 1; continue }
        let at_line_start = std::mem::replace(&mut line_start, false);
        // comments
        if lc.iter().any(|p| text[i..].starts_with(p)) && !(l == Lang::Shell && c == b'#' && i > 0 && b[i - 1] == b'$') {
            let e = text[i..].find('\n').map_or(b.len(), |k| i + k);
            out.push((i..e, Tok::Com)); i = e; continue;
        }
        if block && text[i..].starts_with("/*") {
            let e = text[i + 2..].find("*/").map_or(b.len(), |k| i + 2 + k + 2);
            out.push((i..e, Tok::Com)); i = e; continue;
        }
        if l == Lang::Py && (text[i..].starts_with("\"\"\"") || text[i..].starts_with("'''")) {
            let q = &text[i..i + 3];
            let e = text[i + 3..].find(q).map_or(b.len(), |k| i + 3 + k + 3);
            out.push((i..e, Tok::Str)); i = e; continue;
        }
        // strings: "…" everywhere, '…' where it is a string (not Rust's lifetimes and chars of one letter are fine as strings too), `…` in JS
        let quote = c == b'"' || (c == b'\'' && l != Lang::Rust && l != Lang::Sexpr && l != Lang::Md) || (c == b'`' && l == Lang::Js)
            || (c == b'\'' && l == Lang::Rust && b.get(i + 2) == Some(&b'\''));
        if quote {
            let mut j = i + 1;
            while j < b.len() && b[j] != c { if b[j] == b'\\' { j += 1 } if c != b'`' && b.get(j) == Some(&b'\n') { break } j += 1; }
            let e = (j + 1).min(b.len());
            // a TOML/YAML/JSON key in quotes before a colon is a property
            let tok = if matches!(l, Lang::Json) && text[e..].trim_start().starts_with(':') { Tok::Prop } else { Tok::Str };
            out.push((i..e, tok)); i = e; prev_open = false; continue;
        }
        if c.is_ascii_digit() || (c == b'-' && l == Lang::Sexpr && b.get(i + 1).map_or(false, u8::is_ascii_digit) && prev_open == false) {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') { j += 1 }
            out.push((i..j, Tok::Num)); i = j; prev_open = false; continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || (l == Lang::Sexpr && c != b'(' && c != b')') {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || (l == Lang::Sexpr && !b" \t\r\n()\"".contains(&b[j])) || (l == Lang::Shell && b[j] == b'-')) { j += 1 } // i18n-ok: language keywords, not words for a person
            let w = &text[i..j];
            let next = text[j..].trim_start_matches([' ', '\t']).as_bytes().first().copied();
            let tok = if l == Lang::Sexpr { if prev_open { Some(Tok::Head) } else { None } }
                else if kws.contains(&w) { Some(Tok::Kw) }
                else if matches!(l, Lang::Toml | Lang::Yaml) && at_line_start && matches!(next, Some(b'=') | Some(b':')) { Some(Tok::Prop) }
                else if matches!(l, Lang::Toml) && at_line_start && c != b'[' && next == Some(b'.') { Some(Tok::Prop) }
                else if next == Some(b'(') || (l == Lang::Rust && next == Some(b'!')) { Some(Tok::Fn) }
                else if w.as_bytes()[0].is_ascii_uppercase() && matches!(l, Lang::Rust | Lang::C | Lang::Js | Lang::Py) { Some(Tok::Type) }
                else { None };
            if let Some(t) = tok { out.push((i..j, t)) }
            i = j; prev_open = false; continue;
        }
        if l == Lang::Toml && c == b'[' && at_line_start {
            let e = text[i..].find('\n').map_or(b.len(), |k| i + k);
            out.push((i..e, Tok::Head)); i = e; continue;
        }
        prev_open = c == b'(';
        // one character of punctuation (keep multi-byte characters whole)
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn md_spans(text: &str) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut fence = false;
    for line in text.split('\n') {
        let t = line.trim_start();
        if t.starts_with("```") { fence = !fence; out.push((at..at + line.len(), Tok::Com)); }
        else if fence { out.push((at..at + line.len(), Tok::Str)); }
        else if t.starts_with('#') { out.push((at..at + line.len(), Tok::Head)); }
        else if t.starts_with('>') { out.push((at..at + line.len(), Tok::Com)); }
        else {
            // `code` and **bold** in a line
            let b = line.as_bytes(); let mut i = 0;
            while i < b.len() {
                if b[i] == b'`' { if let Some(k) = line[i + 1..].find('`') { out.push((at + i..at + i + k + 2, Tok::Str)); i += k + 2; continue } }
                if line[i..].starts_with("**") { if let Some(k) = line[i + 2..].find("**") { out.push((at + i..at + i + k + 4, Tok::Kw)); i += k + 4; continue } }
                if (b[i] == b'-' || b[i] == b'*') && line[..i].trim().is_empty() && b.get(i + 1) == Some(&b' ') { out.push((at + i..at + i + 1, Tok::Fn)); }
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        at += line.len() + 1;
    }
    out
}

/// A token's colour in the theme (dark / light), as the web editor's `--syn-*` (web/src/viewers/files.css).
pub fn color(t: Tok, light: bool) -> gpui::Hsla {
    let hex: u32 = if light {
        match t { Tok::Kw => 0x8f3fb5, Tok::Str => 0x1d7a3e, Tok::Num => 0xb4580b, Tok::Com => 0x8a8f98, Tok::Fn => 0x2257c9, Tok::Type => 0x946200, Tok::Head => 0xc2322f, Tok::Prop => 0x0b7a8f }
    } else {
        match t { Tok::Kw => 0xc792ea, Tok::Str => 0xa5d6a7, Tok::Num => 0xf7a26b, Tok::Com => 0x6b7487, Tok::Fn => 0x82aaff, Tok::Type => 0xffcb6b, Tok::Head => 0xf07178, Tok::Prop => 0x89ddff }
    };
    gpui::rgb(hex).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn toks(text: &str, l: Lang) -> Vec<(&str, Tok)> { spans(text, l).into_iter().map(|(r, t)| (&text[r], t)).collect() }
    #[test] fn rust_comments_strings_keywords_types_and_calls() {
        let t = toks("// hi\npub fn step(s: State) -> u32 { let x = \"a\\\"b\"; foo(1_000) } /* c */", Lang::Rust);
        assert_eq!(t[0], ("// hi", Tok::Com));
        assert!(t.contains(&("pub", Tok::Kw)) && t.contains(&("fn", Tok::Kw)) && t.contains(&("step", Tok::Fn)) && t.contains(&("State", Tok::Type)));
        assert!(t.contains(&("\"a\\\"b\"", Tok::Str)) && t.contains(&("1_000", Tok::Num)) && t.contains(&("foo", Tok::Fn)) && t.contains(&("/* c */", Tok::Com)));
        // a lifetime is no string
        assert!(!toks("fn f<'a>(x: &'a str)", Lang::Rust).iter().any(|(_, t)| *t == Tok::Str));
    }
    #[test] fn kicad_s_expressions_colour_each_lists_head() {
        let t = toks("(kicad_sch (version 20231120) (uuid \"ab-cd\")\n  (wire (pts (xy 1.27 -2.54))))", Lang::Sexpr);
        assert!(t.contains(&("kicad_sch", Tok::Head)) && t.contains(&("version", Tok::Head)) && t.contains(&("20231120", Tok::Num)) && t.contains(&("\"ab-cd\"", Tok::Str)) && t.contains(&("xy", Tok::Head)) && t.contains(&("-2.54", Tok::Num)));
    }
    #[test] fn toml_python_shell_json_markdown() {
        let t = toks("[package]\nname = \"driver\" # n\nversion = 3", Lang::Toml);
        assert!(t.contains(&("[package]", Tok::Head)) && t.contains(&("name", Tok::Prop)) && t.contains(&("\"driver\"", Tok::Str)) && t.contains(&("# n", Tok::Com)) && t.contains(&("3", Tok::Num)));
        assert!(toks("def f():\n    return None  # x", Lang::Py).contains(&("def", Tok::Kw)));
        assert!(toks("echo $# # count", Lang::Shell).contains(&("# count", Tok::Com)));
        assert!(toks("{\"a\": 1, \"b\": \"c\"}", Lang::Json).contains(&("\"a\"", Tok::Prop)));
        let m = toks("# Title\nsome `code` and **bold**\n```\nx\n```", Lang::Md);
        assert!(m.contains(&("# Title", Tok::Head)) && m.contains(&("`code`", Tok::Str)) && m.contains(&("**bold**", Tok::Kw)));
    }
    #[test] fn spans_are_ordered_on_char_boundaries_and_never_overlap() {
        let text = "fn é() { \"ü\" } // ö\n(a \"ß\" é)";
        for l in [Lang::Rust, Lang::Sexpr, Lang::C, Lang::Py, Lang::Js, Lang::Toml, Lang::Md] {
            let s = spans(text, l); let mut end = 0;
            for (r, _) in &s { assert!(r.start >= end && r.end > r.start && text.is_char_boundary(r.start) && text.is_char_boundary(r.end), "{l:?} {r:?}"); end = r.end; }
        }
        assert_eq!(lang_of("boards/x.kicad_sch"), Lang::Sexpr); assert_eq!(lang_of("Cargo.toml"), Lang::Toml); assert_eq!(lang_of("notes.txt"), Lang::Plain);
    }
}
