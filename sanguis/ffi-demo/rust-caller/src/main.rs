//! sanguis-rust-caller — Rust side of the Blood pkg/vt FFI bridge demo.
//!
//! Reads a sanguis corpus (`{"cases":[{name,cols,rows,input[,steps]}]}`), for
//! each case calls the Blood-built `libsanguisvt.so` through its C ABI:
//!
//!   Buf  sanguis_eval(const uint8_t *case_json, size_t len, uint8_t bytewise);
//!   void sanguis_free(uint8_t *ptr, uint64_t len);
//!   uint32_t sanguis_abi_version(void);
//!
//! Blood decodes the case JSON, runs it through `pkg/vt`'s `vt.Terminal`, and
//! returns the JSON line in a libc-`malloc`'d buffer; Rust copies it out and
//! frees it via `sanguis_free`. Output is byte-identical to `blood-vt`'s JSONL
//! (same `std.json.encode` of the same struct), so `compare.py` / `cmp` accept
//! it directly.
//!
//! Usage:
//!   sanguis-rust-caller <corpus.json> [--bytewise]
//!   sanguis-rust-caller <corpus.json> --bench [N]   # per-call FFI latency
//!   sanguis-rust-caller --abi-version
//!
//! Zero external crates: the tiny JSON reader/serializer below is std-only.

use std::ffi::c_char;
use std::time::Instant;

// ---------------------------------------------------------------------------
// C ABI of libsanguisvt.so (matches generated sanguis_vt.h)
// ---------------------------------------------------------------------------

/// `blood_vt_ffi_Buf` from sanguis_vt.h: 16 bytes, align 8 (`static_assert`ed
/// by the generated header).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Buf {
    ptr: *mut u8,
    len: u64,
}

extern "C" {
    fn sanguis_abi_version() -> u32;
    fn sanguis_eval(case_json: *const u8, case_json_len: usize, bytewise: u8) -> Buf;
    fn sanguis_free(ptr: *mut u8, len: u64);
    fn blood_last_trap_code() -> i32;
    fn blood_last_trap_msg() -> *const c_char;
}

/// Rust-side wrapper around a Blood evaluation.
fn blood_eval(case_json: &[u8], bytewise: bool) -> Result<String, String> {
    // SAFETY: `case_json` is a valid slice for the duration of the call; the
    // callee copies what it needs before returning. `bytewise` is 0 or 1.
    let buf = unsafe {
        sanguis_eval(case_json.as_ptr(), case_json.len(), if bytewise { 1 } else { 0 })
    };
    if buf.ptr.is_null() || buf.len == 0 {
        // A C-ABI export returns a zero sentinel on a trap; check the trap record.
        let code = unsafe { blood_last_trap_code() };
        if code != 0 {
            let msg = unsafe { blood_last_trap_msg() };
            let msg = if msg.is_null() {
                String::from("(no trap message)")
            } else {
                unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy().into_owned()
            };
            return Err(format!("blood trap code={code}: {msg}"));
        }
        return Err("sanguis_eval returned NULL (malformed case JSON or bad UTF-8)".into());
    }
    // SAFETY: Blood returns a malloc-owned buffer of `len` bytes; we copy it
    // out and immediately return it to the callee's allocator via sanguis_free.
    let out = unsafe {
        let slice = std::slice::from_raw_parts(buf.ptr, buf.len as usize);
        let s = String::from_utf8_lossy(slice).into_owned();
        sanguis_free(buf.ptr, buf.len);
        s
    };
    Ok(out)
}

// ---------------------------------------------------------------------------
// Minimal JSON reader (same as sanguis-rust-dump; std-only)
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
                                if self.peek() == Some(b'\\') && self.b.get(self.i + 1) == Some(&b'u') {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..=0xDFFF).contains(&lo) {
                                        let scalar = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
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
                Some(b',') => self.i += 1,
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
                Some(b',') => self.i += 1,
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
// Corpus + case serialization (the JSON Blood evaluates)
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
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Serialize a corpus case to the single-object JSON `sanguis_eval` expects.
fn case_to_json(c: &Case) -> String {
    let mut out = String::new();
    out.push_str("{\"name\":");
    out.push_str(&json_str(&c.name));
    out.push_str(&format!(",\"cols\":{},\"rows\":{},\"input\":", c.cols, c.rows));
    out.push_str(&json_str(&c.input));
    if !c.steps.is_empty() {
        out.push_str(",\"steps\":[");
        for (i, st) in c.steps.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            match st {
                Step::Feed(s) => {
                    out.push_str("{\"input\":");
                    out.push_str(&json_str(s));
                    out.push('}');
                }
                Step::Resize { cols, rows } => {
                    out.push_str(&format!("{{\"cols\":{cols},\"rows\":{rows}}}"));
                }
            }
        }
        out.push(']');
    }
    out.push('}');
    out
}

