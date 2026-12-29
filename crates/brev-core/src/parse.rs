//! Clause syntax: lexer, arity pre-scan, parser.
//!
//! ```text
//! fact(n) = 1 when n <= 1.
//! fact(n) = n * fact(n - 1).
//! main = prn("6! =", fact(6)).
//! ```
//!
//! Design constraints that shape this parser (docs/SYNTAX.md):
//! * the only required closing symbol is `.` at the end of a clause;
//! * an argument list closes by *arity*, so `)` is optional there;
//! * indentation and newlines are insignificant — the parser never counts them;
//! * one arity per name, clauses differ only by guard.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::builtins::BUILTINS;
use crate::error::{ErrKind, Error};
use crate::value::Val;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Name(Rc<str>),
    Int(i64),
    Flt(f64),
    Str(Rc<str>),
    Key(Rc<str>),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Dot,
    Ellipsis,
    Backslash,
    Op(&'static str),
    Quote,
    Backtick,
    Comma,
    Underscore,
    KwIf,
    KwCond,
    KwThen,
    KwElse,
    KwWhen,
    KwAnd,
    KwOr,
    KwNot,
    KwTrue,
    KwFalse,
    KwNil,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '?' || c == '!'
}

pub fn lex(src: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut out: Vec<Token> = Vec::new();
    while i < n {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        match c {
            '(' => {
                out.push(Token {
                    tok: Tok::LParen,
                    line,
                });
                i += 1;
            }
            ')' => {
                out.push(Token {
                    tok: Tok::RParen,
                    line,
                });
                i += 1;
            }
            '[' => {
                out.push(Token {
                    tok: Tok::LBracket,
                    line,
                });
                i += 1;
            }
            ']' => {
                out.push(Token {
                    tok: Tok::RBracket,
                    line,
                });
                i += 1;
            }
            '{' => {
                out.push(Token {
                    tok: Tok::LBrace,
                    line,
                });
                i += 1;
            }
            '}' => {
                out.push(Token {
                    tok: Tok::RBrace,
                    line,
                });
                i += 1;
            }
            '\'' => {
                out.push(Token {
                    tok: Tok::Quote,
                    line,
                });
                i += 1;
            }
            '`' => {
                out.push(Token {
                    tok: Tok::Backtick,
                    line,
                });
                i += 1;
            }
            ',' => {
                out.push(Token {
                    tok: Tok::Comma,
                    line,
                });
                i += 1;
            }
            '\\' => {
                out.push(Token {
                    tok: Tok::Backslash,
                    line,
                });
                i += 1;
            }
            '.' => {
                if i + 2 < n && chars[i + 1] == '.' && chars[i + 2] == '.' {
                    out.push(Token {
                        tok: Tok::Ellipsis,
                        line,
                    });
                    i += 3;
                } else {
                    out.push(Token {
                        tok: Tok::Dot,
                        line,
                    });
                    i += 1;
                }
            }
            '"' => {
                let start_line = line;
                i += 1;
                let mut s = String::new();
                loop {
                    if i >= n {
                        return Err(Error::new(ErrKind::Read, "unterminated string")
                            .at(start_line)
                            .hint("close it with `\"`"));
                    }
                    let ch = chars[i];
                    if ch == '\n' {
                        line += 1;
                    }
                    if ch == '"' {
                        i += 1;
                        break;
                    }
                    if ch == '\\' {
                        i += 1;
                        let e = match chars.get(i).copied() {
                            Some(e) => e,
                            None => {
                                return Err(
                                    Error::new(ErrKind::Read, "unterminated escape").at(line)
                                )
                            }
                        };
                        match e {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '0' => s.push('\0'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            other => {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    format!("unknown escape `\\{}`", other),
                                )
                                .at(line)
                                .hint("allowed: \\n \\t \\r \\0 \\\\ \\\""))
                            }
                        }
                        i += 1;
                        continue;
                    }
                    s.push(ch);
                    i += 1;
                }
                out.push(Token {
                    tok: Tok::Str(Rc::from(s)),
                    line,
                });
            }
            ':' => {
                i += 1;
                let start = i;
                while i < n && is_name_char(chars[i]) {
                    i += 1;
                }
                if start == i {
                    return Err(
                        Error::new(ErrKind::Read, "expected a keyword name after `:`")
                            .at(line)
                            .hint("capabilities are written `caps(:fs :time)`."),
                    );
                }
                let text: String = chars[start..i].iter().collect();
                out.push(Token {
                    tok: Tok::Key(Rc::from(text.as_str())),
                    line,
                });
            }
            _ if c.is_ascii_digit() => {
                let start = i;
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let mut is_float = false;
                if i + 1 < n && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                    is_float = true;
                    i += 1;
                    while i < n && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let text: String = chars[start..i].iter().collect();
                let tok = if is_float {
                    Tok::Flt(text.parse::<f64>().unwrap_or(0.0))
                } else {
                    Tok::Int(text.parse::<i64>().unwrap_or(0))
                };
                out.push(Token { tok, line });
            }
            _ if is_name_start(c) => {
                let start = i;
                while i < n && is_name_char(chars[i]) {
                    i += 1;
                }
                let text: String = chars[start..i].iter().collect();
                let tok = match text.as_str() {
                    "_" => Tok::Underscore,
                    "if" => Tok::KwIf,
                    "cond" => Tok::KwCond,
                    "then" => Tok::KwThen,
                    "else" => Tok::KwElse,
                    "when" => Tok::KwWhen,
                    "and" => Tok::KwAnd,
                    "or" => Tok::KwOr,
                    "not" => Tok::KwNot,
                    "true" => Tok::KwTrue,
                    "false" => Tok::KwFalse,
                    "nil" => Tok::KwNil,
                    _ => Tok::Name(Rc::from(text.as_str())),
                };
                out.push(Token { tok, line });
            }
            _ => {
                let two = if i + 1 < n { Some(chars[i + 1]) } else { None };
                let (tok, width) = match (c, two) {
                    ('<', Some('=')) => (Tok::Op("<="), 2),
                    ('>', Some('=')) => (Tok::Op(">="), 2),
                    ('<', _) => (Tok::Op("<"), 1),
                    ('>', _) => (Tok::Op(">"), 1),
                    ('=', _) => (Tok::Op("="), 1),
                    ('+', _) => (Tok::Op("+"), 1),
                    ('-', _) => (Tok::Op("-"), 1),
                    ('*', _) => (Tok::Op("*"), 1),
                    ('/', _) => (Tok::Op("/"), 1),
                    ('%', _) => (Tok::Op("%"), 1),
                    ('|', _) => (Tok::Op("|"), 1),
                    _ => {
                        return Err(Error::new(
                            ErrKind::Read,
                            format!("unexpected character `{}`", c),
                        )
                        .at(line)
                        .hint("allowed punctuation: ( ) [ ] { } . ' | = < > <= >= + - * / % : ,"))
                    }
                };
                out.push(Token { tok, line });
                i += width;
            }
        }
    }
    out.push(Token {
        tok: Tok::Eof,
        line,
    });
    Ok(out)
}

/// W8: поток лексем в JSON — канонический вид для самодельного токенизатора
/// на BREV (`examples/selfhost/tokenizer.brev`) и `tests/selfhost_diff.py`.
/// Пустые комментарии и `Eof` пропускаются, как их пропускает парсер.
pub fn lex_json(src: &str) -> Result<String, Error> {
    let toks = lex(src)?;
    let mut items: Vec<Val> = Vec::new();
    for token in &toks {
        let (kind, lexeme, value): (&str, String, Option<String>) = match &token.tok {
            Tok::Name(n) => ("name", n.to_string(), None),
            Tok::Int(i) => ("int", i.to_string(), None),
            Tok::Flt(f) => ("float", f.to_string(), None),
            Tok::Str(s) => (
                "str",
                format!("\"{}\"", escape_lexeme(s)),
                Some(s.to_string()),
            ),
            Tok::Key(k) => ("key", format!(":{}", k), None),
            Tok::LParen => ("lparen", "(".into(), None),
            Tok::RParen => ("rparen", ")".into(), None),
            Tok::LBracket => ("lbracket", "[".into(), None),
            Tok::RBracket => ("rbracket", "]".into(), None),
            Tok::LBrace => ("lbrace", "{".into(), None),
            Tok::RBrace => ("rbrace", "}".into(), None),
            Tok::Dot => ("dot", ".".into(), None),
            Tok::Ellipsis => ("ellipsis", "...".into(), None),
            Tok::Backslash => ("backslash", "\\".into(), None),
            Tok::Op(op) => ("op", (*op).into(), None),
            Tok::Quote => ("quote", "'".into(), None),
            Tok::Backtick => ("backtick", "`".into(), None),
            Tok::Comma => ("comma", ",".into(), None),
            Tok::Underscore => ("underscore", "_".into(), None),
            Tok::KwIf => ("kw", "if".into(), None),
            Tok::KwCond => ("kw", "cond".into(), None),
            Tok::KwThen => ("kw", "then".into(), None),
            Tok::KwElse => ("kw", "else".into(), None),
            Tok::KwWhen => ("kw", "when".into(), None),
            Tok::KwAnd => ("kw", "and".into(), None),
            Tok::KwOr => ("kw", "or".into(), None),
            Tok::KwNot => ("kw", "not".into(), None),
            Tok::KwTrue => ("kw", "true".into(), None),
            Tok::KwFalse => ("kw", "false".into(), None),
            Tok::KwNil => ("kw", "nil".into(), None),
            Tok::Eof => continue,
        };
        let mut pairs = vec![
            (Val::string("kind"), Val::string(kind)),
            (Val::string("lexeme"), Val::string(lexeme)),
            (Val::string("line"), Val::Int(token.line as i64)),
        ];
        if let Some(value) = value {
            pairs.push((Val::string("value"), Val::string(value)));
        }
        items.push(Val::map(pairs));
    }
    Ok(crate::json::print(&Val::list(items)))
}

