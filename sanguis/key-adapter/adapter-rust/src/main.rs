//! sanguis-key-adapter — thin winit→pkg/vt key adapter (Sanguis-5 pilot).
//!
//! Reads *winit-like* input vectors (JSONL, schema below) and either:
//!   * `--map`   : emits the adapter-parameter vectors expected by the Blood
//!                 key package (`key-adapter/blood-key`), or
//!   * `--ffi`   : maps and calls `libsanguiskeyadapter.so::sanguis_encode_key`
//!                 per vector, printing `{id,hex}` JSONL, or
//!   * `--bench N`: measures per-call FFI latency + mapping latency (JSON on
//!                 stdout), or
//!   * `--abi-version` : prints `sanguis_abi_version()`.
//!
//! Input schema (one object per line):
//!   {"id","logical_key":"a"|"A"|"1"|"space"|"enter"|...|"f1".."f12",
//!    "text": str|null, "shift": bool, "ctrl": bool, "alt": bool,
//!    "super": bool, "repeat": bool, "release": bool,
//!    "kitty_flags": u64, "app_cursor": bool, "newline_mode": bool,
//!    "modify_other_keys": 0|1|2, "option_as_alt": "none|left|right|both",
//!    "shifted_key": u32, "base_layout_key": u32}
//! Missing fields take winit-typical defaults (no mods, press, text absent,
//! kitty_flags 0, option_as_alt "both").
//!
//! Adapter norms (the only glue between winit and pkg/vt):
//!   1. `logical_key` is winit's logical key, already affected by modifiers
//!      ("A" + shift, "!" + shift, "ж" + ctrl, …). A single-scalar Character →
//!      `char:<codepoint>`; the codepoint is passed unchanged — pkg/vt itself
//!      normalises ASCII uppercase to the base CSI-u key code.
//!   2. NamedKey::Space → `space` → pkg/vt `Key.Char(32)` (pkg/vt has no Space
//!      key variant).
//!   3. Modifier booleans → `KeyMods{shift,alt,ctrl,super_key}`; super is
//!      forwarded (the old tadterm API had no super parameter).
//!   4. `text` is forwarded verbatim (None → empty string); pkg/vt decides
//!      whether legacy text / kitty `;text` / codepoint fallback applies.
//!   5. winit `repeat`/`state==Released` → KeyAction Repeat/Release.
//!   6. Mode snapshot: `kitty_flags`, `app_cursor`, `newline_mode`,
//!      `modify_other_keys`, `option_as_alt` (default Both = Linux Alt-as-Meta).
//!   7. Optional layout data (`shifted_key`, `base_layout_key`) is forwarded
//!      when the host can supply it from winit's physical key; otherwise 0/None.
//!
//! Zero external crates: the small JSON reader/writer below is std-only.

use std::ffi::c_char;
use std::io::{Read, Write};
use std::time::Instant;

// ---------------------------------------------------------------------------
// C ABI of libsanguiskeyadapter.so (see blood-key/sanguis_key_adapter.h)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Buf {
    ptr: *mut u8,
    len: u64,
}

extern "C" {
    fn sanguis_abi_version() -> u32;
    fn sanguis_encode_key(vec_json: *const u8, vec_json_len: usize) -> Buf;
    fn sanguis_key_adapter_free(ptr: *mut u8, len: u64);
    fn blood_last_trap_code() -> i32;
    fn blood_last_trap_msg() -> *const c_char;
}

/// Call the Blood cdylib for one adapter-parameter JSON object. Returns the
/// lowercase hex string produced by pkg/vt's `encode_key_into`.
fn blood_encode_key(vec_json: &str) -> Result<String, String> {
    let buf = unsafe { sanguis_encode_key(vec_json.as_ptr(), vec_json.len()) };
    if buf.ptr.is_null() {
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
        return Err("sanguis_encode_key returned NULL (malformed vector JSON)".into());
    }
    let out = unsafe {
        let slice = std::slice::from_raw_parts(buf.ptr, buf.len as usize);
        let s = String::from_utf8_lossy(slice).into_owned();
        sanguis_key_adapter_free(buf.ptr, buf.len);
        s
    };
    Ok(out)
}

