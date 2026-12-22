//! JSON without dependencies: parse to values, print from values.
//!
//! Maps are insertion-ordered, so a parse → print → parse round-trip keeps key
//! order and compares equal. The parser has a depth limit: JSON from the network
//! is untrusted, and a 10 000-deep array must be an error, not a stack overflow.

use crate::error::{ErrKind, Error};
use crate::value::{val_eq, Val};

const MAX_DEPTH: u32 = 128;

pub fn parse(src: &str) -> Result<Val, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut p = P { c: chars, i: 0 };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.i < p.c.len() {
        return Err(p.err("trailing characters after the JSON value"));
    }
    Ok(v)
}

pub fn print(v: &Val) -> String {
    let mut out = String::new();
    write_val(v, &mut out);
    out
}

fn write_val(v: &Val, out: &mut String) {
    match v {
        Val::Nil => out.push_str("null"),
        Val::Bool(true) => out.push_str("true"),
        Val::Bool(false) => out.push_str("false"),
        Val::Int(i) => out.push_str(&i.to_string()),
        Val::Flt(f) => {
            if !f.is_finite() {
                out.push_str("null"); // JSON has no NaN/Inf
            } else if f.fract() == 0.0 {
                out.push_str(&format!("{:.1}", f));
            } else {
                out.push_str(&f.to_string());
            }
        }
        Val::Str(s) => write_str(s, out),
        Val::Sym(s) => write_str(s, out),
        Val::Key(s) => write_str(s, out),
        Val::List(items) => {
            out.push('[');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_val(it, out);
            }
            out.push(']');
        }
        Val::Map(pairs) => {
            out.push('{');
            for (i, (k, v)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                // JSON keys are strings; anything else is rendered as text.
                write_str(&k.render(), out);
                out.push(':');
                write_val(v, out);
            }
            out.push('}');
        }
        Val::Fn(_) | Val::Builtin(_) => out.push_str("null"),
    }
}

fn write_str(s: &str, out: &mut String) {
    out.push('"');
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
    out.push('"');
}

struct P {
    c: Vec<char>,
    i: usize,
}