fn escape_lexeme(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// W9: канонический s-expr дамп AST для подмножества, которое разбирает
/// самодельный парсер `examples/selfhost/parser.brev`. Формат совпадает с
/// `ast_program_text(parse_tokens(tokenize(src)))`; файл вне подмножества
/// отклоняется ошибкой с префиксом `outside AST subset:` (дифф-раннер
/// считает такие файлы пропущенными и печатает причину).
pub fn ast_dump(src: &str) -> Result<String, Error> {
    let program = parse(src)?;
    let mut lines = Vec::new();
    for item in &program.items {
        lines.push(ast_item(item)?);
    }
    Ok(lines.join("\n"))
}

fn ast_err(msg: impl Into<String>) -> Error {
    Error::new(ErrKind::Read, format!("outside AST subset: {}", msg.into()))
}

fn ast_item(item: &Item) -> Result<String, Error> {
    match item {
        Item::Clause(c) => {
            if c.variadic {
                return Err(ast_err("variadic clause head `...`"));
            }
            let mut pats = Vec::new();
            for p in &c.pats {
                pats.push(ast_pat(p)?);
            }
            let guard = match &c.guard {
                Some(g) => ast_expr(g)?,
                None => "nil".to_string(),
            };
            Ok(format!(
                "(clause {} ({}) {} {})",
                c.name,
                pats.join(" "),
                guard,
                ast_expr(&c.body)?
            ))
        }
        Item::Binding { name, body, .. } => Ok(format!("(bind {} {})", name, ast_expr(body)?)),
        Item::Expr(body) => Ok(format!("(expr {})", ast_expr(body)?)),
        Item::Record { name, fields, .. } => {
            Ok(format!("(record {} ({}))", name, fields.join(" ")))
        }
        Item::Macro { .. } => Err(ast_err("item `macro`")),
        Item::Variant { name, ctors, .. } => {
            let parts: Vec<String> = ctors
                .iter()
                .map(|(ctor, fields)| {
                    if fields.is_empty() {
                        ctor.to_string()
                    } else {
                        format!("{}({})", ctor, fields.join(" "))
                    }
                })
                .collect();
            Ok(format!("(variant {} ({}))", name, parts.join(" ")))
        }
        Item::Contract {
            name,
            needs,
            ensures,
            ..
        } => {
            let n = match needs {
                Some(v) => ast_expr(v)?,
                None => "nil".to_string(),
            };
            let e = match ensures {
                Some(v) => ast_expr(v)?,
                None => "nil".to_string(),
            };
            Ok(format!("(contract {} {} {})", name, n, e))
        }
        Item::Export { names, .. } => Ok(format!("(export {})", names.join(" "))),
        Item::Undef { names, .. } => Ok(format!("(undef {})", names.join(" "))),
    }
}

fn ast_pat(pat: &Pat) -> Result<String, Error> {
    match pat {
        Pat::Wild => Ok("_".into()),
        Pat::Var(n) => Ok(n.to_string()),
        Pat::Lit(v) => ast_atom(v),
        Pat::Map(fields) => Ok(format!("{{{}}}", fields.join(" "))),
        Pat::List(ps, tail) => {
            let mut parts = Vec::new();
            for p in ps {
                parts.push(ast_pat(p)?);
            }
            let mut out = String::from("[");
            out.push_str(&parts.join(" "));
            if let Some(t) = tail {
                if !ps.is_empty() {
                    out.push(' ');
                }
                out.push_str("| ");
                out.push_str(&ast_pat(t)?);
            }
            out.push(']');
            Ok(out)
        }
        Pat::Or(branches) => {
            let mut parts = Vec::new();
            for b in branches {
                parts.push(ast_pat(b)?);
            }
            Ok(parts.join(" | "))
        }
        Pat::Ctor(name, args) => {
            let mut parts = Vec::new();
            for a in args {
                parts.push(ast_pat(a)?);
            }
            Ok(format!("{}({})", name, parts.join(" ")))
        }
    }
}

fn ast_atom(v: &Val) -> Result<String, Error> {
    match v {
        Val::Nil => Ok("nil".into()),
        Val::Bool(true) => Ok("true".into()),
        Val::Bool(false) => Ok("false".into()),
        Val::Int(i) => Ok(i.to_string()),
        Val::Flt(f) => Ok(ast_float(*f)),
        Val::Str(s) => Ok(ast_quote(s)),
        Val::Key(k) => Ok(format!(":{}", k)),
        Val::Sym(s) => Ok(s.to_string()),
        other => Err(ast_err(format!("literal {:?}", other.type_name()))),
    }
}

fn ast_float(x: f64) -> String {
    if x.fract() == 0.0 && x.is_finite() {
        format!("{:.1}", x)
    } else {
        format!("{}", x)
    }
}

fn ast_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn ast_expr(v: &Val) -> Result<String, Error> {
    match v {
        Val::Nil | Val::Bool(_) | Val::Int(_) | Val::Flt(_) | Val::Str(_) | Val::Key(_) => {
            ast_atom(v)
        }
        Val::Sym(s) => {
            if &**s == "_" {
                Err(ast_err("placeholder `_` in an expression"))
            } else {
                Ok(s.to_string())
            }
        }
        Val::List(items) => ast_form(items),
        other => Err(ast_err(format!("value {:?}", other.type_name()))),
    }
}

fn ast_form(items: &[Val]) -> Result<String, Error> {
    let Some(first) = items.first() else {
        return Err(ast_err("empty list expression"));
    };
    let Val::Sym(head) = first else {
        return Err(ast_err("non-symbol list head"));
    };
    if &**head == "_" {
        return Err(ast_err("placeholder `_` in an expression"));
    }
    match &**head {
        "quote" => Err(ast_err("quote `'`")),
        "quasiquote" | "unquote" => Err(ast_err("quasiquote `` ` ``")),
        "case" => ast_case(items),
        "lambda" => {
            if items.len() != 3 {
                return Err(ast_err("malformed lambda"));
            }
            let Val::List(params) = &items[1] else {
                return Err(ast_err("lambda parameter list"));
            };
            let mut names = Vec::new();
            for p in params.iter() {
                match p {
                    Val::Sym(n) if &**n != "_" => names.push(n.to_string()),
                    _ => return Err(ast_err("lambda parameter")),
                }
            }
            Ok(format!(
                "(lambda ({}) {})",
                names.join(" "),
                ast_expr(&items[2])?
            ))
        }
        _ => {
            let mut parts = vec![head.to_string()];
            for it in &items[1..] {
                parts.push(ast_expr(it)?);
            }
            Ok(format!("({})", parts.join(" ")))
        }
    }
}

/// `case` branches in the AST dump: `(case v (when pat body)... (else body))`.
/// `pat` is the runtime data shape (`(some x)`, `none`, `_`, literals).
fn ast_case(items: &[Val]) -> Result<String, Error> {
    if items.len() < 3 {
        return Err(ast_err("malformed `case` expression"));
    }
    let mut parts = vec!["case".to_string(), ast_expr(&items[1])?];
    for branch in &items[2..] {
        let Val::List(bs) = branch else {
            return Err(ast_err("malformed `case` branch"));
        };
        let Some(Val::Sym(kind)) = bs.first() else {
            return Err(ast_err("malformed `case` branch"));
        };
        if &**kind == "when" && bs.len() == 3 {
            parts.push(format!(
                "(when {} {})",
                ast_case_pat(&bs[1])?,
                ast_expr(&bs[2])?
            ));
        } else if &**kind == "else" && bs.len() == 2 {
            parts.push(format!("(else {})", ast_expr(&bs[1])?));
        } else {
            return Err(ast_err("malformed `case` branch"));
        }
    }
    Ok(format!("({})", parts.join(" ")))
}

fn ast_case_pat(v: &Val) -> Result<String, Error> {
    match v {
        Val::Sym(s) => Ok(s.to_string()),
        Val::List(items) => {
            let Some(Val::Sym(head)) = items.first() else {
                return Err(ast_err("malformed `case` pattern"));
            };
            let mut parts = vec![head.to_string()];
            for it in &items[1..] {
                parts.push(ast_case_pat(it)?);
            }
            Ok(format!("({})", parts.join(" ")))
        }
        other => ast_atom(other),
    }
}

// ---------------------------------------------------------------- AST

/// A clause-head pattern (docs/RESEARCH-patterns.md §1).
///
/// A bare name is a trivial pattern (bind), so every pre-pattern program
/// keeps parsing unchanged.
#[derive(Debug, Clone)]
pub enum Pat {
    /// `_` — matches anything, binds nothing.
    Wild,
    /// A name: binds it; a repeated name in the same head checks equality.
    Var(Rc<str>),
    /// Scalar literal: number, string, `:key`, `true/false/nil`.
    Lit(Val),
    /// `[p ...]` or `[p ... | tail]`; `tail` is `Var` or `Wild` (v1).
    List(Vec<Pat>, Option<Box<Pat>>),
    /// `{f1 f2}` — open map/record: keys `:f1 :f2` must be present;
    /// each field name is bound to its value.
    Map(Vec<Rc<str>>),
    /// `p | q` — alternatives (v1: literals and `_` only).
    Or(Vec<Pat>),
    /// `ctor(p ...)` — variant constructor pattern (W3).
    Ctor(Rc<str>, Vec<Pat>),
}

impl Pat {
    /// Names bound by this pattern, in left-to-right appearance order.
    pub fn bindings(&self, out: &mut Vec<Rc<str>>) {
        match self {
            Pat::Wild | Pat::Lit(_) => {}
            Pat::Var(n) => out.push(n.clone()),
            Pat::List(ps, tail) => {
                for p in ps {
                    p.bindings(out);
                }
                if let Some(t) = tail {
                    t.bindings(out);
                }
            }
            Pat::Map(fields) => {
                for f in fields {
                    out.push(f.clone());
                }
            }
            Pat::Or(branches) => {
                for b in branches {
                    b.bindings(out);
                }
            }
            Pat::Ctor(_, args) => {
                for a in args {
                    a.bindings(out);
                }
            }
        }
    }

    /// True when the pattern is just a variable name (legacy head slot).
    pub fn is_var(&self) -> bool {
        matches!(self, Pat::Var(_))
    }
}

impl PartialEq for Pat {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Pat::Wild, Pat::Wild) => true,
            (Pat::Var(a), Pat::Var(b)) => a == b,
            (Pat::Lit(a), Pat::Lit(b)) => crate::value::val_eq(a, b),
            (Pat::List(ps, ts), Pat::List(qs, tq)) => {
                ps.len() == qs.len()
                    && ps.iter().zip(qs.iter()).all(|(a, b)| a == b)
                    && match (ts, tq) {
                        (None, None) => true,
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    }
            }
            (Pat::Map(a), Pat::Map(b)) => a == b,
            (Pat::Or(a), Pat::Or(b)) => a == b,
            (Pat::Ctor(a, xs), Pat::Ctor(b, ys)) => a == b && xs == ys,
            _ => false,
        }
    }
}

impl std::fmt::Display for Pat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pat::Wild => f.write_str("_"),
            Pat::Var(n) => f.write_str(n),
            Pat::Lit(v) => write!(f, "{}", v),
            Pat::List(ps, tail) => {
                f.write_str("[")?;
                for (i, p) in ps.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{}", p)?;
                }
                if let Some(t) = tail {
                    if !ps.is_empty() {
                        f.write_str(" ")?;
                    }
                    write!(f, "| {}", t)?;
                }
                f.write_str("]")
            }
            Pat::Map(fields) => {
                f.write_str("{")?;
                for (i, name) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    f.write_str(name)?;
                }
                f.write_str("}")
            }
            Pat::Or(branches) => {
                for (i, b) in branches.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{}", b)?;
                }
                Ok(())
            }
            Pat::Ctor(name, args) => {
                f.write_str(name)?;
                if !args.is_empty() {
                    f.write_str("(")?;
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            f.write_str(" ")?;
                        }
                        write!(f, "{}", a)?;
                    }
                    f.write_str(")")?;
                }
                Ok(())
            }
        }
    }
}

pub struct Clause {
    pub name: Rc<str>,
    /// Slot names kept for users that only need arity/scope: one entry per
    /// pattern slot, `_` for a non-variable pattern.
    pub params: Vec<Rc<str>>,
    /// Actual head patterns, one per slot (same length as `params`).
    pub pats: Vec<Pat>,
    pub variadic: bool,
    pub guard: Option<Val>,
    pub body: Val,
    pub line: u32,
    /// Эскейп-хатч строгой линзы: `f(x :any) = ...` — клауза вне проверки.
    pub relaxed: bool,
}