// ---------------------------------------------------------------------------
// Winit-like input vector
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct WinitVec {
    id: String,
    logical_key: String,
    text: Option<String>,
    shift: bool,
    ctrl: bool,
    alt: bool,
    super_key: bool,
    repeat: bool,
    release: bool,
    kitty_flags: u64,
    app_cursor: bool,
    newline_mode: bool,
    modify_other_keys: u64,
    option_as_alt: String,
    shifted_key: Option<u64>,
    base_layout_key: Option<u64>,
}

impl Default for WinitVec {
    fn default() -> Self {
        WinitVec {
            id: String::new(),
            logical_key: String::new(),
            text: None,
            shift: false,
            ctrl: false,
            alt: false,
            super_key: false,
            repeat: false,
            release: false,
            kitty_flags: 0,
            app_cursor: false,
            newline_mode: false,
            modify_other_keys: 0,
            option_as_alt: String::from("both"),
            shifted_key: None,
            base_layout_key: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal flat-JSON parser (strings with escapes, bools, integers, null)
// ---------------------------------------------------------------------------

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser { b: s.as_bytes(), i: 0 }
    }
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("json error at byte {}: {}", self.i, what))
    }
    fn parse_str(&mut self) -> Result<String, String> {
        if self.i >= self.b.len() || self.b[self.i] != b'"' {
            return self.err("expected string");
        }
        self.i += 1;
        let mut s = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(s),
                b'\\' => {
                    if self.i >= self.b.len() {
                        return self.err("bad escape");
                    }
                    let e = self.b[self.i];
                    self.i += 1;
                    match e {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'/' => s.push('/'),
                        b'b' => s.push('\u{8}'),
                        b'f' => s.push('\u{c}'),
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'u' => {
                            let cp = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                // surrogate pair
                                if self.i + 2 <= self.b.len()
                                    && self.b[self.i] == b'\\'
                                    && self.b[self.i + 1] == b'u'
                                {
                                    self.i += 2;
                                    let lo = self.parse_hex4()?;
                                    if (0xDC00..=0xDFFF).contains(&lo) {
                                        let scalar =
                                            0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                        if let Some(ch) = char::from_u32(scalar) {
                                            s.push(ch);
                                        }
                                    }
                                }
                            } else if let Some(ch) = char::from_u32(cp) {
                                s.push(ch);
                            }
                        }
                        _ => return self.err("unknown escape"),
                    }
                }
                _ => {
                    let start = self.i - 1;
                    let mut end = start + 1;
                    while end < self.b.len() && (self.b[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    match std::str::from_utf8(&self.b[start..end]) {
                        Ok(chunk) => s.push_str(chunk),
                        Err(_) => return self.err("bad utf8"),
                    }
                    self.i = end;
                }
            }
        }
        self.err("unterminated string")
    }
    fn parse_hex4(&mut self) -> Result<u32, String> {
        if self.i + 4 > self.b.len() {
            return self.err("bad unicode escape");
        }
        let hex = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| "bad utf8")?;
        let cp = u32::from_str_radix(hex, 16).map_err(|_| "bad hex".to_string())?;
        self.i += 4;
        Ok(cp)
    }
    fn parse_u64(&mut self) -> Result<u64, String> {
        let start = self.i;
        while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
            self.i += 1;
        }
        if start == self.i {
            return self.err("expected number");
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| "bad number".to_string())
    }
    fn parse_bool(&mut self) -> Result<bool, String> {
        if self.b[self.i..].starts_with(b"true") {
            self.i += 4;
            Ok(true)
        } else if self.b[self.i..].starts_with(b"false") {
            self.i += 5;
            Ok(false)
        } else {
            self.err("bad bool")
        }
    }
    fn skip_value(&mut self) -> Result<(), String> {
        self.skip_ws();
        if self.i >= self.b.len() {
            return self.err("missing value");
        }
        match self.b[self.i] {
            b'"' => {
                let _ = self.parse_str()?;
                Ok(())
            }
            b't' | b'f' => {
                let _ = self.parse_bool()?;
                Ok(())
            }
            b'n' => {
                if self.b[self.i..].starts_with(b"null") {
                    self.i += 4;
                    Ok(())
                } else {
                    self.err("bad null")
                }
            }
            b'-' | b'0'..=b'9' => {
                while self.i < self.b.len()
                    && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                Ok(())
            }
            _ => self.err("unsupported value"),
        }
    }
    fn parse_winit_vec(&mut self) -> Result<WinitVec, String> {
        let mut v = WinitVec::default();
        self.skip_ws();
        if self.i >= self.b.len() || self.b[self.i] != b'{' {
            return self.err("expected object");
        }
        self.i += 1;
        loop {
            self.skip_ws();
            if self.i >= self.b.len() {
                return self.err("unterminated object");
            }
            if self.b[self.i] == b'}' {
                self.i += 1;
                return Ok(v);
            }
            let name = self.parse_str()?;
            self.skip_ws();
            if self.i >= self.b.len() || self.b[self.i] != b':' {
                return self.err("expected colon");
            }
            self.i += 1;
            self.skip_ws();
            if self.i >= self.b.len() {
                return self.err("missing value");
            }
            match name.as_str() {
                "id" => v.id = self.parse_str()?,
                "logical_key" => v.logical_key = self.parse_str()?,
                "text" => {
                    if self.b[self.i..].starts_with(b"null") {
                        self.i += 4;
                        v.text = None;
                    } else {
                        v.text = Some(self.parse_str()?);
                    }
                }
                "shift" => v.shift = self.parse_bool()?,
                "ctrl" => v.ctrl = self.parse_bool()?,
                "alt" => v.alt = self.parse_bool()?,
                "super" => v.super_key = self.parse_bool()?,
                "repeat" => v.repeat = self.parse_bool()?,
                "release" => v.release = self.parse_bool()?,
                "kitty_flags" => v.kitty_flags = self.parse_u64()?,
                "app_cursor" => v.app_cursor = self.parse_bool()?,
                "newline_mode" => v.newline_mode = self.parse_bool()?,
                "modify_other_keys" => v.modify_other_keys = self.parse_u64()?,
                "option_as_alt" => v.option_as_alt = self.parse_str()?.to_ascii_lowercase(),
                "shifted_key" => {
                    if self.b[self.i..].starts_with(b"null") {
                        self.i += 4;
                        v.shifted_key = None;
                    } else {
                        v.shifted_key = Some(self.parse_u64()?);
                    }
                }
                "base_layout_key" => {
                    if self.b[self.i..].starts_with(b"null") {
                        self.i += 4;
                        v.base_layout_key = None;
                    } else {
                        v.base_layout_key = Some(self.parse_u64()?);
                    }
                }
                _ => self.skip_value()?,
            }
            self.skip_ws();
            if self.i < self.b.len() && self.b[self.i] == b',' {
                self.i += 1;
                continue;
            }
            if self.i < self.b.len() && self.b[self.i] == b'}' {
                self.i += 1;
                return Ok(v);
            }
            return self.err("expected comma or closing brace");
        }
    }
}

