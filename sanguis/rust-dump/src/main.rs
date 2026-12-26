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

use tadd_vt::Screen;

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
struct Case {
    name: String,
    cols: usize,
    rows: usize,
    input: String,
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
        out.push(Case { name, cols: cols as usize, rows: rows as usize, input });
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

/// Run one case through tadd-vt and return its output line.
fn dump_case(case: &Case) -> String {
    let mut s = Screen::new(case.cols, case.rows);
    s.feed(case.input.as_bytes());
    let (row, col) = s.cursor();
    format!(
        "{{\"name\":{},\"text\":{},\"cursor\":[{},{}],\"alt\":{}}}",
        json_str(&case.name),
        json_str(&s.text()),
        row,
        col,
        if s.alt_screen() { "true" } else { "false" }
    )
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = match args.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("usage: sanguis-rust-dump <corpus.json>");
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
        out.push_str(&dump_case(case));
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

    #[test]
    fn parser_decodes_corpus_and_escapes() {
        let src = r#"{"cases":[
            {"name":"a","cols":10,"rows":2,"input":"x\u001b[31m\u00e9\u4e2d\n"},
            {"name":"b","cols":4,"rows":1,"input":"\u001b[?7labcd"}
        ]}"#;
        let cases = parse_corpus(src).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "a");
        assert_eq!(cases[0].cols, 10);
        assert_eq!(cases[0].rows, 2);
        assert_eq!(cases[0].input, "x\u{1b}[31m\u{e9}\u{4e2d}\n");
        assert_eq!(cases[1].input, "\u{1b}[?7labcd");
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
        let c = Case { name: "t".into(), cols: 10, rows: 2, input: "hi".into() };
        assert_eq!(
            dump_case(&c),
            "{\"name\":\"t\",\"text\":\"hi\\n\",\"cursor\":[0,2],\"alt\":false}"
        );
        let c = Case { name: "alt".into(), cols: 6, rows: 2, input: "\u{1b}[?1049hAB".into() };
        assert_eq!(
            dump_case(&c),
            "{\"name\":\"alt\",\"text\":\"AB\\n\",\"cursor\":[0,2],\"alt\":true}"
        );
    }

    #[test]
    fn dump_case_trims_rows_and_handles_wide() {
        let c = Case { name: "w".into(), cols: 6, rows: 2, input: "中a".into() };
        assert_eq!(
            dump_case(&c),
            "{\"name\":\"w\",\"text\":\"中a\\n\",\"cursor\":[0,3],\"alt\":false}"
        );
        let c = Case { name: "s".into(), cols: 6, rows: 2, input: "\u{1b}[2;4Hx".into() };
        assert_eq!(
            dump_case(&c),
            "{\"name\":\"s\",\"text\":\"\\n   x\",\"cursor\":[1,4],\"alt\":false}"
        );
    }
}
