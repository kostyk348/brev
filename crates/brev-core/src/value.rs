//! Values and the live image (environment chain).
//!
//! Everything is `Rc`-shared and immutable except `Scope::vars`, which is the
//! mutable cell that makes hot reload possible: defining `f` overwrites the
//! cell, and the next call resolves `f` again — Erlang-style, not frame-pinned.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::parse::Pat;

pub type Env = Rc<RefCell<Scope>>;

#[derive(Default)]
pub struct Scope {
    pub vars: HashMap<Rc<str>, Val>,
    pub parent: Option<Env>,
}

impl Scope {
    pub fn child(parent: Option<Env>) -> Env {
        Rc::new(RefCell::new(Scope {
            vars: HashMap::new(),
            parent,
        }))
    }
}

/// Look a name up the scope chain. Borrows are released before recursing so a
/// closure body may mutate the very scope it reads from (no RefCell deadlock).
pub fn lookup(env: &Env, name: &str) -> Option<Val> {
    let mut cur = Some(env.clone());
    while let Some(e) = cur {
        let next = {
            let b = e.borrow();
            if let Some(v) = b.vars.get(name) {
                return Some(v.clone());
            }
            b.parent.clone()
        };
        cur = next;
    }
    None
}

pub fn define(env: &Env, name: &str, v: Val) {
    env.borrow_mut().vars.insert(Rc::from(name), v);
}

pub fn define_rc(env: &Env, name: Rc<str>, v: Val) {
    env.borrow_mut().vars.insert(name, v);
}

/// One clause of a function. Clauses sharing a name and arity are tried
/// top-down; the first whose guard is true wins. That replaces the
/// `if / else if / else` ladder — each branch is its own patchable line.
pub struct FnClause {
    /// Slot names (one per pattern), kept for arity and legacy consumers.
    pub params: Vec<Rc<str>>,
    /// Head patterns; same length as `params`.
    pub pats: Vec<Pat>,
    pub variadic: bool,
    pub guard: Option<Val>,
    pub body: Val,
    /// Тело, скомпилированное в байткод. `None` — форма требует интерпретатора
    /// (лямбды, эффекты, макросы), и вызов идёт по дереву, как раньше.
    pub code: Option<std::rc::Rc<Vec<crate::bytecode::Instr>>>,
}

pub struct Closure {
    pub name: Rc<str>,
    pub clauses: Vec<FnClause>,
    pub env: Env,
    /// Решающее дерево клауз (Маранже, docs/RESEARCH-patterns.md §3).
    pub tree: Option<Rc<crate::eval::Tree>>,
}

impl Closure {
    pub fn arity(&self) -> usize {
        self.clauses.first().map(|c| c.pats.len()).unwrap_or(0)
    }
    pub fn variadic(&self) -> bool {
        self.clauses.first().map(|c| c.variadic).unwrap_or(false)
    }
}

#[derive(Clone)]
pub enum Val {
    Nil,
    Bool(bool),
    Int(i64),
    Flt(f64),
    Str(Rc<str>),
    Sym(Rc<str>),
    Key(Rc<str>),
    List(Rc<Vec<Val>>),
    /// Insertion-ordered key/value pairs. A vector, not a hash map, because
    /// determinism is a language guarantee: iteration order must never depend
    /// on a hasher. Lookup is O(n) — fine for glue scripts, named as a cost.
    Map(Rc<Vec<(Val, Val)>>),
    Fn(Rc<Closure>),
    /// Index into [`crate::builtins::BUILTINS`]; keeps `Val` 24 bytes wide.
    Builtin(usize),
}