pub enum Item {
    Clause(Clause),
    /// `export f g.` — публичный интерфейс модуля (W6): статический контракт
    /// видимости для чекера/LSP. Рантайм-образ плоский (`load` определяет всё).
    Export {
        names: Vec<Rc<str>>,
        line: u32,
    },
    /// `undef f g.` — убрать имена из живого образа (W6).
    Undef {
        names: Vec<Rc<str>>,
        line: u32,
    },
    /// `contract f needs … ensures … .` — контракт функции (W4). Не исполняется
    /// в обычном режиме; `--assert` проверяет пре-/постусловия на вызове.
    Contract {
        name: Rc<str>,
        needs: Option<Val>,
        ensures: Option<Val>,
        line: u32,
    },
    /// `record Point(x y).` — объявление формы; `Point(1 2)` строит словарь,
    /// `p:x` читает поле.
    Record {
        name: Rc<str>,
        fields: Vec<Rc<str>>,
        line: u32,
    },
    /// `variant Opt(some(x) none).` — сумма типов: конструкторы с полями.
    Variant {
        name: Rc<str>,
        ctors: Vec<(Rc<str>, Vec<Rc<str>>)>,
        line: u32,
    },
    /// `macro name(p1 p2) = `template.` — шаблон с квазицитированием:
    /// внутри обратной кавычки `,x` подставляет форму аргумента.
    Macro {
        name: Rc<str>,
        params: Vec<Rc<str>>,
        template: Val,
        line: u32,
    },
    Binding {
        name: Rc<str>,
        body: Val,
        line: u32,
    },
    Expr(Val),
}

pub struct Program {
    pub items: Vec<Item>,
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Program({} item(s))", self.items.len())
    }
}

impl Program {
    /// Names of top-level clauses and bindings, in source order — used by
    /// `watch` to report what got re-emitted.
    pub fn top_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for it in &self.items {
            match it {
                Item::Clause(c) => out.push(c.name.to_string()),
                Item::Macro { name, .. } => out.push(name.to_string()),
                Item::Record { name, .. } => out.push(name.to_string()),
                Item::Variant { name, .. } => out.push(name.to_string()),
                Item::Binding { name, .. } => out.push(name.to_string()),
                Item::Export { .. } | Item::Undef { .. } => {}
                Item::Contract { .. } => {}
                Item::Expr(_) => {}
            }
        }
        out
    }
}

/// Ссылка на модуль в верхнеуровневой клаузе `load("путь")` — для `brev build`.
pub fn load_target(item: &Item) -> Option<String> {
    let Item::Expr(Val::List(items)) = item else {
        return None;
    };
    if items.len() != 2 {
        return None;
    }
    match (&items[0], &items[1]) {
        (Val::Sym(head), Val::Str(path)) if &**head == "load" => Some(path.to_string()),
        _ => None,
    }
}

/// Собрать программу в один файл: `load("…")` заменяется содержимым модуля.
/// Циклы и повторные загрузки отсекаются по каноническому пути.
pub fn bundle(
    entry: &std::path::Path,
    loader: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    let mut collected: Vec<Item> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    inline(entry, loader, &mut seen, &mut collected)?;
    Ok(crate::fmt::format_program(&Program { items: collected }))
}

/// W8 `brev pack`: строгая сборка в один файл.
///
/// Отличия от [`bundle`] (оставленного для совместимости `brev build`):
/// * цикл `load` — ошибка с цепочкой путей (`a -> b -> a`), а не молчаливый разрез;
/// * `load(...)` без строкового литерала на верхнем уровне — ошибка, а не
///   оставшаяся в выводе внешняя зависимость;
/// * отсутствующий модуль — ошибка с именем файла.
///
/// Повторная загрузка одного модуля (по каноническому пути) встраивается один
/// раз; порядок — детерминированный обход в глубину в порядке появления
/// `load`, поэтому встраиваемый код стоит ровно на месте `load` и исполняется
/// так же, как при обычной загрузке.
pub fn pack(
    entry: &std::path::Path,
    loader: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    let mut collected: Vec<Item> = Vec::new();
    let mut done: Vec<String> = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    pack_inline(entry, true, loader, &mut stack, &mut done, &mut collected)?;
    Ok(crate::fmt::format_program(&Program { items: collected }))
}

fn pack_inline(
    path: &std::path::Path,
    is_entry: bool,
    loader: &mut dyn FnMut(&str) -> Result<String, String>,
    stack: &mut Vec<(String, String)>,
    done: &mut Vec<String>,
    out: &mut Vec<Item>,
) -> Result<(), String> {
    let key = std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| path.to_string_lossy().to_string());
    let display = path.to_string_lossy().to_string();
    if let Some(at) = stack.iter().position(|(k, _)| k == &key) {
        let mut chain: Vec<String> = stack[at..].iter().map(|(_, d)| d.clone()).collect();
        chain.push(display);
        return Err(format!(
            "cycle in load(): {} (module `{}` is already being loaded)",
            chain.join(" -> "),
            path.display()
        ));
    }
    if done.iter().any(|s| s == &key) {
        return Ok(());
    }
    let source = loader(&path.to_string_lossy()).map_err(|error| {
        if is_entry {
            format!("cannot read entry `{}`: {}", path.display(), error)
        } else {
            format!("cannot load module `{}`: {}", path.display(), error)
        }
    })?;
    let program =
        crate::parse::parse(&source).map_err(|e| format!("{}: {}", path.display(), e.msg))?;
    let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    stack.push((key.clone(), display));
    for item in program.items {
        let is_load = matches!(&item, Item::Expr(Val::List(items))
            if matches!(items.first(), Some(Val::Sym(head)) if &**head == "load"));
        if is_load {
            let Some(target) = load_target(&item) else {
                return Err(format!(
                    "{}: load(...) needs exactly one string literal path, e.g. load(\"mod.brev\")",
                    path.display()
                ));
            };
            let direct = std::path::PathBuf::from(&target);
            let candidate = if direct.is_absolute() || direct.exists() {
                direct
            } else {
                base.join(&target)
            };
            pack_inline(&candidate, false, loader, stack, done, out)?;
        } else {
            out.push(item);
        }
    }
    stack.pop();
    done.push(key);
    Ok(())
}

fn inline(
    path: &std::path::Path,
    loader: &mut dyn FnMut(&str) -> Result<String, String>,
    seen: &mut Vec<String>,
    out: &mut Vec<Item>,
) -> Result<(), String> {
    let key = std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| path.to_string_lossy().to_string());
    if seen.iter().any(|s| s == &key) {
        return Ok(());
    }
    seen.push(key);
    let source = loader(&path.to_string_lossy())
        .map_err(|error| format!("{}: {}", path.display(), error))?;
    let program =
        crate::parse::parse(&source).map_err(|e| format!("{}: {}", path.display(), e.msg))?;
    let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for item in program.items {
        match load_target(&item) {
            Some(target) => {
                // Путь в `load` — как в рантайме: относительно текущего каталога,
                // а если там не нашлось — относительно файла, где стоит load.
                let direct = std::path::PathBuf::from(&target);
                let candidate = if direct.is_absolute() || direct.exists() {
                    direct
                } else {
                    base.join(&target)
                };
                inline(&candidate, loader, seen, out)?;
            }
            None => out.push(item),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- arities

#[derive(Default, Clone, Debug)]
pub struct Arities {
    pub arity: HashMap<Rc<str>, usize>,
    pub variadic: HashSet<Rc<str>>,
}

impl Arities {
    /// Arity of a head: `Some(n)` exact, `None` variadic, `Err` unknown.
    pub fn of(&self, name: &str) -> Option<usize> {
        self.arity.get(name).copied()
    }
}

fn seed_builtins(ar: &mut Arities) {
    for d in BUILTINS {
        match d.arity {
            Some(n) => {
                ar.arity.insert(Rc::from(d.name), n as usize);
            }
            None => {
                ar.variadic.insert(Rc::from(d.name));
            }
        }
    }
}

/// Statement starts only: a head is `NAME ( ... ) =`, and a statement starts at
/// the beginning of the file or right after a `.`. Restricting the scan this
/// way keeps `if f(x) = 0 then ...` from being mistaken for a declaration.
pub fn prescan(toks: &[Token]) -> Result<Arities, Error> {
    let mut ar = Arities::default();
    seed_builtins(&mut ar);
    let mut stmt_start = true;
    let mut i = 0usize;
    while i < toks.len() {
        match &toks[i].tok {
            Tok::Dot => {
                stmt_start = true;
                i += 1;
                continue;
            }
            Tok::Eof => break,
            _ => {}
        }
        if !stmt_start {
            i += 1;
            continue;
        }
        stmt_start = false;
        let name = match &toks[i].tok {
            Tok::Name(n) => n.clone(),
            _ => {
                i += 1;
                continue;
            }
        };
        if !matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::LParen)) {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let mut depth = 0i32;
        let mut params = 0usize;
        let mut variadic = false;
        let mut alt = false;
        loop {
            let t = match toks.get(j) {
                Some(t) => &t.tok,
                None => return Ok(ar),
            };
            match t {
                Tok::Eof => return Ok(ar),
                Tok::LParen | Tok::LBracket | Tok::LBrace => {
                    if depth == 1 {
                        // a new slot starts with `(`, `[` or `{`, unless `(`
                        // attaches to a constructor pattern: `f(some(_))`
                        let attaches = matches!(t, Tok::LParen)
                            && matches!(
                                toks.get(j.wrapping_sub(1)).map(|x| &x.tok),
                                Some(Tok::Name(_))
                                    | Some(Tok::Underscore)
                                    | Some(Tok::RParen)
                                    | Some(Tok::RBracket)
                                    | Some(Tok::RBrace)
                            );
                        if !attaches && !alt {
                            params += 1;
                        }
                        alt = false;
                    }
                    depth += 1;
                }
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                _ if depth == 1 => match t {
                    Tok::Key(k) if &**k == "any" => {
                        // `:any` — аннотация клаузы, а не новый слот шаблона
                    }
                    Tok::Name(_)
                    | Tok::Underscore
                    | Tok::Int(_)
                    | Tok::Flt(_)
                    | Tok::Str(_)
                    | Tok::Key(_)
                    | Tok::KwTrue
                    | Tok::KwFalse
                    | Tok::KwNil => {
                        if !alt {
                            params += 1;
                        }
                        alt = false;
                    }
                    Tok::Op("|") => alt = true,
                    Tok::Ellipsis => variadic = true,
                    _ => {}
                },
                _ => {}
            }
            j += 1;
        }
        if matches!(toks.get(j).map(|t| &t.tok), Some(Tok::Op("="))) {
            if let Some(prev) = ar.arity.get(&name).copied() {
                if prev != params && !variadic && !ar.variadic.contains(&name) {
                    return Err(Error::new(
                        ErrKind::Read,
                        format!(
                            "all clauses of `{}` must have the same arity ({} and {})",
                            name, prev, params
                        ),
                    )
                    .at(toks[i].line)
                    .hint(
                        "arity drives parsing, so overloading by arity is not allowed: use guards",
                    ));
                }
            } else {
                ar.arity.insert(name.clone(), params);
            }
            if variadic {
                ar.variadic.insert(name.clone());
            }
        }
        i += 1;
    }
    Ok(ar)
}

// ---------------------------------------------------------------- parser

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
    ar: Arities,
    /// True while parsing the right-hand side of a pipe: there a call may be
    /// partially applied, because the pipe supplies the last argument.
    stage: bool,
}

pub fn parse(src: &str) -> Result<Program, Error> {
    let toks = lex(src)?;
    let ar = prescan(&toks)?;
    let mut p = Parser {
        toks,
        pos: 0,
        ar,
        stage: false,
    };
    p.program()
}