fn parse_winit_line(line: &str) -> Result<WinitVec, String> {
    Parser::new(line).parse_winit_vec()
}

// ---------------------------------------------------------------------------
// Adapter: winit-like -> pkg/vt adapter-parameter JSON
// ---------------------------------------------------------------------------

/// Logical key → pkg/vt key name. Single Unicode scalars become `char:<cp>`
/// (codepoint unchanged; pkg/vt normalises uppercase CSI-u codes itself).
fn map_logical(logical_key: &str) -> String {
    match logical_key {
        "enter" | "tab" | "esc" | "backspace" | "delete" | "insert" | "home" | "end" | "pageup"
        | "pagedown" | "up" | "down" | "left" | "right" | "space" => logical_key.to_string(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            logical_key.to_string()
        }
        _ => {
            // winit Key::Character(s): a single scalar is the normal key case.
            // Multi-scalar logical keys (rare IME/layout output) fall back to
            // the first scalar; the full string stays in `text`.
            let cp = logical_key.chars().next().unwrap_or('\0') as u32;
            format!("char:{cp}")
        }
    }
}

fn map_mods(v: &WinitVec) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if v.shift {
        parts.push("shift");
    }
    if v.ctrl {
        parts.push("ctrl");
    }
    if v.alt {
        parts.push("alt");
    }
    if v.super_key {
        parts.push("super");
    }
    if parts.is_empty() {
        String::from("none")
    } else {
        parts.join("+")
    }
}

