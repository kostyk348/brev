//! Error type shared by reader, evaluator and the static checker.
//!
//! Every error carries a stable machine `code` so an agent can branch on it
//! without parsing prose. `hint` is written as an action, not as an apology.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrKind {
    Read,
    Unbound,
    Arity,
    Type,
    Fuel,
    Depth,
    /// Превышен бюджет аллокаций (`--max-alloc` / `BREV_MAX_ALLOC` / `BrevCtx::max_alloc`).
    Limit,
    Capability,
    Runtime,
    Io,
    /// Нарушение контракта при `--assert` (needs/ensures).
    Assert,
}

impl ErrKind {
    pub fn code(self) -> &'static str {
        match self {
            ErrKind::Read => "E-READ",
            ErrKind::Unbound => "E-UNBOUND",
            ErrKind::Arity => "E-ARITY",
            ErrKind::Type => "E-TYPE",
            ErrKind::Fuel => "E-FUEL",
            ErrKind::Depth => "E-DEPTH",
            ErrKind::Limit => "E-LIMIT",
            ErrKind::Capability => "E-CAP",
            ErrKind::Runtime => "E-RUNTIME",
            ErrKind::Io => "E-IO",
            ErrKind::Assert => "E-ASSERT",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Error {
    pub kind: ErrKind,
    pub msg: String,
    pub line: Option<u32>,
    pub hint: Option<String>,
}

impl Error {
    pub fn new(kind: ErrKind, msg: impl Into<String>) -> Self {
        Error {
            kind,
            msg: msg.into(),
            line: None,
            hint: None,
        }
    }
    pub fn at(mut self, line: u32) -> Self {
        self.line = Some(line);
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    /// Machine-readable diagnostic: `{"code":"E-UNBOUND","line":3,"msg":"...","hint":"..."}`
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"code\":\"");
        s.push_str(self.kind.code());
        s.push_str("\",\"line\":");
        match self.line {
            Some(l) => s.push_str(&l.to_string()),
            None => s.push_str("null"),
        }
        s.push_str(",\"msg\":\"");
        json_escape_into(&mut s, &self.msg);
        s.push('"');
        if let Some(h) = &self.hint {
            s.push_str(",\"hint\":\"");
            json_escape_into(&mut s, h);
            s.push('"');
        }
        s.push('}');
        s
    }
}

pub fn json_escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.code(), self.msg)?;
        if let Some(l) = self.line {
            write!(f, " (line {})", l)?;
        }
        if let Some(h) = &self.hint {
            write!(f, "\n  hint: {}", h)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}
