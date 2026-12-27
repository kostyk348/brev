//! sanguis-rust-dump — reference dumper for the sanguis differential harness.
//!
//! Reads `corpus/cases.json` (`{"cases":[{"name","cols","rows","input"}]}`),
//! feeds every `input` into `tadd_vt::Screen` at the case's grid size and
//! prints one JSON object per line:
//!
//!   {"name": "...", "text": "row0\nrow1...", "cursor": [row, col], "alt": false}
//!
//! `text` is the screen rows joined with `\n`, each row right-trimmed (exactly
//! `Screen::text()`). `cursor` is zero-based `(row, col)`.
//!
//! Deliberately dependency-free apart from tadd-vt: the tiny JSON reader below
//! parses the corpus so the harness stays offline-friendly and the output
//! escapes are fully under our control.

use tadd_vt::attrs::{BOLD, DIM, ITALIC, REVERSE, STRIKETHROUGH, UNDERLINE, WIDE, WIDE_CONT};
use tadd_vt::{Cell, Color, Screen};

// ---------------------------------------------------------------------------
// Minimal JSON reader (objects, arrays, strings with full escape support,
// integers, booleans, null). Enough for corpus/cases.json; not a general
// parser.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum J {
    Null,
    Bool(bool),
    Num(i64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser { b: s.as_bytes(), i: 0 }
    }

    fn err(&self, what: &str) -> String {
        format!("json error at byte {}: {}", self.i, what)
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn parse_value(&mut self) -> Result<J, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_obj(),
            Some(b'[') => self.parse_arr(),
            Some(b'"') => Ok(J::Str(self.parse_str()?)),
            Some(b't') => {
                self.lit("true")?;
                Ok(J::Bool(true))
            }
            Some(b'f') => {
                self.lit("false")?;
                Ok(J::Bool(false))
            }
            Some(b'n') => {
                self.lit("null")?;
                Ok(J::Null)
            }
            Some(c) if c == b'-' || c.is_ascii_digit() => self.parse_num(),
            _ => Err(self.err("unexpected value")),
        }
    }

    fn lit(&mut self, s: &str) -> Result<(), String> {
        if self.b[self.i..].starts_with(s.as_bytes()) {
            self.i += s.len();
            Ok(())
        } else {
            Err(self.err("bad literal"))
        }
    }

    fn parse_num(&mut self) -> Result<J, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.i += 1;
            } else {
                break;
            }
        }
        let raw = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| self.err("bad utf8"))?;
        raw.parse::<i64>().map(J::Num).map_err(|_| self.err("bad integer"))
    }

    fn parse_str(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(self.err("expected string"));
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().ok_or_else(|| self.err("unterminated string"))?;
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = self.peek().ok_or_else(|| self.err("unterminated escape"))?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                // High surrogate: require a following \uXXXX low surrogate.
                                if self.peek() == Some(b'\\') && self.b.get(self.i + 1) == Some(&b'u') {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..=0xDFFF).contains(&lo) {
                                        let scalar =
                                            0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                        out.push(char::from_u32(scalar).ok_or_else(|| self.err("bad surrogate"))?);
                                    } else {
                                        return Err(self.err("bad low surrogate"));
                                    }
                                } else {
                                    return Err(self.err("lone high surrogate"));
                                }
                            } else {
                                out.push(char::from_u32(cp).ok_or_else(|| self.err("bad code point"))?);
                            }
                        }
                        _ => return Err(self.err("unknown escape")),
                    }
                }
                _ => {
                    // Copy one UTF-8 scalar verbatim.
                    let start = self.i - 1;
                    let len = utf8_len(c);
                    if len == 0 || start + len > self.b.len() {
                        return Err(self.err("invalid utf8 in string"));
                    }
                    let s = std::str::from_utf8(&self.b[start..start + len])
                        .map_err(|_| self.err("invalid utf8 in string"))?;
                    out.push_str(s);
                    self.i = start + len;
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        if self.i + 4 > self.b.len() {
            return Err(self.err("short \\u escape"));
        }
        let s = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| self.err("bad \\u"))?;
        let v = u32::from_str_radix(s, 16).map_err(|_| self.err("bad \\u hex"))?;
        self.i += 4;
        Ok(v)
    }

    fn parse_arr(&mut self) -> Result<J, String> {
        self.i += 1; // '['
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(J::Arr(out));
        }
        loop {
            out.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(J::Arr(out));
                }
                _ => return Err(self.err("expected , or ]")),
            }
        }
    }

    fn parse_obj(&mut self) -> Result<J, String> {
        self.i += 1; // '{'
        let mut out = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(J::Obj(out));
        }
        loop {
            self.skip_ws();
            let k = self.parse_str()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected :"));
            }
            self.i += 1;
            let v = self.parse_value()?;
            out.push((k, v));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(J::Obj(out));
                }
                _ => return Err(self.err("expected , or }")),
            }
        }
    }
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else if first >> 3 == 0b11110 {
        4
    } else {
        0
    }
}

