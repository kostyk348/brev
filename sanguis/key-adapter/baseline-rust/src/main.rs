//! sanguis-key-adapter-baseline — what tadterm's current winit key layer does
//! with the same winit-like vectors used by the Sanguis-5 adapter pilot.
//!
//! Reads winit-like JSONL vectors (same schema as `adapter-rust`), maps them to
//! `winit::keyboard::Key` + `text` + ctrl/alt/shift/app_cursor/kitty_flags/event
//! exactly the way `tadterm/src/app.rs` calls `encode_key_ex` today (super,
//! newline_mode, modify_other_keys, option_as_alt, shifted/base layout are not
//! part of that API), and prints `{id,hex}` per line (`None` → "").
//!
//! Usage:
//!   sanguis-key-adapter-baseline <vectors.jsonl>
//!   sanguis-key-adapter-baseline <vectors.jsonl> --bench N

use std::io::Read;
use std::time::Instant;
use tadterm::keys::encode_key_ex;
use winit::keyboard::{Key, NamedKey};

#[derive(Debug, Clone)]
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

fn parse_all(input: &str) -> Result<Vec<WinitVec>, String> {
    let mut out = Vec::new();
    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        out.push(Parser::new(line).parse_winit_vec()?);
    }
    Ok(out)
}

fn winit_key(logical_key: &str) -> Key {
    match logical_key {
        "enter" => Key::Named(NamedKey::Enter),
        "tab" => Key::Named(NamedKey::Tab),
        "esc" => Key::Named(NamedKey::Escape),
        "backspace" => Key::Named(NamedKey::Backspace),
        "delete" => Key::Named(NamedKey::Delete),
        "insert" => Key::Named(NamedKey::Insert),
        "home" => Key::Named(NamedKey::Home),
        "end" => Key::Named(NamedKey::End),
        "pageup" => Key::Named(NamedKey::PageUp),
        "pagedown" => Key::Named(NamedKey::PageDown),
        "up" => Key::Named(NamedKey::ArrowUp),
        "down" => Key::Named(NamedKey::ArrowDown),
        "left" => Key::Named(NamedKey::ArrowLeft),
        "right" => Key::Named(NamedKey::ArrowRight),
        "space" => Key::Named(NamedKey::Space),
        "f1" => Key::Named(NamedKey::F1),
        "f2" => Key::Named(NamedKey::F2),
        "f3" => Key::Named(NamedKey::F3),
        "f4" => Key::Named(NamedKey::F4),
        "f5" => Key::Named(NamedKey::F5),
        "f6" => Key::Named(NamedKey::F6),
        "f7" => Key::Named(NamedKey::F7),
        "f8" => Key::Named(NamedKey::F8),
        "f9" => Key::Named(NamedKey::F9),
        "f10" => Key::Named(NamedKey::F10),
        "f11" => Key::Named(NamedKey::F11),
        "f12" => Key::Named(NamedKey::F12),
        _ => Key::Character(logical_key.into()),
    }
}

fn event_type(v: &WinitVec) -> u8 {
    if v.release {
        3
    } else if v.repeat {
        2
    } else {
        1
    }
}