fn map_event(v: &WinitVec) -> &'static str {
    if v.release {
        "release"
    } else if v.repeat {
        "repeat"
    } else {
        "press"
    }
}

fn map_option_as_alt(s: &str) -> &'static str {
    match s {
        "none" => "none",
        "left" => "left",
        "right" => "right",
        _ => "both",
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Map one winit-like vector to the adapter-parameter JSON object consumed by
/// the Blood key package.
fn adapter_json(v: &WinitVec) -> String {
    let text = v.text.clone().unwrap_or_default();
    format!(
        "{{\"id\":\"{}\",\"key\":\"{}\",\"text\":\"{}\",\"mods\":\"{}\",\"kitty_flags\":{},\"event\":\"{}\",\"app_cursor\":{},\"newline_mode\":{},\"modify_other_keys\":{},\"option_as_alt\":\"{}\",\"shifted_key\":{},\"base_layout_key\":{}}}",
        json_escape(&v.id),
        json_escape(&map_logical(&v.logical_key)),
        json_escape(&text),
        map_mods(v),
        v.kitty_flags,
        map_event(v),
        v.app_cursor,
        v.newline_mode,
        v.modify_other_keys,
        map_option_as_alt(&v.option_as_alt),
        v.shifted_key.unwrap_or(0),
        v.base_layout_key.unwrap_or(0),
    )
}

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

fn read_input(arg: Option<&str>) -> Result<String, String> {
    match arg {
        None | Some("-") => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("cannot read stdin: {e}"))?;
            Ok(s)
        }
        Some(path) => std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}")),
    }
}