pub fn count_lexemes(src: &str) -> usize {
    match lex(src) {
        Ok(v) => v.len().saturating_sub(1),
        Err(_) => src.split_whitespace().count(),
    }
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].tok
    }

    fn at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }

    fn line(&self) -> u32 {
        self.toks[self.pos.min(self.toks.len() - 1)].line
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].tok.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn program(&mut self) -> Result<Program, Error> {
        let mut items = Vec::new();
        loop {
            while matches!(self.peek(), Tok::Dot | Tok::Comma) {
                self.bump();
            }
            if matches!(self.peek(), Tok::Eof) {
                break;
            }
            items.push(self.item()?);
        }
        Ok(Program { items })
    }

    fn item(&mut self) -> Result<Item, Error> {
        let line = self.line();
        // W6 `export f g.` — список публичных имён модуля. Слова `export` и
        // `undef` зарезервированы в начале элемента: `export.` — ошибка, а не
        // привязка с таким именем.
        if matches!(self.peek(), Tok::Name(n) if &**n == "export") {
            self.bump(); // export
            let names = self.name_list("export")?;
            self.dot()?;
            return Ok(Item::Export { names, line });
        }
        // W6 `undef f g.` — убрать имена из живого образа.
        if matches!(self.peek(), Tok::Name(n) if &**n == "undef") {
            self.bump(); // undef
            let names = self.name_list("undef")?;
            self.dot()?;
            return Ok(Item::Undef { names, line });
        }
        // `contract fact needs n >= 0 and n is int ensures result >= 1.` — W4.
        // Разбирается до клауз: `needs`/`ensures` — обычные имена, роль задаёт
        // позиция после `contract <имя>`.
        if matches!(self.peek(), Tok::Name(n) if &**n == "contract") {
            if let Tok::Name(cname) = self.at(1).clone() {
                if matches!(self.at(2), Tok::Name(k) if &**k == "needs" || &**k == "ensures") {
                    self.bump(); // contract
                    self.bump(); // имя функции
                    let mut needs: Option<Val> = None;
                    let mut ensures: Option<Val> = None;
                    loop {
                        let kw = match self.peek() {
                            Tok::Name(k) if &**k == "needs" => "needs",
                            Tok::Name(k) if &**k == "ensures" => "ensures",
                            _ => break,
                        };
                        self.bump();
                        if kw == "needs" {
                            if needs.is_some() {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    "duplicate `needs` in a contract",
                                )
                                .at(self.line())
                                .hint("one `needs` and one `ensures` per contract"));
                            }
                            needs = Some(self.expr()?);
                        } else {
                            if ensures.is_some() {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    "duplicate `ensures` in a contract",
                                )
                                .at(self.line())
                                .hint("one `needs` and one `ensures` per contract"));
                            }
                            ensures = Some(self.expr()?);
                        }
                    }
                    if needs.is_none() && ensures.is_none() {
                        return Err(Error::new(
                            ErrKind::Read,
                            "empty contract: need `needs` or `ensures`",
                        )
                        .at(line)
                        .hint("contract fact needs n >= 0 ensures result >= 1."));
                    }
                    self.dot()?;
                    return Ok(Item::Contract {
                        name: cname,
                        needs,
                        ensures,
                        line,
                    });
                }
            }
        }
        // `variant Opt(some(x) none).` — объявление суммы типов (W3).
        if matches!(self.peek(), Tok::Name(n) if &**n == "variant") {
            if let Tok::Name(name) = self.at(1).clone() {
                if matches!(self.at(2), Tok::LParen) {
                    self.bump(); // variant
                    self.bump(); // имя суммы
                    self.bump(); // (
                    let mut ctors: Vec<(Rc<str>, Vec<Rc<str>>)> = Vec::new();
                    loop {
                        while matches!(self.peek(), Tok::Comma) {
                            self.bump();
                        }
                        match self.peek().clone() {
                            Tok::RParen => {
                                self.bump();
                                break;
                            }
                            Tok::Name(ctor) => {
                                self.bump();
                                let mut fields = Vec::new();
                                if matches!(self.peek(), Tok::LParen) {
                                    self.bump();
                                    loop {
                                        while matches!(self.peek(), Tok::Comma) {
                                            self.bump();
                                        }
                                        match self.peek().clone() {
                                            Tok::RParen => {
                                                self.bump();
                                                break;
                                            }
                                            Tok::Name(field) => {
                                                fields.push(field);
                                                self.bump();
                                            }
                                            Tok::Underscore => {
                                                fields.push(Rc::from("_"));
                                                self.bump();
                                            }
                                            Tok::Eof => {
                                                return Err(Error::new(
                                                    ErrKind::Read,
                                                    "unclosed variant constructor field list",
                                                )
                                                .at(line)
                                                .hint("variant Opt(some(x) none)."))
                                            }
                                            other => {
                                                return Err(Error::new(
                                                    ErrKind::Read,
                                                    format!(
                                                        "unexpected {:?} in variant constructor",
                                                        other
                                                    ),
                                                )
                                                .at(self.line())
                                                .hint("constructor fields are names: some(x)"))
                                            }
                                        }
                                    }
                                }
                                if ctors.iter().any(|(c, _)| *c == ctor) {
                                    return Err(Error::new(
                                        ErrKind::Read,
                                        format!("duplicate variant constructor `{}`", ctor),
                                    )
                                    .at(line)
                                    .hint("each constructor name appears once in a variant"));
                                }
                                ctors.push((ctor, fields));
                            }
                            Tok::Eof => {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    "unclosed variant declaration",
                                )
                                .at(line)
                                .hint("variant Opt(some(x) none)."))
                            }
                            other => {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    format!("unexpected {:?} in variant declaration", other),
                                )
                                .at(self.line())
                                .hint("variant Opt(some(x) none)."))
                            }
                        }
                    }
                    self.dot()?;
                    return Ok(Item::Variant { name, ctors, line });
                }
            }
        }
        // `record Point(x y).` — объявление именованной формы.
        if matches!(self.peek(), Tok::Name(n) if &**n == "record") {
            if let Tok::Name(name) = self.at(1).clone() {
                if matches!(self.at(2), Tok::LParen) {
                    self.bump(); // record
                    self.bump(); // имя
                    let (fields, _variadic) = self.name_params()?;
                    self.dot()?;
                    return Ok(Item::Record { name, fields, line });
                }
            }
        }
        // `macro` — зарезервированное слово в начале клаузы.
        if matches!(self.peek(), Tok::Name(n) if &**n == "macro") {
            if let Tok::Name(name) = self.at(1).clone() {
                if matches!(self.at(2), Tok::LParen) {
                    self.bump(); // macro
                    self.bump(); // имя
                    let (params, _variadic) = self.name_params()?;
                    if !matches!(self.peek(), Tok::Op("=")) {
                        return Err(
                            Error::new(ErrKind::Read, "expected `=` after the macro name")
                                .at(line)
                                .hint("macro unless(c t) = `if ,c then nil else ,t."),
                        );
                    }
                    self.bump();
                    let raw = self.expr()?;
                    // Тело макроса обязано быть квазицитатой: `…` — иначе
                    // подставлять формы нечем.
                    let template = match &raw {
                        Val::List(items)
                            if items.len() == 2
                                && matches!(&items[0], Val::Sym(h) if &**h == "quasiquote") =>
                        {
                            items[1].clone()
                        }
                        _ => {
                            return Err(Error::new(
                                ErrKind::Read,
                                "a macro body must be a quasiquote template".to_string(),
                            )
                            .at(line)
                            .hint("macro unless(c t) = `if ,c then nil else ,t."))
                        }
                    };
                    self.dot()?;
                    return Ok(Item::Macro {
                        name,
                        params,
                        template,
                        line,
                    });
                }
            }
        }
        if let Tok::Name(name) = self.peek().clone() {
            if matches!(self.at(1), Tok::Op("=")) {
                self.bump(); // name
                self.bump(); // =
                let body = self.expr()?;
                self.dot()?;
                return Ok(Item::Binding { name, body, line });
            }
            if matches!(self.at(1), Tok::LParen) && self.head_at() {
                self.bump(); // name
                let (pats, variadic, relaxed) = self.pat_params()?;
                let params: Vec<Rc<str>> = pats
                    .iter()
                    .map(|p| match p {
                        Pat::Var(n) => n.clone(),
                        _ => Rc::from("_"),
                    })
                    .collect();
                if !matches!(self.peek(), Tok::Op("=")) {
                    return Err(
                        Error::new(ErrKind::Read, "expected `=` after the parameter list")
                            .at(line)
                            .hint("a clause is written: f(a b) = expr ."),
                    );
                }
                self.bump();
                let body = self.expr()?;
                let guard = if matches!(self.peek(), Tok::KwWhen) {
                    self.bump();
                    Some(self.expr()?)
                } else {
                    None
                };
                self.dot()?;
                return Ok(Item::Clause(Clause {
                    name,
                    params,
                    pats,
                    variadic,
                    guard,
                    body,
                    line,
                    relaxed,
                }));
            }
        }
        let e = self.expr()?;
        self.dot()?;
        Ok(Item::Expr(e))
    }

    /// Список имён до `.` для `export`/`undef`: запятые — шум.
    fn name_list(&mut self, kw: &str) -> Result<Vec<Rc<str>>, Error> {
        let mut names = Vec::new();
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump();
            }
            match self.peek().clone() {
                Tok::Dot | Tok::Eof => break,
                Tok::Name(n) => {
                    if names.iter().any(|x: &Rc<str>| **x == *n) {
                        return Err(Error::new(
                            ErrKind::Read,
                            format!("duplicate name `{}` in `{}`", n, kw),
                        )
                        .at(self.line())
                        .hint(format!("list each name once: {kw} f g.")));
                    }
                    names.push(n);
                    self.bump();
                }
                other => {
                    return Err(Error::new(
                        ErrKind::Read,
                        format!("`{}` expects names, got {:?}", kw, other),
                    )
                    .at(self.line())
                    .hint(format!("{kw} f g.")));
                }
            }
        }
        if names.is_empty() {
            return Err(
                Error::new(ErrKind::Read, format!("`{}` needs at least one name", kw))
                    .at(self.line())
                    .hint(format!("{kw} f g.")),
            );
        }
        Ok(names)
    }

    fn head_at(&self) -> bool {
        let mut depth = 0i32;
        let mut k = self.pos + 1;
        loop {
            let t = match self.toks.get(k) {
                Some(t) => &t.tok,
                None => return false,
            };
            match t {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                Tok::Eof => return false,
                _ => {}
            }
            k += 1;
        }
        matches!(self.toks.get(k).map(|t| &t.tok), Some(Tok::Op("=")))
    }

    /// Names-only parameter list: `record`, `macro`, lambdas. Patterns are
    /// only allowed in clause heads.
    fn name_params(&mut self) -> Result<(Vec<Rc<str>>, bool), Error> {
        let line = self.line();
        if !matches!(self.peek(), Tok::LParen) {
            return Err(Error::new(ErrKind::Read, "expected `(`").at(line));
        }
        self.bump();
        let mut params = Vec::new();
        let mut variadic = false;
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump(); // `f(a, b)` и `f(a b)` — одно и то же
            }
            match self.peek().clone() {
                Tok::RParen => {
                    self.bump();
                    break;
                }
                Tok::Name(n) => {
                    params.push(n);
                    self.bump();
                }
                Tok::Ellipsis => {
                    variadic = true;
                    self.bump();
                }
                Tok::Eof => {
                    return Err(Error::new(ErrKind::Read, "unclosed parameter list")
                        .at(line)
                        .hint("close it with `)`"))
                }
                other => {
                    return Err(Error::new(
                        ErrKind::Read,
                        format!("unexpected {:?} in a parameter list", other),
                    )
                    .at(self.line())
                    .hint("parameters are names, optionally ending with `...`"))
                }
            }
        }
        Ok((params, variadic))
    }

    // -------------------------------------------------------- head patterns

    fn pat_err(&self, msg: &str, hint: &str) -> Error {
        Error::new(ErrKind::Read, format!("E-PAT: {}", msg))
            .at(self.line())
            .hint(hint)
    }

    /// Clause head: a list of patterns, optionally ending with `...`.
    fn pat_params(&mut self) -> Result<(Vec<Pat>, bool, bool), Error> {
        let line = self.line();
        if !matches!(self.peek(), Tok::LParen) {
            return Err(Error::new(ErrKind::Read, "expected `(`").at(line));
        }
        self.bump();
        let mut pats = Vec::new();
        let mut variadic = false;
        let mut relaxed = false;
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump(); // commas are noise (R8)
            }
            match self.peek().clone() {
                Tok::RParen => {
                    self.bump();
                    break;
                }
                Tok::Ellipsis => {
                    variadic = true;
                    self.bump();
                }
                Tok::Eof => {
                    return Err(Error::new(ErrKind::Read, "unclosed parameter list")
                        .at(line)
                        .hint("close it with `)`"))
                }
                _ => {
                    pats.push(self.pat()?);
                    if let Tok::Key(k) = self.peek().clone() {
                        if &*k == "any" {
                            self.bump();
                            relaxed = true;
                        } else {
                            return Err(self
                                .pat_err(
                                    &format!("unknown annotation `:{}` in a head", k),
                                    "the only clause annotation is `:any` (escape hatch)",
                                )
                                .at(self.line()));
                        }
                    }
                }
            }
        }
        Ok((pats, variadic, relaxed))
    }

    /// A full pattern, including top-level alternatives `a | b`.
    /// Inside `[...]` the first `|` is the tail separator instead (S7).
    fn pat(&mut self) -> Result<Pat, Error> {
        let line = self.line();
        let first = self.pat_atom()?;
        if !matches!(self.peek(), Tok::Op("|")) {
            return Ok(first);
        }
        let mut branches = vec![first];
        while matches!(self.peek(), Tok::Op("|")) {
            self.bump();
            branches.push(self.pat_atom()?);
        }
        for b in &branches {
            if !matches!(b, Pat::Lit(_) | Pat::Wild) {
                return Err(self
                    .pat_err(
                        "alternatives `|` in v1 allow only literals and `_`",
                        "write `f(0 | 1)` or `f(_)`; bind a name as a separate clause",
                    )
                    .at(line));
            }
        }
        Ok(Pat::Or(branches))
    }

    /// One atomic pattern (no `|` alternatives).
    fn pat_atom(&mut self) -> Result<Pat, Error> {
        let line = self.line();
        match self.peek().clone() {
            Tok::Underscore => {
                self.bump();
                Ok(Pat::Wild)
            }
            Tok::KwTrue => {
                self.bump();
                Ok(Pat::Lit(Val::Bool(true)))
            }
            Tok::KwFalse => {
                self.bump();
                Ok(Pat::Lit(Val::Bool(false)))
            }
            Tok::KwNil => {
                self.bump();
                Ok(Pat::Lit(Val::Nil))
            }
            Tok::Int(i) => {
                self.bump();
                Ok(Pat::Lit(Val::Int(i)))
            }
            Tok::Flt(f) => {
                self.bump();
                Ok(Pat::Lit(Val::Flt(f)))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Pat::Lit(Val::Str(s)))
            }
            Tok::Key(k) => {
                self.bump();
                Ok(Pat::Lit(Val::Key(k)))
            }
            Tok::Name(n) => {
                self.bump();
                if matches!(self.peek(), Tok::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    loop {
                        while matches!(self.peek(), Tok::Comma) {
                            self.bump();
                        }
                        match self.peek() {
                            Tok::RParen => {
                                self.bump();
                                break;
                            }
                            Tok::Eof => {
                                return Err(self
                                    .pat_err("unclosed constructor pattern", "close it with `)`")
                                    .at(line))
                            }
                            _ => args.push(self.pat_atom()?),
                        }
                    }
                    Ok(Pat::Ctor(n, args))
                } else {
                    Ok(Pat::Var(n))
                }
            }
            Tok::LBracket => self.list_pat(),
            Tok::LBrace => self.map_pat(),
            Tok::LParen => {
                self.bump();
                let p = self.pat()?;
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(self
                        .pat_err("unclosed grouped pattern", "close it with `)`")
                        .at(line));
                }
                self.bump();
                Ok(p)
            }
            other => Err(self
                .pat_err(
                    &format!("unexpected {:?} in a pattern", other),
                    "patterns are names, `_`, literals, `[..]` lists or `{..}` maps",
                )
                .at(line)),
        }
    }

    fn list_pat(&mut self) -> Result<Pat, Error> {
        let line = self.line();
        self.bump(); // [
        let mut elems: Vec<Pat> = Vec::new();
        let mut tail: Option<Box<Pat>> = None;
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump();
            }
            match self.peek().clone() {
                Tok::RBracket => {
                    self.bump();
                    break;
                }
                Tok::Eof => {
                    return Err(self
                        .pat_err("unclosed list pattern `[`", "close it with `]`")
                        .at(line))
                }
                Tok::Op("|") => {
                    self.bump();
                    if elems.is_empty() {
                        return Err(self
                            .pat_err("a list tail needs a head before `|`", "write `[x | rest]`")
                            .at(self.line()));
                    }
                    let tline = self.line();
                    let t = match self.peek().clone() {
                        Tok::Name(n) => {
                            self.bump();
                            Pat::Var(n)
                        }
                        Tok::Underscore => {
                            self.bump();
                            Pat::Wild
                        }
                        _ => {
                            return Err(self
                                .pat_err(
                                    "list tail after `|` must be a name or `_`",
                                    "write `[x | rest]` or `[x | _]`",
                                )
                                .at(tline))
                        }
                    };
                    tail = Some(Box::new(t));
                    while matches!(self.peek(), Tok::Comma) {
                        self.bump();
                    }
                    if !matches!(self.peek(), Tok::RBracket) {
                        return Err(self
                            .pat_err(
                                "only the tail may follow `|` in a list pattern",
                                "alternatives belong to the whole slot: `f(0 | 1)`",
                            )
                            .at(self.line()));
                    }
                    self.bump();
                    break;
                }
                _ => {
                    // v1: no `|` alternatives inside list elements
                    let p = self.pat_atom()?;
                    if matches!(self.peek(), Tok::Op("|")) {
                        // the loop head treats it as the tail separator; a
                        // literal there fails the tail-name check with E-PAT
                    }
                    elems.push(p);
                }
            }
        }
        Ok(Pat::List(elems, tail))
    }

    fn map_pat(&mut self) -> Result<Pat, Error> {
        let line = self.line();
        self.bump(); // {
        let mut fields: Vec<Rc<str>> = Vec::new();
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump();
            }
            match self.peek().clone() {
                Tok::RBrace => {
                    self.bump();
                    break;
                }
                Tok::Eof => {
                    return Err(self
                        .pat_err("unclosed map pattern `{`", "close it with `}`")
                        .at(line))
                }
                Tok::Name(n) => {
                    if fields.iter().any(|f| *f == n) {
                        return Err(self
                            .pat_err(
                                &format!("duplicate field `{}` in a map pattern", n),
                                "list each field once",
                            )
                            .at(self.line()));
                    }
                    fields.push(n);
                    self.bump();
                }
                _ => {
                    return Err(self
                        .pat_err(
                            "fields of `{}` are names, not expressions",
                            "write `{x y}`; compare values in a `when` guard",
                        )
                        .at(self.line()))
                }
            }
        }
        Ok(Pat::Map(fields))
    }

    fn params(&mut self) -> Result<(Vec<Rc<str>>, bool), Error> {
        self.name_params()
    }

    fn dot(&mut self) -> Result<(), Error> {
        if matches!(self.peek(), Tok::Dot) {
            self.bump();
            return Ok(());
        }
        let found = format!("{:?}", self.peek());
        Err(Error::new(
            ErrKind::Read,
            format!("clause is not terminated: expected `.`, found {}", found),
        )
        .at(self.line())
        .hint("end every clause with `.`; line breaks and indentation never close anything"))
    }

    // ------------------------------------------------------------ expressions

    fn expr(&mut self) -> Result<Val, Error> {
        self.or_expr()
    }

    /// A pipe is tighter than a comparison (`xs|reduce(add 0) = 20` compares
    /// the piped result) and looser than arithmetic (`a + b|c` pipes `a + b`).
    fn pipe(&mut self) -> Result<Val, Error> {
        let mut left = self.add_expr()?;
        while matches!(self.peek(), Tok::Op("|")) {
            self.bump();
            let saved = self.stage;
            self.stage = true;
            let stage = self.add_expr();
            self.stage = saved;
            left = attach(left, stage?);
        }
        Ok(left)
    }

    fn or_expr(&mut self) -> Result<Val, Error> {
        let mut left = self.and_expr()?;
        while matches!(self.peek(), Tok::KwOr) {
            self.bump();
            let right = self.and_expr()?;
            left = Val::list(vec![Val::sym("or"), left, right]);
        }
        Ok(left)
    }

    fn and_expr(&mut self) -> Result<Val, Error> {
        let mut left = self.cmp_expr()?;
        while matches!(self.peek(), Tok::KwAnd) {
            self.bump();
            let right = self.cmp_expr()?;
            left = Val::list(vec![Val::sym("and"), left, right]);
        }
        Ok(left)
    }

    fn cmp_expr(&mut self) -> Result<Val, Error> {
        let left = self.pipe()?;
        // `x is int` — числовой предикат-домен (W4): разворачивается в
        // `is(x :int)`, чтобы у формы был один рантайм и один тип (builtin `is`).
        if matches!(self.peek(), Tok::Name(n) if &**n == "is") {
            self.bump();
            return match self.peek().clone() {
                Tok::Name(ty) => {
                    self.bump();
                    Ok(Val::list(vec![
                        Val::sym("is"),
                        left,
                        Val::Key(Rc::from(ty.as_ref())),
                    ]))
                }
                other => Err(Error::new(
                    ErrKind::Read,
                    format!("expected a type name after `is`, got {:?}", other),
                )
                .at(self.line())
                .hint("`x is int`, `x is nat` (int >= 0), `x is pos` (int > 0)")),
            };
        }
        let op = match self.peek() {
            Tok::Op(o) if matches!(*o, "=" | "<" | "<=" | ">" | ">=") => Some(*o),
            _ => None,
        };
        if let Some(o) = op {
            self.bump();
            let right = self.pipe()?;
            return Ok(Val::list(vec![Val::sym(o), left, right]));
        }
        Ok(left)
    }

    fn add_expr(&mut self) -> Result<Val, Error> {
        let mut left = self.mul_expr()?;
        loop {
            let op = match self.peek() {
                Tok::Op(o) if matches!(*o, "+" | "-") => *o,
                _ => break,
            };
            self.bump();
            let right = self.mul_expr()?;
            left = Val::list(vec![Val::sym(op), left, right]);
        }
        Ok(left)
    }

    fn mul_expr(&mut self) -> Result<Val, Error> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Tok::Op(o) if matches!(*o, "*" | "/" | "%") => *o,
                _ => break,
            };
            self.bump();
            let right = self.unary()?;
            left = Val::list(vec![Val::sym(op), left, right]);
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Val, Error> {
        match self.peek().clone() {
            Tok::Op("-") => {
                self.bump();
                let v = self.unary()?;
                Ok(Val::list(vec![Val::sym("-"), v]))
            }
            Tok::KwNot => {
                self.bump();
                let v = self.unary()?;
                Ok(Val::list(vec![Val::sym("not"), v]))
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<Val, Error> {
        let line = self.line();
        match self.peek().clone() {
            Tok::Int(i) => {
                self.bump();
                Ok(Val::Int(i))
            }
            Tok::Flt(f) => {
                self.bump();
                Ok(Val::Flt(f))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Val::Str(s))
            }
            Tok::Key(k) => {
                self.bump();
                Ok(Val::Key(k))
            }
            Tok::KwTrue => {
                self.bump();
                Ok(Val::Bool(true))
            }
            Tok::KwFalse => {
                self.bump();
                Ok(Val::Bool(false))
            }
            Tok::KwNil => {
                self.bump();
                Ok(Val::Nil)
            }
            Tok::Underscore => {
                self.bump();
                Ok(Val::sym("_"))
            }
            Tok::Quote => {
                self.bump();
                // `'` reads *data*, not an expression: `'(a b)` and `'f(1 2)`
                // both come back as lists, which is what makes dumps re-readable.
                let inner = self.data()?;
                Ok(Val::list(vec![Val::sym("quote"), inner]))
            }
            Tok::Backslash => {
                self.bump();
                let (params, _variadic) = self.params()?;
                let body = self.expr()?;
                let mut items = Vec::with_capacity(params.len() + 2);
                items.push(Val::sym("lambda"));
                items.push(Val::list(params.into_iter().map(Val::Sym).collect()));
                items.push(body);
                Ok(Val::list(items))
            }
            Tok::LParen => {
                self.bump();
                let e = self.expr()?;
                if !matches!(self.peek(), Tok::RParen) {
                    return Err(Error::new(ErrKind::Read, "unclosed group: expected `)`")
                        .at(line)
                        .hint("groups need `)`; argument lists do not"));
                }
                self.bump();
                Ok(e)
            }
            Tok::Backtick => {
                self.bump();
                let form = self.quasi()?;
                Ok(Val::list(vec![Val::sym("quasiquote"), form]))
            }
            Tok::KwCond => {
                // cond — цепочка ленивых веток: cond c1 then v1 ... else v.
                // Клауза заканчивается `.`, поэтому границы видны без скобок.
                self.bump();
                let mut parts: Vec<Val> = vec![Val::sym("cond")];
                loop {
                    if matches!(self.peek(), Tok::KwElse) {
                        self.bump();
                        parts.push(self.expr()?);
                        break;
                    }
                    if matches!(self.peek(), Tok::Dot | Tok::Eof) {
                        break; // без else: несовпадение даёт nil
                    }
                    let condition = self.expr()?;
                    if !matches!(self.peek(), Tok::KwThen) {
                        return Err(Error::new(ErrKind::Read, "expected `then` in `cond`")
                            .at(line)
                            .hint("cond c1 then v1 c2 then v2 else fallback"));
                    }
                    self.bump();
                    let value = self.expr()?;
                    parts.push(condition);
                    parts.push(value);
                }
                Ok(Val::list(parts))
            }
            Tok::KwIf => {
                self.bump();
                let cond = self.expr()?;
                if !matches!(self.peek(), Tok::KwThen) {
                    return Err(Error::new(ErrKind::Read, "expected `then` after the condition")
                        .at(line)
                        .hint("if cond then value else value"));
                }
                self.bump();
                let a = self.expr()?;
                if !matches!(self.peek(), Tok::KwElse) {
                    return Err(Error::new(ErrKind::Read, "expected `else`")
                        .at(line)
                        .hint("an `if` expression must yield a value in both branches"));
                }
                self.bump();
                let b = self.expr()?;
                Ok(Val::list(vec![Val::sym("if"), cond, a, b]))
            }
            Tok::Name(n) => {
                if &*n == "case" {
                    return self.case_expr(line);
                }
                self.bump();
                let base = if matches!(self.peek(), Tok::LParen) {
                    self.call(n, line)?
                } else {
                    Val::Sym(n)
                };
                self.field_suffix(base)
            }
            other => Err(Error::new(ErrKind::Read, format!("unexpected token {:?}", other))
                .at(line)
                .hint("expected a value: number, string, name, `(group)`, `'data` or `if ... then ... else ...`")),
        }
    }

    /// `p:x` — доступ к полю записи/словаря (значение последним: `get :x p`).
    fn field_suffix(&mut self, base: Val) -> Result<Val, Error> {
        let mut value = base;
        while let Tok::Key(field) = self.peek().clone() {
            self.bump();
            value = Val::list(vec![Val::sym("get"), Val::Key(field), value]);
        }
        Ok(value)
    }

    /// `case v when <pat> then <body> ... [else <body>]` (W3).
    /// Ветки — данные: `[when pat body]` / `[else body]`.
    fn case_expr(&mut self, line: u32) -> Result<Val, Error> {
        self.bump(); // case
        let scrutinee = self.expr()?;
        let mut parts = vec![Val::sym("case"), scrutinee];
        while matches!(self.peek(), Tok::KwWhen) {
            self.bump();
            let pat = self.case_pat()?;
            if !matches!(self.peek(), Tok::KwThen) {
                return Err(
                    Error::new(ErrKind::Read, "expected `then` after the `case` pattern")
                        .at(line)
                        .hint("case v when some(x) then expr when none then expr"),
                );
            }
            self.bump();
            let body = self.expr()?;
            parts.push(Val::list(vec![Val::sym("when"), pat, body]));
        }
        if matches!(self.peek(), Tok::KwElse) {
            self.bump();
            let body = self.expr()?;
            parts.push(Val::list(vec![Val::sym("else"), body]));
        }
        if parts.len() == 2 {
            return Err(Error::new(ErrKind::Read, "`case` has no `when` branches")
                .at(line)
                .hint("case v when some(x) then x when none then 0"));
        }
        Ok(Val::list(parts))
    }

    /// Паттерн ветки `case`: конструктор `some(x)`, нулевой `none`, `_`,
    /// литерал. Глубина вложенности ограничена одним уровнем (W3).
    fn case_pat(&mut self) -> Result<Val, Error> {
        let line = self.line();
        match self.peek().clone() {
            Tok::Underscore => {
                self.bump();
                Ok(Val::sym("_"))
            }
            Tok::Int(i) => {
                self.bump();
                Ok(Val::Int(i))
            }
            Tok::Flt(f) => {
                self.bump();
                Ok(Val::Flt(f))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Val::Str(s))
            }
            Tok::KwTrue => {
                self.bump();
                Ok(Val::Bool(true))
            }
            Tok::KwFalse => {
                self.bump();
                Ok(Val::Bool(false))
            }
            Tok::KwNil => {
                self.bump();
                Ok(Val::Nil)
            }
            Tok::Name(n) => {
                self.bump();
                if matches!(self.peek(), Tok::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    loop {
                        while matches!(self.peek(), Tok::Comma) {
                            self.bump();
                        }
                        match self.peek() {
                            Tok::RParen => {
                                self.bump();
                                break;
                            }
                            Tok::Eof => {
                                return Err(Error::new(
                                    ErrKind::Read,
                                    "unclosed constructor pattern in `case`",
                                )
                                .at(line)
                                .hint("close it with `)`"))
                            }
                            _ => args.push(self.case_pat()?),
                        }
                    }
                    let mut items = Vec::with_capacity(args.len() + 1);
                    items.push(Val::Sym(n));
                    items.extend(args);
                    Ok(Val::list(items))
                } else {
                    Ok(Val::Sym(n))
                }
            }
            other => Err(Error::new(
                ErrKind::Read,
                format!("unexpected {:?} in a `case` pattern", other),
            )
            .at(line)
            .hint("patterns are constructors `some(x)`, `none`, `_`, or literals")),
        }
    }

    /// Квазицитата: как `data()`, но `,expr` превращается в `(unquote expr)`.
    fn quasi(&mut self) -> Result<Val, Error> {
        let line = self.line();
        match self.peek().clone() {
            // Внутри шаблона `if`/`cond` разбираются как в обычном коде,
            // чтобы `,x` можно было ставить и в условие, и в ветку.
            Tok::KwIf => {
                self.bump();
                let cond = self.quasi()?;
                if !matches!(self.peek(), Tok::KwThen) {
                    return Err(
                        Error::new(ErrKind::Read, "expected `then` in a macro template")
                            .at(line)
                            .hint("if cond then a else b"),
                    );
                }
                self.bump();
                let a = self.quasi()?;
                if !matches!(self.peek(), Tok::KwElse) {
                    return Err(
                        Error::new(ErrKind::Read, "expected `else` in a macro template").at(line),
                    );
                }
                self.bump();
                let b = self.quasi()?;
                Ok(Val::list(vec![Val::sym("if"), cond, a, b]))
            }
            Tok::KwCond => {
                self.bump();
                let mut parts: Vec<Val> = vec![Val::sym("cond")];
                loop {
                    if matches!(self.peek(), Tok::KwElse) {
                        self.bump();
                        parts.push(self.quasi()?);
                        break;
                    }
                    if matches!(self.peek(), Tok::Dot | Tok::Eof | Tok::RParen) {
                        break;
                    }
                    let condition = self.quasi()?;
                    if !matches!(self.peek(), Tok::KwThen) {
                        return Err(Error::new(
                            ErrKind::Read,
                            "expected `then` in a macro template",
                        )
                        .at(line));
                    }
                    self.bump();
                    let value = self.quasi()?;
                    parts.push(condition);
                    parts.push(value);
                }
                Ok(Val::list(parts))
            }
            Tok::Comma => {
                self.bump();
                let inner = self.expr()?;
                Ok(Val::list(vec![Val::sym("unquote"), inner]))
            }
            Tok::LParen => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    match self.peek() {
                        Tok::RParen => {
                            self.bump();
                            break;
                        }
                        Tok::Eof => {
                            return Err(Error::new(ErrKind::Read, "unclosed quasiquote list")
                                .at(line)
                                .hint("close it with `)`"))
                        }
                        Tok::KwIf => {
                            self.bump();
                            items.push(Val::sym("if"));
                        }
                        Tok::KwCond => {
                            self.bump();
                            items.push(Val::sym("cond"));
                        }
                        _ => items.push(self.quasi()?),
                    }
                }
                Ok(Val::list(items))
            }
            _ => self.data(),
        }
    }

    /// Data reader for `'…`: accepts literals, symbols, operator tokens and
    /// parenthesised lists, so a printed form parses back to the same value.
    fn data(&mut self) -> Result<Val, Error> {
        let line = self.line();
        match self.peek().clone() {
            Tok::LParen => {
                self.bump();
                let mut items = Vec::new();
                loop {
                    match self.peek() {
                        Tok::RParen => {
                            self.bump();
                            break;
                        }
                        Tok::Eof => {
                            return Err(Error::new(ErrKind::Read, "unclosed data list")
                                .at(line)
                                .hint("close it with `)`"))
                        }
                        Tok::Comma => {
                            self.bump(); // `'(a, b)` — та же пара
                        }
                        Tok::Dot => {
                            return Err(Error::new(ErrKind::Read, "`.` inside quoted data")
                                .at(line)
                                .hint("`'` reads until the matching `)`"))
                        }
                        _ => items.push(self.data()?),
                    }
                }
                Ok(Val::list(items))
            }
            Tok::Quote => {
                self.bump();
                let inner = self.data()?;
                Ok(Val::list(vec![Val::sym("quote"), inner]))
            }
            Tok::Int(i) => {
                self.bump();
                Ok(Val::Int(i))
            }
            Tok::Flt(f) => {
                self.bump();
                Ok(Val::Flt(f))
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Val::Str(s))
            }
            Tok::Key(k) => {
                self.bump();
                Ok(Val::Key(k))
            }
            Tok::KwTrue => {
                self.bump();
                Ok(Val::Bool(true))
            }
            Tok::KwFalse => {
                self.bump();
                Ok(Val::Bool(false))
            }
            Tok::KwNil => {
                self.bump();
                Ok(Val::Nil)
            }
            Tok::Underscore => {
                self.bump();
                Ok(Val::sym("_"))
            }
            Tok::Op(o) => {
                self.bump();
                Ok(Val::sym(o))
            }
            Tok::Ellipsis => {
                self.bump();
                Ok(Val::sym("..."))
            }
            Tok::Name(n) => {
                self.bump();
                // `'fact(21)` is data shaped like a call: (fact 21)
                if matches!(self.peek(), Tok::LParen) {
                    self.bump();
                    let mut items = vec![Val::Sym(n)];
                    loop {
                        match self.peek() {
                            Tok::RParen => {
                                self.bump();
                                break;
                            }
                            Tok::Eof => {
                                return Err(Error::new(ErrKind::Read, "unclosed data list").at(line))
                            }
                            _ => items.push(self.data()?),
                        }
                    }
                    return Ok(Val::list(items));
                }
                Ok(Val::Sym(n))
            }
            other => Err(Error::new(
                ErrKind::Read,
                format!("unexpected token {:?} in quoted data", other),
            )
            .at(line)
            .hint("quoted data is literals, symbols and lists")),
        }
    }

    fn starts_primary(t: &Tok) -> bool {
        matches!(
            t,
            Tok::Int(_)
                | Tok::Flt(_)
                | Tok::Str(_)
                | Tok::Key(_)
                | Tok::Name(_)
                | Tok::Underscore
                | Tok::Quote
                | Tok::Backslash
                | Tok::LParen
                | Tok::KwIf
                | Tok::KwTrue
                | Tok::KwFalse
                | Tok::KwNil
                | Tok::KwNot
        )
    }

    fn call(&mut self, name: Rc<str>, line: u32) -> Result<Val, Error> {
        self.bump(); // `(`
        let known = self.ar.of(&name);
        let variadic = self.ar.variadic.contains(&name);
        let mut args: Vec<Val> = Vec::new();
        if let Some(k) = known {
            if !variadic {
                while args.len() < k {
                    while matches!(self.peek(), Tok::Comma) {
                        self.bump();
                    }
                    match self.peek() {
                        Tok::RParen => {
                            if self.stage {
                                // partial application inside a pipe: the stage
                                // receives the piped value as its last argument
                                self.bump();
                                let mut items = Vec::with_capacity(args.len() + 1);
                                items.push(Val::Sym(name));
                                items.append(&mut args);
                                return Ok(Val::list(items));
                            }
                            return Err(Error::new(
                                ErrKind::Arity,
                                format!("`{}` expects {} argument(s), got {}", name, k, args.len()),
                            )
                            .at(line)
                            .hint("arguments are separated by spaces: f(a b)"));
                        }
                        Tok::Dot | Tok::Eof | Tok::KwThen | Tok::KwElse | Tok::KwWhen => {
                            return Err(Error::new(
                                ErrKind::Arity,
                                format!("`{}` expects {} argument(s), got {}", name, k, args.len()),
                            )
                            .at(line)
                            .hint("arguments are separated by spaces: f(a b)"));
                        }
                        _ => args.push(self.arg()?),
                    }
                }
                if matches!(self.peek(), Tok::RParen) {
                    self.bump();
                } else if Self::starts_primary(self.peek()) {
                    return Err(Error::new(
                        ErrKind::Arity,
                        format!("`{}` expects {} argument(s), got more", name, k),
                    )
                    .at(line)
                    .hint("check the clause head's parameter count"));
                }
                let mut items = Vec::with_capacity(args.len() + 1);
                items.push(Val::Sym(name));
                items.append(&mut args);
                return Ok(Val::list(items));
            }
        }
        // unknown or variadic callee: the parser cannot close it for you
        loop {
            while matches!(self.peek(), Tok::Comma) {
                self.bump(); // вариативный вызов: `f(a, b)` = `f(a b)`
            }
            match self.peek() {
                Tok::RParen => {
                    self.bump();
                    break;
                }
                Tok::Eof => {
                    return Err(Error::new(ErrKind::Read, "unclosed argument list")
                        .at(line)
                        .hint("close it with `)`"))
                }
                Tok::Dot => {
                    return Err(Error::new(
                        ErrKind::Read,
                        format!("`{}`: argument list is not closed", name),
                    )
                    .at(line)
                    .hint("this callee has no declared arity, so the parser needs `)` to know where the arguments end"))
                }
                _ => args.push(self.arg()?),
            }
        }
        let mut items = Vec::with_capacity(args.len() + 1);
        items.push(Val::Sym(name));
        items.append(&mut args);
        Ok(Val::list(items))
    }

    /// One argument. Arguments are *greedy expressions*: `f(a + 1 b)` is two
    /// arguments, `f(a + 1)` is one. This is why `fact(n - 1)` needs no extra
    /// parentheses, while the argument list still closes by arity.
    fn arg(&mut self) -> Result<Val, Error> {
        self.expr()
    }
}