fn encode_vector(v: &WinitVec) -> String {
    let key = winit_key(&v.logical_key);
    // tadterm's API has no super / mode / layout parameters; app.rs passes
    // winit's ctrl/alt/shift, event.text, the frame's kitty_flags/app_cursor
    // and event_type only.
    match encode_key_ex(
        &key,
        v.text.as_deref(),
        v.ctrl,
        v.alt,
        v.shift,
        v.app_cursor,
        (v.kitty_flags & 0xFFFF) as u16,
        event_type(v),
    ) {
        Some(b) => hex_bytes(&b),
        None => String::new(),
    }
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

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(|s| s.as_str());
    let input = match path {
        None | Some("-") => {
            let mut s = String::new();
            if std::io::stdin().read_to_string(&mut s).is_err() {
                eprintln!("sanguis-key-adapter-baseline: cannot read stdin");
                std::process::exit(1);
            }
            s
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(s) => s,
            Err(_) => {
                eprintln!("sanguis-key-adapter-baseline: cannot read {p}");
                std::process::exit(1);
            }
        },
    };
    let vectors = match parse_all(&input) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("sanguis-key-adapter-baseline: bad vector JSON: {e}");
            std::process::exit(1);
        }
    };
    if let Some(pos) = args.iter().position(|a| a == "--bench") {
        let n: usize = args
            .get(pos + 1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(5000);
        // limit to the first 64 vectors as a representative loop
        let pool: Vec<&WinitVec> = vectors.iter().take(64).collect();
        let keys: Vec<Key> = pool.iter().map(|v| winit_key(&v.logical_key)).collect();
        for i in 0..200.min(pool.len()) {
            let v = pool[i];
            let _ = encode_key_ex(
                &keys[i],
                v.text.as_deref(),
                v.ctrl,
                v.alt,
                v.shift,
                v.app_cursor,
                (v.kitty_flags & 0xFFFF) as u16,
                event_type(v),
            );
        }
        let mut ns: Vec<f64> = Vec::with_capacity(n);
        let mut sink = 0usize;
        for i in 0..n {
            let j = i % pool.len();
            let v = pool[j];
            let t0 = Instant::now();
            let r = encode_key_ex(
                &keys[j],
                v.text.as_deref(),
                v.ctrl,
                v.alt,
                v.shift,
                v.app_cursor,
                (v.kitty_flags & 0xFFFF) as u16,
                event_type(v),
            );
            let dt = t0.elapsed().as_nanos() as f64;
            sink += r.map(|b| b.len()).unwrap_or(0);
            ns.push(dt);
        }
        let mean = ns.iter().sum::<f64>() / ns.len().max(1) as f64;
        let mut sorted = ns.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let us = |v: f64| (v / 1000.0 * 1000.0).round() / 1000.0;
        println!(
            "{{\"calls\":{},\"tadterm_us\":{{\"min\":{},\"median\":{},\"p95\":{},\"max\":{},\"mean\":{}}},\"sink\":{}}}",
            n,
            us(sorted[0]),
            us(percentile(&sorted, 0.5)),
            us(percentile(&sorted, 0.95)),
            us(*sorted.last().unwrap()),
            us(mean),
            sink
        );
        return;
    }
    let mut out = String::new();
    for v in &vectors {
        out.push_str(&format!(
            "{{\"id\":\"{}\",\"hex\":\"{}\"}}\n",
            json_escape(&v.id),
            encode_vector(v)
        ));
    }
    use std::io::Write;
    if std::io::stdout().write_all(out.as_bytes()).is_err() {
        std::process::exit(1);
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
    fn parses_and_encodes_basic() {
        let v = Parser::new(
            "{\"id\":\"a\",\"logical_key\":\"a\",\"text\":\"a\",\"kitty_flags\":0}",
        )
        .parse_winit_vec()
        .unwrap();
        assert_eq!(encode_vector(&v), "61");
        let mut u = wv("up", "up");
        assert_eq!(encode_vector(&u), "1b5b41");
        u.app_cursor = true;
        assert_eq!(encode_vector(&u), "1b4f41");
        let mut sp = wv("sp", "space");
        sp.text = Some(" ".into());
        assert_eq!(encode_vector(&sp), "20");
    }

    #[test]
    fn ignores_super_and_mode_fields() {
        let mut a = wv("a", "a");
        a.text = Some("a".into());
        let mut b = a.clone();
        b.super_key = true;
        b.newline_mode = true;
        b.option_as_alt = "none".into();
        assert_eq!(encode_vector(&a), encode_vector(&b));
    }

    #[test]
    fn legacy_release_and_fkeys_are_dropped() {
        let mut r = wv("r", "a");
        r.text = Some("a".into());
        r.release = true;
        assert_eq!(encode_vector(&r), "");
        let f = wv("f1", "f1");
        assert_eq!(encode_vector(&f), "");
    }
}