fn dump_case(c: &Case, bytewise: bool) -> Result<String, String> {
    let js = case_to_json(c);
    blood_eval(js.as_bytes(), bytewise)
}

// ---------------------------------------------------------------------------
// --bench: per-call FFI latency
// ---------------------------------------------------------------------------

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn run_bench(cases: &[Case], calls: usize) -> Result<(), String> {
    if cases.is_empty() {
        return Err("bench: corpus has no cases".into());
    }
    let payloads: Vec<String> = cases.iter().map(case_to_json).collect();
    // Warmup: one pass over the corpus.
    for p in &payloads {
        let _ = blood_eval(p.as_bytes(), false)?;
    }
    // Per-call latency cycling over the whole corpus: `calls` evaluations total.
    let mut samples: Vec<u64> = Vec::with_capacity(calls);
    let t_all = Instant::now();
    for i in 0..calls {
        let p = &payloads[i % payloads.len()];
        let t = Instant::now();
        let line = blood_eval(p.as_bytes(), false)?;
        let ns = t.elapsed().as_nanos() as u64;
        std::hint::black_box(line.len());
        samples.push(ns);
    }
    let total_ns = t_all.elapsed().as_nanos() as u64;
    samples.sort_unstable();
    let sum: u128 = samples.iter().map(|&x| x as u128).sum();
    let mean = (sum as f64) / (samples.len() as f64);
    let median = percentile(&samples, 0.50);
    let p95 = percentile(&samples, 0.95);
    let min = samples[0];
    let max = *samples.last().unwrap();
    println!(
        "bench: mode=ffi cycle=corpus cases={} calls={} total_ms={:.3} mean_us={:.2} median_us={:.2} p95_us={:.2} min_us={:.2} max_us={:.2} calls_per_s={:.0}",
        cases.len(),
        calls,
        total_ns as f64 / 1e6,
        mean / 1000.0,
        median as f64 / 1000.0,
        p95 as f64 / 1000.0,
        min as f64 / 1000.0,
        max as f64 / 1000.0,
        calls as f64 / (total_ns as f64 / 1e9),
    );
    // Also a fixed-case latency: call 0 repeated `calls` times.
    let mut fixed: Vec<u64> = Vec::with_capacity(calls);
    for _ in 0..calls {
        let t = Instant::now();
        let line = blood_eval(payloads[0].as_bytes(), false)?;
        let ns = t.elapsed().as_nanos() as u64;
        std::hint::black_box(line.len());
        fixed.push(ns);
    }
    fixed.sort_unstable();
    let fsum: u128 = fixed.iter().map(|&x| x as u128).sum();
    println!(
        "bench: mode=ffi cycle=fixed case={} calls={} mean_us={:.2} median_us={:.2} p95_us={:.2} min_us={:.2} max_us={:.2}",
        cases[0].name,
        calls,
        (fsum as f64 / fixed.len() as f64) / 1000.0,
        percentile(&fixed, 0.50) as f64 / 1000.0,
        percentile(&fixed, 0.95) as f64 / 1000.0,
        fixed[0] as f64 / 1000.0,
        *fixed.last().unwrap() as f64 / 1000.0,
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--abi-version") {
        println!("{}", unsafe { sanguis_abi_version() });
        return;
    }
    let bytewise = args.iter().any(|a| a == "--bytewise");
    let bench = args.iter().position(|a| a == "--bench");
    let path = args.iter().find(|a| !a.starts_with("--")).cloned();
    let path = match path {
        Some(p) => p,
        None => {
            eprintln!("usage: sanguis-rust-caller <corpus.json> [--bytewise] [--bench [N]]");
            std::process::exit(2);
        }
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("sanguis-rust-caller: {path}: {e}");
            std::process::exit(1);
        }
    };
    let cases = match parse_corpus(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sanguis-rust-caller: {path}: {e}");
            std::process::exit(1);
        }
    };
    if let Some(idx) = bench {
        let calls = args
            .get(idx + 1)
            .and_then(|s| if s.starts_with("--") { None } else { s.parse::<usize>().ok() })
            .unwrap_or(1000);
        if let Err(e) = run_bench(&cases, calls) {
            eprintln!("sanguis-rust-caller: {e}");
            std::process::exit(1);
        }
        return;
    }
    let mut out = String::new();
    for case in &cases {
        match dump_case(case, bytewise) {
            Ok(line) => {
                out.push_str(&line);
                out.push('\n');
            }
            Err(e) => {
                eprintln!("sanguis-rust-caller: case {}: {e}", case.name);
                std::process::exit(1);
            }
        }
    }
    print!("{out}");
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
    fn abi_version_is_one() {
        assert_eq!(unsafe { sanguis_abi_version() }, 1);
    }

    #[test]
    fn eval_plain_case_through_cdylib() {
        let line = dump_case(&mk("t", 10, 2, "hi"), false).unwrap();
        assert!(line.contains("\"name\":\"t\""), "{line}");
        assert!(line.contains("\"text\":\"hi\\n\""), "{line}");
        assert!(line.contains("\"cursor\":[0,2]"), "{line}");
        assert!(line.contains("\"alt\":false"), "{line}");
        assert!(line.contains("\"responses\":\"\""), "{line}");
        assert!(line.contains("\"scrollback\":{\"len\":0,\"tail\":[]}"), "{line}");
        assert!(line.contains("\"size\":[10,2]"), "{line}");
    }

    #[test]
    fn eval_styles_replies_title_cwd_alt_wide() {
        let line = dump_case(
            &mk("q", 10, 1, "\u{1b}[1;31mA\u{1b}[0m\u{1b}[6n\u{1b}]2;T\u{7}\u{1b}]7;/work\u{7}"),
            false,
        )
        .unwrap();
        assert!(line.contains("\"bold\":true"), "{line}");
        assert!(line.contains("\"fg\":\"i:1\""), "{line}");
        assert!(line.contains("\"responses\":\"1b5b313b3252\""), "{line}");
        assert!(line.contains("\"title\":\"T\""), "{line}");
        assert!(line.contains("\"cwd\":\"/work\""), "{line}");
        let alt = dump_case(&mk("alt", 6, 2, "\u{1b}[?1049hAB"), false).unwrap();
        assert!(alt.contains("\"alt\":true"), "{alt}");
        let wide = dump_case(&mk("w", 6, 2, "中a"), false).unwrap();
        assert!(wide.contains("\"text\":\"中a\\n\""), "{wide}");
        assert!(wide.contains("\"cursor\":[0,3]"), "{wide}");
    }

    #[test]
    fn eval_steps_and_bytewise_through_cdylib() {
        let c = Case {
            name: "st".into(),
            cols: 10,
            rows: 3,
            input: "abcdefghij".into(),
            steps: vec![Step::Resize { cols: 5, rows: 2 }],
        };
        let whole = dump_case(&c, false).unwrap();
        let bw = dump_case(&c, true).unwrap();
        assert_eq!(whole, bw);
        assert!(whole.contains("\"size\":[5,2]"), "{whole}");
        assert!(whole.contains("\"text\":\"abcde\\nfghij\""), "{whole}");
        let w = mk("bw", 12, 2, "\u{1b}[38;5;196m中a\u{1b}[0m\u{1b}[6n");
        assert_eq!(dump_case(&w, true).unwrap(), dump_case(&w, false).unwrap());
    }

    #[test]
    fn malformed_case_json_is_reported_not_trapped() {
        let err = blood_eval(b"not json", false).unwrap_err();
        assert!(err.contains("NULL"), "{err}");
        let err = blood_eval(b"{\"name\":\"x\"}", false).unwrap_err();
        assert!(err.contains("NULL"), "{err}");
        // Non-UTF-8 input: std.text.from_utf8_slice fails Malformed.
        let err = blood_eval(b"{\"name\":\"\xff\"}", false).unwrap_err();
        assert!(err.contains("NULL"), "{err}");
    }

    #[test]
    fn case_to_json_roundtrips_escapes_and_steps() {
        let c = Case {
            name: "a\"b\\c".into(),
            cols: 10,
            rows: 2,
            input: "x\u{1b}[31m\n".into(),
            steps: vec![
                Step::Feed("z".into()),
                Step::Resize { cols: 5, rows: 1 },
            ],
        };
        let js = case_to_json(&c);
        assert!(js.contains("\"name\":\"a\\\"b\\\\c\""), "{js}");
        assert!(js.contains("\"input\":\"x\\u001b[31m\\n\""), "{js}");
        assert!(js.contains("{\"input\":\"z\"},{\"cols\":5,\"rows\":1}"), "{js}");
    }

    #[test]
    fn parser_decodes_corpus_and_surrogate_pair() {
        let src = r#"{"cases":[
            {"name":"a","cols":10,"rows":2,"input":"x\u001b[31m\u00e9\u4e2d\n","steps":[{"cols":5,"rows":1},{"input":"z"}]},
            {"name":"b","cols":4,"rows":1,"input":"\u001b[?7labcd"}
        ]}"#;
        let cases = parse_corpus(src).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].input, "x\u{1b}[31m\u{e9}\u{4e2d}\n");
        assert_eq!(cases[0].steps.len(), 2);
        let j = Parser::new(r#""\ud83d\ude00""#).parse_value().unwrap();
        assert_eq!(j, J::Str("😀".to_string()));
    }
}