impl P {
    fn err(&self, msg: &str) -> Error {
        Error::new(ErrKind::Type, format!("json: {} at char {}", msg, self.i))
            .hint("expected RFC 8259 JSON: objects, arrays, strings, numbers, true/false/null")
    }

    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.i += 1;
        }
        c
    }

    fn value(&mut self, depth: u32) -> Result<Val, Error> {
        if depth > MAX_DEPTH {
            return Err(self.err("nesting too deep"));
        }
        self.ws();
        match self.peek() {
            Some('{') => self.object(depth),
            Some('[') => self.array(depth),
            Some('"') => Ok(Val::string(self.string()?)),
            Some('t') => {
                self.literal("true")?;
                Ok(Val::Bool(true))
            }
            Some('f') => {
                self.literal("false")?;
                Ok(Val::Bool(false))
            }
            Some('n') => {
                self.literal("null")?;
                Ok(Val::Nil)
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            Some(_) => Err(self.err("unexpected character")),
            None => Err(self.err("unexpected end of input")),
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), Error> {
        for expected in word.chars() {
            if self.bump() != Some(expected) {
                return Err(self.err(&format!("expected `{}`", word)));
            }
        }
        Ok(())
    }

    fn object(&mut self, depth: u32) -> Result<Val, Error> {
        self.bump(); // {
        let mut pairs: Vec<(Val, Val)> = Vec::new();
        self.ws();
        if self.peek() == Some('}') {
            self.bump();
            return Ok(Val::map(pairs));
        }
        loop {
            self.ws();
            let key = Val::string(self.string()?);
            self.ws();
            if self.bump() != Some(':') {
                return Err(self.err("expected `:` after an object key"));
            }
            let v = self.value(depth + 1)?;
            match pairs.iter().position(|(k, _)| val_eq(k, &key)) {
                Some(pos) => pairs[pos].1 = v, // last duplicate wins
                None => pairs.push((key, v)),
            }
            self.ws();
            match self.bump() {
                Some(',') => continue,
                Some('}') => break,
                _ => return Err(self.err("expected `,` or `}`")),
            }
        }
        Ok(Val::map(pairs))
    }

    fn array(&mut self, depth: u32) -> Result<Val, Error> {
        self.bump(); // [
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(']') {
            self.bump();
            return Ok(Val::list(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.ws();
            match self.bump() {
                Some(',') => continue,
                Some(']') => break,
                _ => return Err(self.err("expected `,` or `]`")),
            }
        }
        Ok(Val::list(items))
    }

    fn string(&mut self) -> Result<String, Error> {
        if self.bump() != Some('"') {
            return Err(self.err("expected a string"));
        }
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return Err(self.err("unterminated string")),
                Some('"') => break,
                Some('\\') => match self.bump() {
                    Some('"') => s.push('"'),
                    Some('\\') => s.push('\\'),
                    Some('/') => s.push('/'),
                    Some('b') => s.push('\u{0008}'),
                    Some('f') => s.push('\u{000c}'),
                    Some('n') => s.push('\n'),
                    Some('r') => s.push('\r'),
                    Some('t') => s.push('\t'),
                    Some('u') => {
                        let hi = self.hex4()?;
                        let ch = if (0xD800..0xDC00).contains(&hi) {
                            // surrogate pair
                            if self.bump() != Some('\\') || self.bump() != Some('u') {
                                return Err(self.err("unpaired surrogate"));
                            }
                            let lo = self.hex4()?;
                            if !(0xDC00..0xE000).contains(&lo) {
                                return Err(self.err("invalid low surrogate"));
                            }
                            let code = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                            char::from_u32(code).ok_or_else(|| self.err("invalid code point"))?
                        } else {
                            char::from_u32(hi).ok_or_else(|| self.err("invalid code point"))?
                        };
                        s.push(ch);
                    }
                    _ => return Err(self.err("unknown escape")),
                },
                Some(c) => s.push(c),
            }
        }
        Ok(s)
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let mut v = 0u32;
        for _ in 0..4 {
            let c = self
                .bump()
                .ok_or_else(|| self.err("truncated \\u escape"))?;
            let d = c.to_digit(16).ok_or_else(|| self.err("bad hex digit"))?;
            v = v * 16 + d;
        }
        Ok(v)
    }

    fn number(&mut self) -> Result<Val, Error> {
        let start = self.i;
        if self.peek() == Some('-') {
            self.bump();
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.bump();
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.bump();
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.bump();
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.bump();
            }
        }
        let text: String = self.c[start..self.i].iter().collect();
        if text.is_empty() || text == "-" {
            return Err(self.err("malformed number"));
        }
        if !is_float {
            if let Ok(i) = text.parse::<i64>() {
                return Ok(Val::Int(i));
            }
        }
        match text.parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(Val::Flt(f)),
            _ => Err(self.err("number out of range")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(src: &str) -> String {
        print(&parse(src).expect("parse"))
    }

    #[test]
    fn scalars_and_collections() {
        assert_eq!(round("1"), "1");
        assert_eq!(round("-2.5"), "-2.5");
        assert_eq!(round("\"a\\nb\""), "\"a\\nb\"");
        assert_eq!(round("true"), "true");
        assert_eq!(round("null"), "null");
        assert_eq!(round("[1,2,3]"), "[1,2,3]");
        assert_eq!(round("{\"a\":1,\"b\":[true]}"), "{\"a\":1,\"b\":[true]}");
    }

    #[test]
    fn key_order_is_preserved_and_duplicates_collapse() {
        assert_eq!(round("{\"b\":1,\"a\":2}"), "{\"b\":1,\"a\":2}");
        assert_eq!(round("{\"a\":1,\"a\":2}"), "{\"a\":2}");
    }

    #[test]
    fn unicode_escapes() {
        assert_eq!(round("\"\\u0041\""), "\"A\"");
        assert_eq!(round("\"\\ud83d\\ude00\""), "\"\u{1f600}\"");
    }

    #[test]
    fn rejects_trailing_and_broken_input() {
        assert!(parse("1 2").is_err());
        assert!(parse("{\"a\" 1}").is_err());
        assert!(parse("[1,2").is_err());
    }

    #[test]
    fn depth_limit_is_an_error() {
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        let e = parse(&deep).unwrap_err();
        assert!(e.msg.contains("too deep"), "{}", e.msg);
    }
}
