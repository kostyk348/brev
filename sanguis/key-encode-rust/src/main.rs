//! sanguis-key-encode-rust — Rust side of the byte-level key-parity harness.
//!
//! Reads key vectors (one JSON object per line) from a file argument or stdin
//! (`-` / no argument) and prints `{"id":"...","hex":"..."}` per line, where
//! `hex` is the lowercase hex of the bytes produced by
//! `tadterm::keys::encode_key_ex` (the encoder tadterm actually calls in
//! app.rs). `None` (dropped key, unsupported legacy event, F-key outside
//! kitty/flags path) encodes as the empty string.
//!
//! Vector schema is identical to the Blood side (`key-encode/main.blood`).

use std::io::Read;
use tadterm::keys::encode_key_ex;
use winit::keyboard::{Key, NamedKey};

#[derive(Debug, Clone, PartialEq)]
struct KeyVec {
    id: String,
    key: String,
    mods: String,
    kitty_flags: u64,
    event: String,
    app_cursor: bool,
}

/// Minimal flat-JSON-object parser for the vector schema (no serde needed).
fn parse_line(line: &str) -> Result<KeyVec, String> {
    let b = line.as_bytes();
    let mut i = 0usize;
    let mut id = String::new();
    let mut key = String::new();
    let mut mods = String::new();
    let mut kitty_flags = 0u64;
    let mut event = String::new();
    let mut app_cursor = false;

    fn skip_ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && (b[*i] == b' ' || b[*i] == b'\t' || b[*i] == b'\r' || b[*i] == b'\n') {
            *i += 1;
        }
    }
    fn parse_str(b: &[u8], i: &mut usize) -> Result<String, String> {
        if *i >= b.len() || b[*i] != b'"' {
            return Err("expected string".into());
        }
        *i += 1;
        let mut s = String::new();
        while *i < b.len() {
            let c = b[*i];
            *i += 1;
            match c {
                b'"' => return Ok(s),
                b'\\' => {
                    if *i >= b.len() {
                        return Err("bad escape".into());
                    }
                    let e = b[*i];
                    *i += 1;
                    match e {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'/' => s.push('/'),
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'u' => {
                            if *i + 4 > b.len() {
                                return Err("bad unicode escape".into());
                            }
                            let hex = std::str::from_utf8(&b[*i..*i + 4]).map_err(|_| "bad utf8")?;
                            let cp = u32::from_str_radix(hex, 16).map_err(|_| "bad hex")?;
                            if let Some(ch) = char::from_u32(cp) {
                                s.push(ch);
                            }
                            *i += 4;
                        }
                        _ => return Err("unknown escape".into()),
                    }
                }
                _ => {
                    // Copy one UTF-8 scalar from the original &str slice later; here
                    // bytes are reassembled below via the raw slice.
                    let start = *i - 1;
                    let mut end = start + 1;
                    while end < b.len() && (b[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    if let Ok(chunk) = std::str::from_utf8(&b[start..end]) {
                        s.push_str(chunk);
                    }
                    *i = end;
                }
            }
        }
        Err("unterminated string".into())
    }

    skip_ws(b, &mut i);
    if i >= b.len() || b[i] != b'{' {
        return Err("expected object".into());
    }
    i += 1;
    loop {
        skip_ws(b, &mut i);
        if i >= b.len() {
            return Err("unterminated object".into());
        }
        if b[i] == b'}' {
            break;
        }
        let name = parse_str(b, &mut i)?;
        skip_ws(b, &mut i);
        if i >= b.len() || b[i] != b':' {
            return Err("expected colon".into());
        }
        i += 1;
        skip_ws(b, &mut i);
        if i >= b.len() {
            return Err("missing value".into());
        }
        match name.as_str() {
            "id" | "key" | "mods" | "event" => {
                let v = parse_str(b, &mut i)?;
                match name.as_str() {
                    "id" => id = v,
                    "key" => key = v,
                    "mods" => mods = v,
                    _ => event = v,
                }
            }
            "kitty_flags" => {
                let start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                kitty_flags = std::str::from_utf8(&b[start..i])
                    .map_err(|_| "bad number")?
                    .parse()
                    .map_err(|_| "bad number")?;
            }
            "app_cursor" => {
                if b[i..].starts_with(b"true") {
                    app_cursor = true;
                    i += 4;
                } else if b[i..].starts_with(b"false") {
                    app_cursor = false;
                    i += 5;
                } else {
                    return Err("bad bool".into());
                }
            }
            _ => {
                // Skip an unknown scalar/string value.
                if b[i] == b'"' {
                    let _ = parse_str(b, &mut i)?;
                } else {
                    while i < b.len() && b[i] != b',' && b[i] != b'}' {
                        i += 1;
                    }
                }
            }
        }
        skip_ws(b, &mut i);
        if i < b.len() && b[i] == b',' {
            i += 1;
            continue;
        }
        if i < b.len() && b[i] == b'}' {
            break;
        }
        return Err("expected comma or closing brace".into());
    }
    Ok(KeyVec { id, key, mods, kitty_flags, event, app_cursor })
}

fn map_key(k: &str) -> (Key, Option<&'static str>) {
    match k {
        "a" => (Key::Character("a".into()), Some("a")),
        "A" => (Key::Character("A".into()), Some("A")),
        "1" => (Key::Character("1".into()), Some("1")),
        "space" => (Key::Character(" ".into()), Some(" ")),
        "-" => (Key::Character("-".into()), Some("-")),
        "[" => (Key::Character("[".into()), Some("[")),
        "]" => (Key::Character("]".into()), Some("]")),
        "enter" => (Key::Named(NamedKey::Enter), None),
        "tab" => (Key::Named(NamedKey::Tab), None),
        "esc" => (Key::Named(NamedKey::Escape), None),
        "backspace" => (Key::Named(NamedKey::Backspace), None),
        "delete" => (Key::Named(NamedKey::Delete), None),
        "insert" => (Key::Named(NamedKey::Insert), None),
        "home" => (Key::Named(NamedKey::Home), None),
        "end" => (Key::Named(NamedKey::End), None),
        "pageup" => (Key::Named(NamedKey::PageUp), None),
        "pagedown" => (Key::Named(NamedKey::PageDown), None),
        "up" => (Key::Named(NamedKey::ArrowUp), None),
        "down" => (Key::Named(NamedKey::ArrowDown), None),
        "left" => (Key::Named(NamedKey::ArrowLeft), None),
        "right" => (Key::Named(NamedKey::ArrowRight), None),
        "f1" => (Key::Named(NamedKey::F1), None),
        "f2" => (Key::Named(NamedKey::F2), None),
        "f3" => (Key::Named(NamedKey::F3), None),
        "f4" => (Key::Named(NamedKey::F4), None),
        "f5" => (Key::Named(NamedKey::F5), None),
        "f6" => (Key::Named(NamedKey::F6), None),
        "f7" => (Key::Named(NamedKey::F7), None),
        "f8" => (Key::Named(NamedKey::F8), None),
        "f9" => (Key::Named(NamedKey::F9), None),
        "f10" => (Key::Named(NamedKey::F10), None),
        "f11" => (Key::Named(NamedKey::F11), None),
        "f12" => (Key::Named(NamedKey::F12), None),
        _ => (Key::Character("\u{0}".into()), None),
    }
}

fn parse_mods(spec: &str) -> (bool, bool, bool) {
    // (shift, ctrl, alt); tadterm's API has no super modifier parameter.
    if spec == "none" || spec.is_empty() {
        return (false, false, false);
    }
    let mut shift = false;
    let mut ctrl = false;
    let mut alt = false;
    for part in spec.split('+') {
        match part {
            "shift" => shift = true,
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            _ => {}
        }
    }
    (shift, ctrl, alt)
}

fn event_type(ev: &str) -> u8 {
    match ev {
        "repeat" => 2,
        "release" => 3,
        _ => 1,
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

fn encode_vector(v: &KeyVec) -> String {
    let (key, text) = map_key(&v.key);
    let (shift, ctrl, alt) = parse_mods(&v.mods);
    let ev = event_type(&v.event);
    match encode_key_ex(&key, text, ctrl, alt, shift, v.app_cursor, v.kitty_flags as u16, ev) {
        Some(b) => hex_bytes(&b),
        None => String::new(),
    }
}

fn main() {
    let arg = std::env::args().nth(1);
    let input = match arg.as_deref() {
        None | Some("-") => {
            let mut s = String::new();
            if std::io::stdin().read_to_string(&mut s).is_err() {
                eprintln!("sanguis-key-encode-rust: cannot read stdin");
                std::process::exit(1);
            }
            s
        }
        Some(path) => match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(_) => {
                eprintln!("sanguis-key-encode-rust: cannot read {path}");
                std::process::exit(1);
            }
        },
    };
    let mut out = String::new();
    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v = match parse_line(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("sanguis-key-encode-rust: bad vector JSON: {e}");
                std::process::exit(1);
            }
        };
        let hex = encode_vector(&v);
        out.push_str(&format!("{{\"id\":\"{}\",\"hex\":\"{}\"}}\n", v.id, hex));
    }
    use std::io::Write;
    if std::io::stdout().write_all(out.as_bytes()).is_err() {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec(id: &str, key: &str, mods: &str, kitty: u64, event: &str) -> KeyVec {
        KeyVec {
            id: id.into(),
            key: key.into(),
            mods: mods.into(),
            kitty_flags: kitty,
            event: event.into(),
            app_cursor: false,
        }
    }

    #[test]
    fn parses_flat_vector_json() {
        let line = "{\"id\":\"v1\",\"key\":\"up\",\"mods\":\"ctrl+alt\",\"kitty_flags\":5,\"event\":\"release\",\"app_cursor\":true}";
        let v = parse_line(line).unwrap();
        assert_eq!(v.id, "v1");
        assert_eq!(v.key, "up");
        assert_eq!(v.mods, "ctrl+alt");
        assert_eq!(v.kitty_flags, 5);
        assert_eq!(v.event, "release");
        assert!(v.app_cursor);
        let v2 = parse_line("{\"id\":\"v2\",\"key\":\"a\",\"mods\":\"none\",\"kitty_flags\":0,\"event\":\"press\"}").unwrap();
        assert!(!v2.app_cursor);
    }

    #[test]
    fn legacy_printable_mods_and_named() {
        assert_eq!(encode_vector(&vec("a", "a", "none", 0, "press")), "61");
        assert_eq!(encode_vector(&vec("A", "A", "shift", 0, "press")), "41");
        assert_eq!(encode_vector(&vec("c", "a", "ctrl", 0, "press")), "01");
        assert_eq!(encode_vector(&vec("alt", "a", "alt", 0, "press")), "1b61");
        assert_eq!(encode_vector(&vec("ca", "a", "ctrl+alt", 0, "press")), "1b01");
        assert_eq!(encode_vector(&vec("enter", "enter", "none", 0, "press")), "0d");
        assert_eq!(encode_vector(&vec("tab", "tab", "none", 0, "press")), "09");
        assert_eq!(encode_vector(&vec("esc", "esc", "none", 0, "press")), "1b");
        assert_eq!(encode_vector(&vec("bs", "backspace", "none", 0, "press")), "7f");
    }

    #[test]
    fn legacy_named_quirks_are_visible() {
        // tadterm encode_key ignores modifiers on named keys (only alt prefixes ESC).
        assert_eq!(encode_vector(&vec("up_ctrl", "up", "ctrl", 0, "press")), "1b5b41");
        // Legacy F1..F12 go through encode_key -> None (no kitty flags).
        assert_eq!(encode_vector(&vec("f1", "f1", "none", 0, "press")), "");
        // Shift+Tab is plain tab in tadterm legacy.
        assert_eq!(encode_vector(&vec("stab", "tab", "shift", 0, "press")), "09");
    }

    #[test]
    fn app_cursor_switches_arrows() {
        let mut v = vec("up", "up", "none", 0, "press");
        assert_eq!(encode_vector(&v), "1b5b41");
        v.app_cursor = true;
        assert_eq!(encode_vector(&v), "1b4f41");
    }

    #[test]
    fn kitty_flags_paths() {
        assert_eq!(encode_vector(&vec("esc", "esc", "none", 1, "press")), "1b5b323775");
        assert_eq!(encode_vector(&vec("actrl", "a", "ctrl", 1, "press")), "1b5b39373b3575");
        assert_eq!(encode_vector(&vec("aall", "a", "none", 8, "press")), "1b5b393775");
        assert_eq!(encode_vector(&vec("arep", "a", "none", 2, "repeat")), "1b5b39373b313a3275");
        assert_eq!(encode_vector(&vec("arel", "a", "none", 3, "release")), "1b5b39373b313a3375");
        assert_eq!(encode_vector(&vec("arel_off", "a", "none", 1, "release")), "");
        // F1 works once kitty flags are non-zero.
        assert_eq!(encode_vector(&vec("f1", "f1", "none", 1, "press")), "1b4f50");
    }

    #[test]
    fn super_is_not_representable_in_tadterm_api() {
        let plain = encode_vector(&vec("a", "a", "none", 8, "press"));
        let sup = encode_vector(&vec("a", "a", "super", 8, "press"));
        assert_eq!(plain, sup);
    }
}