// ---------------------------------------------------------------- pipe sugar

fn contains_sym(v: &Val, name: &str) -> bool {
    match v {
        Val::Sym(s) => &**s == name,
        Val::List(items) => items.iter().any(|it| contains_sym(it, name)),
        _ => false,
    }
}

fn replace_sym(v: &Val, from: &str, to: &str) -> Val {
    match v {
        Val::Sym(s) if &**s == from => Val::sym(to),
        Val::List(items) => Val::list(items.iter().map(|it| replace_sym(it, from, to)).collect()),
        other => other.clone(),
    }
}

fn is_head_name(s: &str) -> bool {
    let first_ok = s
        .chars()
        .next()
        .map(|c| c.is_alphabetic() || c == '_')
        .unwrap_or(false);
    first_ok
        && !matches!(
            s,
            "if" | "then"
                | "else"
                | "when"
                | "and"
                | "or"
                | "not"
                | "true"
                | "false"
                | "nil"
                | "quote"
                | "lambda"
                | "caps"
                | "dbg"
        )
}

fn make_lambda(body: Val) -> Val {
    Val::list(vec![
        Val::sym("lambda"),
        Val::list(vec![Val::sym("__arg")]),
        body,
    ])
}

/// Pipe semantics, two independent rules:
/// * a bare stage is called with the piped value as its **last** argument:
///   `xs|filter(even?)`  ->  `filter(even? xs)`;
/// * `_` inside a stage argument makes that argument a 1-arg lambda:
///   `xs|map(_ * 2)`  ->  `map((lambda (__arg) (* __arg 2)) xs)`.
pub fn attach(value: Val, stage: Val) -> Val {
    if let Val::List(items) = &stage {
        if let Some(Val::Sym(head)) = items.first() {
            if items.len() > 1 && is_head_name(head) {
                let mut v = items.as_ref().clone();
                for arg in v.iter_mut().skip(1) {
                    if contains_sym(arg, "_") {
                        *arg = make_lambda(replace_sym(arg, "_", "__arg"));
                    }
                }
                v.push(value);
                return Val::List(Rc::new(v));
            }
        }
    }
    if contains_sym(&stage, "_") {
        return Val::list(vec![make_lambda(replace_sym(&stage, "_", "__arg")), value]);
    }
    match stage {
        Val::List(items) => {
            let callable = matches!(items.first(), Some(Val::Sym(h)) if is_head_name(h));
            if callable {
                let mut v = (*items).clone();
                v.push(value);
                Val::List(Rc::new(v))
            } else {
                // a lambda (or any non-name head) is applied to the piped value
                Val::list(vec![Val::List(items.clone()), value])
            }
        }
        other => Val::list(vec![other, value]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(src: &str) -> Program {
        parse(src).unwrap_or_else(|e| panic!("parse failed: {}\n{}", src, e))
    }

    fn body_of(src: &str) -> String {
        let p = parse_ok(src);
        match &p.items[0] {
            Item::Clause(c) => c.body.to_string(),
            Item::Binding { body, .. } => body.to_string(),
            Item::Macro { template, .. } => template.to_string(),
            Item::Record { name, .. } => name.to_string(),
            Item::Variant { name, .. } => name.to_string(),
            Item::Contract { name, .. } => name.to_string(),
            Item::Expr(e) => e.to_string(),
            Item::Export { names, .. } => names
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" "),
            Item::Undef { names, .. } => names
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    // ——— brev build: модули в один файл ———

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("brev-bundle-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    #[test]
    fn bundle_inlines_modules_and_drops_loads() {
        let dir = temp_dir("plain");
        std::fs::write(dir.join("lib.brev"), "twice(x) = x * 2.\n").expect("модуль");
        std::fs::write(
            dir.join("main.brev"),
            "load(\"lib.brev\").\nprintln(twice(21)).",
        )
        .expect("главный");
        let entry = dir.join("main.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let bundled = bundle(&entry, &mut loader).expect("сборка");
        assert!(
            bundled.contains("twice(x) = x * 2"),
            "нет функции: {bundled}"
        );
        assert!(
            bundled.contains("println(twice(21))"),
            "нет вызова: {bundled}"
        );
        assert!(!bundled.contains("load("), "остался load: {bundled}");
    }

    #[test]
    fn bundle_survives_a_cycle_and_keeps_every_definition() {
        let dir = temp_dir("cycle");
        std::fs::write(dir.join("a.brev"), "load(\"b.brev\").\nonly_a(x) = x.\n").expect("a");
        std::fs::write(dir.join("b.brev"), "load(\"a.brev\").\nonly_b(x) = x.\n").expect("b");
        let entry = dir.join("a.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let bundled = bundle(&entry, &mut loader).expect("сборка");
        assert!(bundled.contains("only_a"), "потеряли a: {bundled}");
        assert!(bundled.contains("only_b"), "потеряли b: {bundled}");
        assert!(!bundled.contains("load("), "цикл не разорван: {bundled}");
    }

    #[test]
    fn bundle_reports_a_missing_module_by_name() {
        let dir = temp_dir("missing");
        std::fs::write(dir.join("main.brev"), "load(\"nope.brev\").").expect("главный");
        let entry = dir.join("main.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let error = bundle(&entry, &mut loader).expect_err("должна быть ошибка");
        assert!(error.contains("nope.brev"), "сообщение: {error}");
    }

    // ——— brev pack: строгий бандлер W8 ———

    #[test]
    fn pack_inlines_dedupes_and_keeps_dependency_order() {
        let dir = temp_dir("pack-order");
        std::fs::write(
            dir.join("shared.brev"),
            "shared_fn(x) = x + 1.\nshared_const = 10.\n",
        )
        .expect("shared");
        std::fs::write(
            dir.join("a.brev"),
            "load(\"shared.brev\").\na_fn(x) = shared_fn(x).\n",
        )
        .expect("a");
        std::fs::write(
            dir.join("b.brev"),
            "load(\"shared.brev\").\nb_fn(x) = shared_fn(x) * 2.\n",
        )
        .expect("b");
        std::fs::write(
            dir.join("main.brev"),
            "load(\"a.brev\").\nload(\"b.brev\").\nprintln(shared_const).\n",
        )
        .expect("main");
        let entry = dir.join("main.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let packed = pack(&entry, &mut loader).expect("pack");
        assert_eq!(packed.matches("shared_fn(x) =").count(), 1, "{packed}");
        let shared_at = packed.find("shared_const = 10").expect("shared");
        let a_at = packed.find("a_fn(x)").expect("a");
        let b_at = packed.find("b_fn(x)").expect("b");
        assert!(shared_at < a_at && a_at < b_at, "{packed}");
        assert!(packed.contains("println(shared_const)"), "{packed}");
        assert!(!packed.contains("load("), "load left: {packed}");
    }

    #[test]
    fn pack_reports_a_cycle_with_its_chain() {
        let dir = temp_dir("pack-cycle");
        std::fs::write(dir.join("a.brev"), "load(\"b.brev\").\na_fn(x) = x.\n").expect("a");
        std::fs::write(dir.join("b.brev"), "load(\"a.brev\").\nb_fn(x) = x.\n").expect("b");
        let entry = dir.join("a.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let error = pack(&entry, &mut loader).expect_err("cycle must fail");
        assert!(error.contains("cycle in load()"), "error: {error}");
        assert!(error.contains("a.brev ->"), "error: {error}");
        assert!(error.contains("b.brev ->"), "error: {error}");
        assert!(error.contains("a.brev"), "error: {error}");
    }

    #[test]
    fn pack_reports_missing_module_by_name() {
        let dir = temp_dir("pack-missing");
        std::fs::write(dir.join("main.brev"), "load(\"nope.brev\").\n").expect("main");
        let entry = dir.join("main.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let error = pack(&entry, &mut loader).expect_err("missing must fail");
        assert!(error.contains("cannot load module"), "error: {error}");
        assert!(error.contains("nope.brev"), "error: {error}");
    }

    #[test]
    fn pack_rejects_load_without_a_literal_path() {
        let dir = temp_dir("pack-noliteral");
        std::fs::write(dir.join("main.brev"), "p = \"x.brev\".\nload(p).\n").expect("main");
        let entry = dir.join("main.brev");
        let mut loader = |name: &str| std::fs::read_to_string(name).map_err(|e| e.to_string());
        let error = pack(&entry, &mut loader).expect_err("non-literal must fail");
        assert!(error.contains("string literal path"), "error: {error}");

        std::fs::write(dir.join("empty.brev"), "load().\n").expect("empty");
        let entry = dir.join("empty.brev");
        let error = pack(&entry, &mut loader).expect_err("empty load must fail");
        assert!(
            error.contains("`load` expects 1 argument"),
            "error: {error}"
        );
    }

    #[test]
    fn lex_json_lists_token_kinds_and_string_values() {
        let json = lex_json("x = \"a\\n\" # c\n").expect("lex");
        assert!(json.contains("\"kind\":\"name\""), "{json}");
        assert!(json.contains("\"kind\":\"op\""), "{json}");
        assert!(json.contains("\"kind\":\"str\""), "{json}");
        assert!(json.contains("\"value\":\"a\\n\""), "{json}");
        assert!(json.contains("\"line\":1"), "{json}");
    }

    #[test]
    fn ast_dump_prints_the_shared_canonical_sexpr() {
        let src = "fact(n) = 1 when n <= 1.\nx = xs|filter(even?)|map(sq).\nrecord Point(x y).\np = Point(3 4).\n";
        let dump = ast_dump(src).expect("ast");
        assert_eq!(
            dump,
            "(clause fact (n) (<= n 1) 1)\n\
             (bind x (map sq (filter even? xs)))\n\
             (record Point (x y))\n\
             (bind p (Point 3 4))"
        );
        assert!(ast_dump("macro m(x) = `(+ ,x ,x).")
            .expect_err("macro")
            .msg
            .contains("outside AST subset"));
    }

    #[test]
    fn ast_dump_covers_w11_variants_case_contracts_exports() {
        let src = "variant Opt(some(x) none).\n\
                   contract f needs n >= 0 and n is int ensures result >= 1.\n\
                   export f g.\n\
                   undef h.\n\
                   unwrap(v) = case v when some(x) then x when none then 0 else -1.\n\
                   is_some(some(_)) = true.\n";
        let dump = ast_dump(src).expect("ast");
        assert_eq!(
            dump,
            "(variant Opt (some(x) none))\n\
             (contract f (and (>= n 0) (is n :int)) (>= result 1))\n\
             (export f g)\n\
             (undef h)\n\
             (clause unwrap (v) nil (case v (when (some x) x) (when none 0) (else (- 1))))\n\
             (clause is_some (some(_)) nil true)"
        );
        // Contracts with one side absent print `nil` in the missing slot.
        assert_eq!(
            ast_dump("contract h needs x > 0.").expect("contract"),
            "(contract h (> x 0) nil)"
        );
        assert_eq!(
            ast_dump("contract h ensures result > 0.").expect("contract"),
            "(contract h nil (> result 0))"
        );
    }

    // ——— макросы: шаблон и `,подстановка` ———

    #[test]
    fn macro_template_keeps_unquotes() {
        let p = parse_ok("macro unless(c t) = `(if ,c nil ,t).");
        match &p.items[0] {
            Item::Macro {
                name,
                params,
                template,
                ..
            } => {
                assert_eq!(&**name, "unless");
                assert_eq!(params.len(), 2);
                assert_eq!(template.to_string(), "(if unquote(c) nil unquote(t))");
            }
            _ => panic!("ожидался macro"),
        }
    }

    #[test]
    fn macro_body_must_be_a_quasiquote() {
        let err = super::parse("macro bad(x) = x + 1.").expect_err("шаблон без `");
        assert!(err.msg.contains("quasiquote"), "сообщение: {}", err.msg);
    }

    #[test]
    fn commas_are_still_noise_outside_templates() {
        assert_eq!(body_of("x = f(a, b)."), "f(a b)");
        assert_eq!(body_of("x = '(1, 2)."), "(quote (1 2))");
    }

    #[test]
    fn clause_with_guard() {
        let p = parse_ok("fact(n) = 1 when n <= 1.");
        match &p.items[0] {
            Item::Clause(c) => {
                assert_eq!(&*c.name, "fact");
                assert_eq!(c.params.len(), 1);
                assert!(c.guard.is_some());
                assert_eq!(c.body.to_string(), "1");
            }
            _ => panic!("expected a clause"),
        }
    }

    #[test]
    fn argument_list_closes_by_arity() {
        // no closing paren anywhere, two calls, infix between them
        assert_eq!(
            body_of("x = area(2 3) + area(4 5)."),
            "(+ area(2 3) area(4 5))"
        );
    }

    #[test]
    fn optional_closer_is_accepted() {
        assert_eq!(body_of("x = area(2 3) + 1."), "(+ area(2 3) 1)");
    }

    #[test]
    fn nested_calls_without_closers() {
        // f has arity 2, g has arity 1
        let src = "f(a b) = a. g(x) = x. r = f(g(1) 2).";
        let p = parse_ok(src);
        match &p.items[2] {
            Item::Binding { body, .. } => assert_eq!(body.to_string(), "f(g(1) 2)"),
            _ => panic!("expected a binding"),
        }
    }

    #[test]
    fn pipe_appends_value_last() {
        assert_eq!(body_of("r = xs|filter(even?)."), "filter(even? xs)");
        assert_eq!(body_of("r = xs|len."), "len(xs)");
    }

    #[test]
    fn pipe_placeholder_makes_lambda() {
        assert_eq!(
            body_of("r = xs|map(_ * 2)."),
            "map((lambda (__arg) (* __arg 2)) xs)"
        );
    }

    #[test]
    fn if_then_else() {
        assert_eq!(body_of("x = if a > 1 then b else c."), "(if (> a 1) b c)");
    }

    #[test]
    fn missing_dot_is_reported_with_hint() {
        let e = parse("f(x) = x").unwrap_err();
        assert_eq!(e.kind, ErrKind::Read);
        assert!(e.msg.contains("not terminated"), "{}", e.msg);
        assert!(e.hint.unwrap().contains("`.`"));
    }

    #[test]
    fn arity_mismatch_across_clauses_is_rejected_early() {
        let e = parse("f(a) = a.\nf(a b) = b.").unwrap_err();
        assert!(e.msg.contains("same arity"), "{}", e.msg);
    }

    #[test]
    fn wrong_argument_count_is_reported_before_eval() {
        let e = parse("area(w h) = w * h.\nr = area(2).").unwrap_err();
        assert_eq!(e.kind, ErrKind::Arity);
        assert!(e.msg.contains("expects 2 argument(s), got 1"), "{}", e.msg);
    }

    #[test]
    fn unclosed_parameter_list_is_an_error() {
        assert!(parse("f(a b = 1.").is_err());
    }

    #[test]
    fn commas_are_noise_and_comments_are_skipped() {
        let p = parse_ok("# comment\nr = range(0, 3). # tail\n");
        assert_eq!(p.items.len(), 1);
    }

    #[test]
    fn keywords_lex_correctly() {
        let toks = lex("if then else when and or not true false nil :fs").unwrap();
        assert_eq!(toks[0].tok, Tok::KwIf);
        assert_eq!(toks[5].tok, Tok::KwOr);
        assert_eq!(toks[9].tok, Tok::KwNil);
        assert_eq!(toks[10].tok, Tok::Key(Rc::from("fs")));
    }

    #[test]
    fn lexeme_counter_counts_tokens() {
        // fact ( n ) = n * fact ( n - 1 ) .
        assert_eq!(count_lexemes("fact(n) = 1 when n <= 1."), 11);
    }

    #[test]
    fn pattern_heads_parse_into_patterns_and_keep_arity() {
        let p = parse_ok("f(0 [x | r] {a b} _ 0 | 1) = x.");
        match &p.items[0] {
            Item::Clause(c) => {
                assert_eq!(c.pats.len(), 5);
                assert_eq!(c.params.len(), 5);
                assert!(matches!(c.pats[0], Pat::Lit(Val::Int(0))));
                assert!(matches!(&c.pats[1], Pat::List(ps, Some(_)) if ps.len() == 1));
                assert!(matches!(&c.pats[2], Pat::Map(f) if f.len() == 2));
                assert!(matches!(c.pats[3], Pat::Wild));
                assert!(matches!(&c.pats[4], Pat::Or(b) if b.len() == 2));
            }
            _ => panic!("expected a clause"),
        }
        // an alternative chain is ONE slot, not several
        let p = parse_ok("kind(0 | 1 | 2) = \"r\".");
        match &p.items[0] {
            Item::Clause(c) => assert_eq!(c.pats.len(), 1),
            _ => panic!("expected a clause"),
        }
    }

    #[test]
    fn pattern_tail_is_name_or_wildcard_only() {
        for bad in [
            "f([x | 1]) = x.",
            "f([| rest]) = rest.",
            "f([x | rest extra]) = rest.",
            "f({x 0}) = x.",
            "f(0 | y) = y.",
            "f({x x}) = x.",
        ] {
            let e = parse(bad).expect_err(bad);
            assert!(e.msg.contains("E-PAT"), "{}: {}", bad, e.msg);
            assert!(e.kind == ErrKind::Read);
        }
    }

    #[test]
    fn pipe_comparison_takes_the_whole_pipeline() {
        assert_eq!(
            body_of("r = xs|reduce(add 0) = 20."),
            "(= reduce(add 0 xs) 20)"
        );
        assert_eq!(
            body_of("r = 20 = xs|reduce(add 0)."),
            "(= 20 reduce(add 0 xs))"
        );
        assert_eq!(
            body_of("r = (xs|reduce(add 0)) / 2."),
            "(/ reduce(add 0 xs) 2)"
        );
    }
}