impl Val {
    pub fn sym(s: &str) -> Val {
        Val::Sym(Rc::from(s))
    }
    pub fn key(s: &str) -> Val {
        Val::Key(Rc::from(s))
    }
    pub fn string(s: impl Into<String>) -> Val {
        Val::Str(Rc::from(s.into()))
    }
    pub fn list(items: Vec<Val>) -> Val {
        Val::List(Rc::new(items))
    }
    pub fn map(pairs: Vec<(Val, Val)>) -> Val {
        Val::Map(Rc::new(pairs))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Val::Nil => "nil",
            Val::Bool(_) => "bool",
            Val::Int(_) => "int",
            Val::Flt(_) => "float",
            Val::Str(_) => "str",
            Val::Sym(_) => "sym",
            Val::Key(_) => "key",
            Val::List(_) => "list",
            Val::Map(_) => "map",
            Val::Fn(_) | Val::Builtin(_) => "fn",
        }
    }

    /// Only `nil` and `false` are falsy — no empty-list surprises.
    pub fn truthy(&self) -> bool {
        !matches!(self, Val::Nil | Val::Bool(false))
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Int(i) => Some(*i as f64),
            Val::Flt(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Val]> {
        match self {
            Val::List(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(Val, Val)]> {
        match self {
            Val::Map(v) => Some(v),
            _ => None,
        }
    }

    /// `str`-style rendering: text without quotes, everything else as printed.
    pub fn render(&self) -> String {
        match self {
            Val::Str(s) => s.to_string(),
            other => other.to_string(),
        }
    }
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Nil => f.write_str("nil"),
            Val::Bool(true) => f.write_str("true"),
            Val::Bool(false) => f.write_str("false"),
            Val::Int(i) => write!(f, "{}", i),
            Val::Flt(x) => {
                if x.fract() == 0.0 && x.is_finite() {
                    write!(f, "{:.1}", x)
                } else {
                    write!(f, "{}", x)
                }
            }
            Val::Str(s) => {
                f.write_str("\"")?;
                for c in s.chars() {
                    match c {
                        '"' => f.write_str("\\\"")?,
                        '\\' => f.write_str("\\\\")?,
                        '\n' => f.write_str("\\n")?,
                        '\t' => f.write_str("\\t")?,
                        '\r' => f.write_str("\\r")?,
                        c => write!(f, "{}", c)?,
                    }
                }
                f.write_str("\"")
            }
            Val::Sym(s) => f.write_str(s),
            Val::Key(s) => write!(f, ":{}", s),
            // Data form: a call prints as `name(a b)`, a bare list as `(a b)`.
            // Operators and reserved words keep the paren form so the dump stays
            // re-readable by the clause parser.
            Val::List(items) => {
                if let Some(Val::Sym(head)) = items.first() {
                    if items.len() > 1 && is_call_head(head) {
                        write!(f, "{}(", head)?;
                        for (i, it) in items[1..].iter().enumerate() {
                            if i > 0 {
                                f.write_str(" ")?;
                            }
                            write!(f, "{}", it)?;
                        }
                        return f.write_str(")");
                    }
                }
                f.write_str("(")?;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{}", it)?;
                }
                f.write_str(")")
            }
            Val::Map(pairs) => {
                // Re-readable: `dict("a" 1)` is exactly how the constructor is called.
                f.write_str("dict(")?;
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{} {}", k, v)?;
                }
                f.write_str(")")
            }
            Val::Fn(c) => write!(f, "#<fn {}>", c.name),
            Val::Builtin(i) => match crate::builtins::BUILTINS.get(*i) {
                Some(d) => write!(f, "#<builtin {}>", d.name),
                None => f.write_str("#<builtin ?>"),
            },
        }
    }
}

fn is_call_head(s: &str) -> bool {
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

impl fmt::Debug for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self)
    }
}

/// Structural equality with numeric coercion (`1` = `1.0`), because an agent
/// that mixes ints and floats should not get a silent `false`.
pub fn val_eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Int(x), Val::Int(y)) => x == y,
        (Val::Int(_), Val::Flt(_)) | (Val::Flt(_), Val::Int(_)) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
        (Val::Flt(x), Val::Flt(y)) => x == y,
        (Val::Nil, Val::Nil) => true,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Sym(x), Val::Sym(y)) => x == y,
        (Val::Key(x), Val::Key(y)) => x == y,
        (Val::List(x), Val::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| val_eq(p, q))
        }
        // Maps compare by content, not by insertion order.
        (Val::Map(x), Val::Map(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, v)| {
                    y.iter()
                        .find(|(k2, _)| val_eq(k, k2))
                        .map(|(_, v2)| val_eq(v, v2))
                        .unwrap_or(false)
                })
        }
        (Val::Fn(x), Val::Fn(y)) => Rc::ptr_eq(x, y),
        (Val::Builtin(x), Val::Builtin(y)) => x == y,
        _ => false,
    }
}