fn parse_all(input: &str) -> Result<Vec<WinitVec>, String> {
    let mut out = Vec::new();
    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        out.push(parse_winit_line(line)?);
    }
    Ok(out)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn bench_vectors() -> Vec<WinitVec> {
    let mut out = Vec::new();
    let mut mk = |id: &str, key: &str, text: Option<&str>, shift: bool, ctrl: bool, alt: bool, flags: u64| {
        let mut v = WinitVec::default();
        v.id = id.into();
        v.logical_key = key.into();
        v.text = text.map(|s| s.into());
        v.shift = shift;
        v.ctrl = ctrl;
        v.alt = alt;
        v.kitty_flags = flags;
        out.push(v);
    };
    mk("a", "a", Some("a"), false, false, false, 0);
    mk("A", "A", Some("A"), true, false, false, 0);
    mk("ctrl_a", "a", Some("a"), false, true, false, 0);
    mk("alt_a", "a", Some("a"), false, false, true, 0);
    mk("enter", "enter", None, false, false, false, 0);
    mk("up", "up", None, false, false, false, 0);
    mk("f1", "f1", None, false, false, false, 0);
    mk("a_kitty", "a", Some("a"), false, true, false, 8);
    mk("A_alt_kitty", "A", Some("A"), true, false, false, 12);
    mk("cyr", "ж", Some("ж"), false, false, false, 0);
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--abi-version") {
        let v = unsafe { sanguis_abi_version() };
        println!("{v}");
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--bench") {
        let n: usize = args
            .get(pos + 1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(5000);
        let base = bench_vectors();
        let mapped: Vec<String> = base.iter().map(adapter_json).collect();
        // warmup
        for j in mapped.iter().take(200) {
            let _ = blood_encode_key(j);
        }
        let mut ffi_ns: Vec<f64> = Vec::with_capacity(n);
        let mut sink = 0usize;
        for i in 0..n {
            let params = &mapped[i % mapped.len()];
            let t0 = Instant::now();
            match blood_encode_key(params) {
                Ok(hex) => sink += hex.len(),
                Err(e) => {
                    eprintln!("sanguis-key-adapter: bench failed: {e}");
                    std::process::exit(1);
                }
            }
            ffi_ns.push(t0.elapsed().as_nanos() as f64);
        }
        // mapping-only latency (pure Rust adapter, no FFI)
        let mut map_ns: Vec<f64> = Vec::with_capacity(n);
        for i in 0..n {
            let v = &base[i % base.len()];
            let t0 = Instant::now();
            let s = adapter_json(v);
            map_ns.push(t0.elapsed().as_nanos() as f64);
            sink += s.len();
        }
        let mean = |xs: &[f64]| xs.iter().sum::<f64>() / (xs.len().max(1) as f64);
        let mut ffi_sorted = ffi_ns.clone();
        ffi_sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut map_sorted = map_ns.clone();
        map_sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let json_len = mapped.iter().map(|s| s.len()).sum::<usize>() / mapped.len().max(1);
        let us = |ns: f64| (ns / 1000.0 * 1000.0).round() / 1000.0;
        println!(
            "{{\"calls\":{},\"vectors\":{},\"avg_param_json_bytes\":{},\"ffi_us\":{{\"min\":{},\"median\":{},\"p95\":{},\"max\":{},\"mean\":{}}},\"adapter_map_us\":{{\"median\":{},\"mean\":{}}},\"sink\":{}}}",
            n,
            base.len(),
            json_len,
            us(ffi_sorted[0]),
            us(percentile(&ffi_sorted, 0.5)),
            us(percentile(&ffi_sorted, 0.95)),
            us(*ffi_sorted.last().unwrap()),
            us(mean(&ffi_ns)),
            us(percentile(&map_sorted, 0.5)),
            us(mean(&map_ns)),
            sink
        );
        return;
    }

    let mode = if args.iter().any(|a| a == "--ffi") {
        "ffi"
    } else {
        "map"
    };
    let path_arg = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(|s| s.as_str());
    let input = match read_input(path_arg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sanguis-key-adapter: {e}");
            std::process::exit(1);
        }
    };
    let vectors = match parse_all(&input) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("sanguis-key-adapter: bad vector JSON: {e}");
            std::process::exit(1);
        }
    };
    let mut out = String::new();
    for v in &vectors {
        let params = adapter_json(v);
        if mode == "ffi" {
            match blood_encode_key(&params) {
                Ok(hex) => {
                    out.push_str(&format!(
                        "{{\"id\":\"{}\",\"hex\":\"{}\"}}\n",
                        json_escape(&v.id),
                        hex
                    ));
                }
                Err(e) => {
                    eprintln!("sanguis-key-adapter: FFI failed for {}: {e}", v.id);
                    std::process::exit(1);
                }
            }
        } else {
            out.push_str(&params);
            out.push('\n');
        }
    }
    if std::io::stdout().write_all(out.as_bytes()).is_err() {
        std::process::exit(1);
    }
    let _ = hex_bytes;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wv(id: &str, logical_key: &str) -> WinitVec {
        let mut v = WinitVec::default();
        v.id = id.into();
        v.logical_key = logical_key.into();
        v
    }

    #[test]
    fn parses_winit_json_line() {
        let line = "{\"id\":\"v1\",\"logical_key\":\"A\",\"text\":\"A\",\"shift\":true,\"ctrl\":false,\"alt\":false,\"super\":false,\"repeat\":false,\"release\":false,\"kitty_flags\":12,\"app_cursor\":true,\"newline_mode\":false,\"modify_other_keys\":2}";
        let v = parse_winit_line(line).unwrap();
        assert_eq!(v.id, "v1");
        assert_eq!(v.logical_key, "A");
        assert_eq!(v.text.as_deref(), Some("A"));
        assert!(v.shift);
        assert_eq!(v.kitty_flags, 12);
        assert!(v.app_cursor);
        assert_eq!(v.modify_other_keys, 2);
        assert_eq!(v.option_as_alt, "both");
        assert_eq!(v.shifted_key, None);
    }

    #[test]
    fn parses_unicode_escapes_and_null_text() {
        let v = parse_winit_line(
            "{\"id\":\"u\",\"logical_key\":\"a\",\"text\":\"\\u0001\",\"ctrl\":true}",
        )
        .unwrap();
        assert_eq!(v.text.as_deref(), Some("\u{1}"));
        let v2 = parse_winit_line("{\"id\":\"n\",\"logical_key\":\"a\",\"text\":null}").unwrap();
        assert_eq!(v2.text, None);
        let v3 = parse_winit_line("{\"id\":\"c\",\"logical_key\":\"ж\",\"text\":\"ж\"}").unwrap();
        assert_eq!(v3.logical_key, "ж");
    }

    #[test]
    fn maps_logical_keys_and_space_norm() {
        assert_eq!(map_logical("a"), "char:97");
        assert_eq!(map_logical("A"), "char:65");
        assert_eq!(map_logical("!"), "char:33");
        assert_eq!(map_logical("ж"), "char:1078");
        assert_eq!(map_logical("space"), "space");
        assert_eq!(map_logical("enter"), "enter");
        assert_eq!(map_logical("f12"), "f12");
        // multi-scalar logical key -> first scalar, text carries the rest
        assert_eq!(map_logical("ab"), "char:97");
    }

    #[test]
    fn maps_mods_incl_super_and_event_action() {
        let mut v = wv("x", "a");
        v.shift = true;
        v.ctrl = true;
        v.alt = true;
        v.super_key = true;
        assert_eq!(map_mods(&v), "shift+ctrl+alt+super");
        let mut v2 = wv("y", "a");
        v2.release = true;
        v2.repeat = true;
        assert_eq!(map_event(&v2), "release");
        assert_eq!(map_event(&wv("z", "a")), "press");
        let mut v3 = wv("r", "a");
        v3.repeat = true;
        assert_eq!(map_event(&v3), "repeat");
    }

    #[test]
    fn adapter_json_shape() {
        let mut v = wv("v", "A");
        v.text = Some("A".into());
        v.shift = true;
        v.kitty_flags = 12;
        v.option_as_alt = "left".into();
        v.shifted_key = Some(65);
        v.base_layout_key = Some(97);
        let js = adapter_json(&v);
        assert!(js.contains("\"key\":\"char:65\""));
        assert!(js.contains("\"text\":\"A\""));
        assert!(js.contains("\"mods\":\"shift\""));
        assert!(js.contains("\"event\":\"press\""));
        assert!(js.contains("\"option_as_alt\":\"left\""));
        assert!(js.contains("\"shifted_key\":65"));
        assert!(js.contains("\"base_layout_key\":97"));
        // text None serialises as ""
        let js2 = adapter_json(&wv("t", "enter"));
        assert!(js2.contains("\"text\":\"\""));
        assert!(js2.contains("\"mods\":\"none\""));
        assert!(js2.contains("\"option_as_alt\":\"both\""));
    }

    #[test]
    fn ffi_roundtrip_basic_vectors() {
        let mut a = wv("a", "a");
        a.text = Some("a".into());
        assert_eq!(blood_encode_key(&adapter_json(&a)).unwrap(), "61");
        let mut b = wv("A_shift", "A");
        b.text = Some("A".into());
        b.shift = true;
        assert_eq!(blood_encode_key(&adapter_json(&b)).unwrap(), "41");
        let mut c = wv("enter", "enter");
        c.newline_mode = true;
        assert_eq!(blood_encode_key(&adapter_json(&c)).unwrap(), "0d0a");
        let mut d = wv("a_all", "a");
        d.text = Some("a".into());
        d.ctrl = true;
        d.kitty_flags = 8;
        assert_eq!(blood_encode_key(&adapter_json(&d)).unwrap(), "1b5b39373b3575");
        let mut e = wv("sup", "a");
        e.text = Some("a".into());
        e.super_key = true;
        e.kitty_flags = 8;
        assert_eq!(blood_encode_key(&adapter_json(&e)).unwrap(), "1b5b39373b3975");
    }
}