fn obj_get<'a>(o: &'a [(String, J)], key: &str) -> Option<&'a J> {
    o.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn as_str(j: &J) -> Result<&str, String> {
    match j {
        J::Str(s) => Ok(s),
        _ => Err("expected string".into()),
    }
}

fn as_i64(j: &J) -> Result<i64, String> {
    match j {
        J::Num(n) => Ok(*n),
        _ => Err("expected integer".into()),
    }
}

// ---------------------------------------------------------------------------
// Corpus + output
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Step {
    Feed(String),
    Resize { cols: usize, rows: usize },
}

#[derive(Debug, Clone)]
struct Case {
    name: String,
    cols: usize,
    rows: usize,
    input: String,
    steps: Vec<Step>,
}

fn parse_steps(o: &[(String, J)], name: &str) -> Result<Vec<Step>, String> {
    let Some(j) = obj_get(o, "steps") else {
        return Ok(Vec::new());
    };
    let J::Arr(arr) = j else {
        return Err(format!("case {name}: `steps` must be an array"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let J::Obj(so) = item else {
            return Err(format!("case {name}: step #{idx} is not an object"));
        };
        if let Some(inp) = obj_get(so, "input") {
            out.push(Step::Feed(as_str(inp)?.to_string()));
        } else if let (Some(cols), Some(rows)) = (obj_get(so, "cols"), obj_get(so, "rows")) {
            let cols = as_i64(cols)?;
            let rows = as_i64(rows)?;
            if cols <= 0 || rows <= 0 {
                return Err(format!("case {name}: step #{idx} cols/rows must be positive"));
            }
            out.push(Step::Resize { cols: cols as usize, rows: rows as usize });
        } else {
            return Err(format!("case {name}: step #{idx} needs `input` or `cols`+`rows`"));
        }
    }
    Ok(out)
}

fn parse_corpus(text: &str) -> Result<Vec<Case>, String> {
    let mut p = Parser::new(text);
    let root = p.parse_value()?;
    let J::Obj(root) = root else {
        return Err("corpus root must be an object".into());
    };
    let arr = match obj_get(&root, "cases") {
        Some(J::Arr(a)) => a,
        _ => return Err("corpus object needs a `cases` array".into()),
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let J::Obj(o) = item else {
            return Err(format!("case #{idx} is not an object"));
        };
        let name = as_str(obj_get(o, "name").ok_or("case missing `name`")?)?.to_string();
        let cols = as_i64(obj_get(o, "cols").ok_or("case missing `cols`")?)?;
        let rows = as_i64(obj_get(o, "rows").ok_or("case missing `rows`")?)?;
        let input = as_str(obj_get(o, "input").ok_or("case missing `input`")?)?.to_string();
        if cols <= 0 || rows <= 0 {
            return Err(format!("case {name}: cols/rows must be positive"));
        }
        let steps = parse_steps(o, &name)?;
        out.push(Case { name, cols: cols as usize, rows: rows as usize, input, steps });
    }
    Ok(out)
}

/// Escape a string as a JSON string literal, keeping non-ASCII UTF-8 raw.
fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const SB_TAIL: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct StyleSeg {
    start: usize,
    len: usize,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: u8,
    strike: bool,
    reverse: bool,
    fg: String,
    bg: String,
}

fn color_norm(c: Color) -> String {
    match c {
        Color::Default => "default".to_string(),
        Color::Indexed(i) => format!("i:{i}"),
        Color::Rgb(r, g, b) => format!("rgb:{r:02x}{g:02x}{b:02x}"),
    }
}

fn underline_norm(attrs: u16) -> u8 {
    if attrs & UNDERLINE != 0 {
        (1 + tadd_vt::attrs::underline_style(attrs)).min(5)
    } else {
        0
    }
}

fn cell_style(cell: &Cell) -> StyleSeg {
    StyleSeg {
        start: 0,
        len: 1,
        bold: cell.attrs & BOLD != 0,
        dim: cell.attrs & DIM != 0,
        italic: cell.attrs & ITALIC != 0,
        underline: underline_norm(cell.attrs),
        strike: cell.attrs & STRIKETHROUGH != 0,
        reverse: cell.attrs & REVERSE != 0,
        fg: color_norm(cell.fg),
        bg: color_norm(cell.bg),
    }
}

fn style_default(seg: &StyleSeg) -> bool {
    !seg.bold
        && !seg.dim
        && !seg.italic
        && seg.underline == 0
        && !seg.strike
        && !seg.reverse
        && seg.fg == "default"
        && seg.bg == "default"
}

fn same_style(a: &StyleSeg, b: &StyleSeg) -> bool {
    a.bold == b.bold
        && a.dim == b.dim
        && a.italic == b.italic
        && a.underline == b.underline
        && a.strike == b.strike
        && a.reverse == b.reverse
        && a.fg == b.fg
        && a.bg == b.bg
}

fn row_used(s: &Screen, row: usize) -> usize {
    let cols = s.cols();
    let mut used = 0usize;
    for c in 0..cols {
        let cell = s.cell_at(row, c);
        let style = cell_style(&cell);
        let wide_cont = cell.attrs & WIDE_CONT != 0;
        let ch_active = !wide_cont && cell.ch != ' ';
        if ch_active || !style_default(&style) {
            used = if cell.attrs & WIDE != 0 && c + 1 < cols { c + 2 } else { c + 1 };
        }
    }
    used
}

fn row_styles(s: &Screen, row: usize) -> Vec<StyleSeg> {
    let used = row_used(s, row);
    let mut out: Vec<StyleSeg> = Vec::new();
    if used == 0 {
        return out;
    }
    let mut cur = cell_style(&s.cell_at(row, 0));
    cur.start = 0;
    cur.len = 0;
    for c in 0..used {
        let mut seg = cell_style(&s.cell_at(row, c));
        seg.start = c;
        seg.len = 1;
        if same_style(&cur, &seg) {
            cur.len += 1;
        } else {
            out.push(cur);
            cur = seg;
        }
    }
    out.push(cur);
    out
}

fn push_style_json(out: &mut String, seg: &StyleSeg) {
    out.push_str(&format!(
        "{{\"start\":{},\"len\":{},\"bold\":{},\"dim\":{},\"italic\":{},\"underline\":{},\"strike\":{},\"reverse\":{},\"fg\":{},\"bg\":{}}}",
        seg.start,
        seg.len,
        seg.bold,
        seg.dim,
        seg.italic,
        seg.underline,
        seg.strike,
        seg.reverse,
        json_str(&seg.fg),
        json_str(&seg.bg)
    ));
}

fn tadd_scrollback_line(line: &[Cell]) -> String {
    let mut text = String::new();
    for cell in line {
        if cell.attrs & WIDE_CONT != 0 {
            continue;
        }
        text.push(cell.ch);
    }
    let trimmed = text.trim_end().len();
    text.truncate(trimmed);
    text
}

fn hex_bytes(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn feed_data(s: &mut Screen, data: &[u8], bytewise: bool) {
    if bytewise {
        for b in data {
            s.feed(&[*b]);
        }
    } else {
        s.feed(data);
    }
}

/// Run one case through tadd-vt and return its output line.
fn dump_case(case: &Case, bytewise: bool) -> String {
    let mut s = Screen::new(case.cols, case.rows);
    feed_data(&mut s, case.input.as_bytes(), bytewise);
    for step in &case.steps {
        match step {
            Step::Feed(input) => feed_data(&mut s, input.as_bytes(), bytewise),
            Step::Resize { cols, rows } => s.resize(*cols, *rows),
        }
    }
    let (row, col) = s.cursor();
    let cols = s.cols();
    let rows = s.rows();
    let mut styles = String::from("[");
    for r in 0..rows {
        if r > 0 {
            styles.push(',');
        }
        styles.push('[');
        for (i, seg) in row_styles(&s, r).iter().enumerate() {
            if i > 0 {
                styles.push(',');
            }
            push_style_json(&mut styles, seg);
        }
        styles.push(']');
    }
    styles.push(']');

    let responses = hex_bytes(&s.take_responses());
    let sb = s.scrollback();
    let start = sb.len().saturating_sub(SB_TAIL);
    let mut tail = String::from("[");
    for (i, line) in sb[start..].iter().enumerate() {
        if i > 0 {
            tail.push(',');
        }
        tail.push_str(&json_str(&tadd_scrollback_line(line)));
    }
    tail.push(']');

    format!(
        "{{\"name\":{},\"text\":{},\"cursor\":[{},{}],\"alt\":{},\"styles\":{},\"responses\":{},\"scrollback\":{{\"len\":{},\"tail\":{}}},\"title\":{},\"cwd\":{},\"size\":[{},{}]}}",
        json_str(&case.name),
        json_str(&s.text()),
        row,
        col,
        if s.alt_screen() { "true" } else { "false" },
        styles,
        json_str(&responses),
        sb.len(),
        tail,
        json_str(s.title()),
        json_str(s.cwd().unwrap_or("")),
        cols,
        rows
    )
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytewise = args.iter().any(|a| a == "--bytewise");
    let path = args.iter().find(|a| !a.starts_with("--")).cloned();
    let path = match path {
        Some(p) => p,
        None => {
            eprintln!("usage: sanguis-rust-dump <corpus.json> [--bytewise]");
            return std::process::ExitCode::from(2);
        }
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("sanguis-rust-dump: {path}: {e}");
            return std::process::ExitCode::from(1);
        }
    };
    let cases = match parse_corpus(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sanguis-rust-dump: {path}: {e}");
            return std::process::ExitCode::from(1);
        }
    };
    let mut out = String::new();
    for case in &cases {
        out.push_str(&dump_case(case, bytewise));
        out.push('\n');
    }
    print!("{out}");
    std::process::ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, cols: usize, rows: usize, input: &str) -> Case {
        Case { name: name.into(), cols, rows, input: input.into(), steps: Vec::new() }
    }

    #[test]
    fn parser_decodes_corpus_and_escapes() {
        let src = r#"{"cases":[
            {"name":"a","cols":10,"rows":2,"input":"x\u001b[31m\u00e9\u4e2d\n","steps":[{"cols":5,"rows":1},{"input":"z"}]},
            {"name":"b","cols":4,"rows":1,"input":"\u001b[?7labcd"}
        ]}"#;
        let cases = parse_corpus(src).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "a");
        assert_eq!(cases[0].cols, 10);
        assert_eq!(cases[0].rows, 2);
        assert_eq!(cases[0].input, "x\u{1b}[31m\u{e9}\u{4e2d}\n");
        assert_eq!(cases[0].steps.len(), 2);
        assert!(matches!(cases[0].steps[0], Step::Resize { cols: 5, rows: 1 }));
        assert!(matches!(&cases[0].steps[1], Step::Feed(s) if s == "z"));
        assert_eq!(cases[1].input, "\u{1b}[?7labcd");
        assert!(cases[1].steps.is_empty());
    }

    #[test]
    fn parser_surrogate_pair_and_bad_input() {
        let j = Parser::new(r#""\ud83d\ude00""#).parse_value().unwrap();
        assert_eq!(j, J::Str("😀".to_string()));
        assert!(Parser::new("{\"cases\": 3}").parse_value().is_ok());
        let mut p = Parser::new("[1,]");
        assert!(p.parse_value().is_err());
    }

    #[test]
    fn json_str_escapes_quotes_controls_and_keeps_utf8() {
        assert_eq!(json_str("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(json_str("x\ny\r\t\u{1b}"), "\"x\\ny\\r\\t\\u001b\"");
        assert_eq!(json_str("Привет 中"), "\"Привет 中\"");
    }

    #[test]
    fn dump_case_shape_plain_and_cursor() {
        let out = dump_case(&mk("t", 10, 2, "hi"), false);
        assert!(out.contains("\"name\":\"t\""));
        assert!(out.contains("\"text\":\"hi\\n\""));
        assert!(out.contains("\"cursor\":[0,2]"));
        assert!(out.contains("\"alt\":false"));
        assert!(out.contains("\"responses\":\"\""));
        assert!(out.contains("\"scrollback\":{\"len\":0,\"tail\":[]}"));
        assert!(out.contains("\"size\":[10,2]"));
        let out = dump_case(&mk("alt", 6, 2, "\u{1b}[?1049hAB"), false);
        assert!(out.contains("\"text\":\"AB\\n\""));
        assert!(out.contains("\"cursor\":[0,2]"));
        assert!(out.contains("\"alt\":true"));
    }

    #[test]
    fn dump_case_trims_rows_and_handles_wide() {
        let out = dump_case(&mk("w", 6, 2, "中a"), false);
        assert!(out.contains("\"text\":\"中a\\n\""));
        assert!(out.contains("\"cursor\":[0,3]"));
        let out = dump_case(&mk("s", 6, 2, "\u{1b}[2;4Hx"), false);
        assert!(out.contains("\"text\":\"\\n   x\""));
        assert!(out.contains("\"cursor\":[1,4]"));
    }

    #[test]
    fn color_norm_and_hex() {
        assert_eq!(color_norm(Color::Default), "default");
        assert_eq!(color_norm(Color::Indexed(42)), "i:42");
        assert_eq!(color_norm(Color::Rgb(10, 20, 30)), "rgb:0a141e");
        assert_eq!(hex_bytes(b"\x1b[1;1R"), "1b5b313b3152");
        assert_eq!(underline_norm(UNDERLINE), 1);
        assert_eq!(underline_norm(UNDERLINE | tadd_vt::attrs::with_underline_style(0, 2)), 3);
        assert_eq!(underline_norm(0), 0);
    }

    #[test]
    fn styles_responses_title_cwd_are_emitted() {
        let c = mk("q", 10, 1, "\u{1b}[1;31mA\u{1b}[0m\u{1b}[6n\u{1b}]2;T\u{7}\u{1b}]7;/work\u{7}");
        let out = dump_case(&c, false);
        assert!(out.contains("\"bold\":true"));
        assert!(out.contains("\"fg\":\"i:1\""));
        assert!(out.contains("\"responses\":\"1b5b313b3252\""));
        assert!(out.contains("\"title\":\"T\""));
        assert!(out.contains("\"cwd\":\"/work\""));
    }

    #[test]
    fn steps_and_bytewise_match_whole() {
        let c = Case {
            name: "st".into(),
            cols: 10,
            rows: 3,
            input: "abcdefghij".into(),
            steps: vec![Step::Resize { cols: 5, rows: 2 }],
        };
        let out = dump_case(&c, false);
        assert!(out.contains("\"size\":[5,2]"));
        assert!(out.contains("\"text\":\"abcde\\n\""));
        assert_eq!(dump_case(&c, true), out);
        let w = mk("bw", 12, 2, "\u{1b}[38;5;196m中a\u{1b}[0m\u{1b}[6n");
        assert_eq!(dump_case(&w, true), dump_case(&w, false));
    }
}
