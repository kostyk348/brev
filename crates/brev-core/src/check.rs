//! Static checker: names, arity, declared effects. Not types — types are M2.
//!
//! Design rule: the checker never blocks execution. It returns diagnostics and
//! the caller (agent or human) decides. Every diagnostic names a fix.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::builtins::{self, Cap};
use crate::error::json_escape_into;
use crate::parse::{load_target, Item, Pat, Program};
use crate::value::{val_eq, Val};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ar {
    Exact(usize),
    Variadic,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub code: &'static str,
    pub line: Option<u32>,
    pub msg: String,
    pub hint: String,
}

impl Diag {
    /// `{"code":"E-ARITY","line":4,"msg":"...","hint":"..."}`
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"code\":\"");
        s.push_str(self.code);
        s.push_str("\",\"line\":");
        match self.line {
            Some(l) => s.push_str(&l.to_string()),
            None => s.push_str("null"),
        }
        s.push_str(",\"msg\":\"");
        json_escape_into(&mut s, &self.msg);
        s.push_str("\",\"hint\":\"");
        json_escape_into(&mut s, &self.hint);
        s.push_str("\"}");
        s
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub diags: Vec<Diag>,
    pub caps: u32,
    pub defs: Vec<(String, Ar)>,
    /// Capabilities used but not declared — the one thing `check --fix` can add.
    pub missing_caps: Vec<&'static str>,
}

impl Report {
    pub fn is_ok(&self) -> bool {
        // E-DYN — предупреждение (метрика долга), оно не делает check красным.
        !self
            .diags
            .iter()
            .any(|d| d.code.starts_with('E') && d.code != "E-DYN")
    }

    /// Метрика долга strict-линзы: число предупреждений E-DYN.
    pub fn debt(&self) -> usize {
        self.diags.iter().filter(|d| d.code == "E-DYN").count()
    }

    pub fn to_json(&self, file: &str) -> String {
        let mut s = String::from("{\"file\":\"");
        json_escape_into(&mut s, file);
        s.push_str("\",\"ok\":");
        s.push_str(if self.is_ok() { "true" } else { "false" });
        s.push_str(",\"defs\":");
        s.push_str(&self.defs.len().to_string());
        s.push_str(",\"debt\":");
        s.push_str(&self.debt().to_string());
        s.push_str(",\"diags\":[");
        for (i, d) in self.diags.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&d.to_json());
        }
        s.push_str("]}");
        s
    }

    pub fn to_text(&self, file: &str) -> String {
        if self.diags.is_empty() {
            return format!("{}: ok ({} definition(s))", file, self.defs.len());
        }
        let mut out = String::new();
        for d in &self.diags {
            let at = match d.line {
                Some(l) => format!(":{}, ", l),
                None => String::new(),
            };
            out.push_str(&format!(
                "{}{} {} — {}\n  hint: {}\n",
                d.code, at, file, d.msg, d.hint
            ));
        }
        out.push_str(&format!(
            "{}: {} problem(s), {} definition(s)",
            file,
            self.diags.len(),
            self.defs.len()
        ));
        out
    }
}

pub fn check(program: &Program) -> Report {
    check_with_base(program, None)
}

/// Same as [`check`], but `load("…")` targets are also resolved against
/// `base` (the directory of the checked file) when they are not found
/// relative to the current directory — the same order the runtime uses.
pub fn check_with_base(program: &Program, base: Option<&Path>) -> Report {
    let mut report = Report::default();

    // Names from modules reached through top-level `load("…")` are visible to
    // the importer (the runtime loads them before its own items), so they are
    // collected before pass 1. Unreadable/unparsable targets are skipped: the
    // checker never blocks execution and must not invent false positives for
    // paths it cannot resolve the way the runtime would.
    let mut loaded = Modules::default();
    loaded.follow(&program.items, base);

    // Pass 1: module-level declarations and declared capabilities. Forward
    // references are legal, so declarations are collected before walking.
    for item in &program.items {
        match item {
            // Макрос: параметры известны, шаблон не исполняется — проверяем,
            // что имена внутри (`unquote` уходит в шаблон) не выглядят вызовами.
            Item::Macro { name, params, .. } => {
                report
                    .defs
                    .push((name.to_string(), Ar::Exact(params.len())));
            }
            Item::Variant { name, ctors, .. } => {
                for (ctor, params) in ctors {
                    report
                        .defs
                        .push((ctor.to_string(), Ar::Exact(params.len())));
                }
                let _ = name;
            }
            Item::Record { name, fields, .. } => {
                report
                    .defs
                    .push((name.to_string(), Ar::Exact(fields.len())));
            }
            Item::Clause(c) => {
                let ar = if c.variadic {
                    Ar::Variadic
                } else {
                    Ar::Exact(c.params.len())
                };
                report.defs.push((c.name.to_string(), ar));
            }
            Item::Binding { name, .. } => report.defs.push((name.to_string(), Ar::Variadic)),
            Item::Expr(Val::List(items)) => {
                if let Some(Val::Sym(h)) = items.first() {
                    if &**h == "caps" {
                        for a in &items[1..] {
                            match a {
                                Val::Key(k) => match Cap::from_key(k) {
                                    Some(c) => report.caps |= c.bit(),
                                    None => report.diags.push(Diag {
                                        code: "E-CAP",
                                        line: None,
                                        msg: format!("unknown capability `:{}`", k),
                                        hint: "known: :fs :time :rand :env".to_string(),
                                    }),
                                },
                                other => report.diags.push(Diag {
                                    code: "E-TYPE",
                                    line: None,
                                    msg: format!(
                                        "`caps` expects capability keywords, got {}",
                                        other
                                    ),
                                    hint: "caps(:fs :time).".to_string(),
                                }),
                            }
                        }
                    }
                }
            }
            Item::Expr(_) => {}
        }
    }

    let mut module_scope: HashMap<String, Ar> = HashMap::new();
    // Loaded modules first, then the file's own definitions shadow them —
    // the runtime evaluates `load(...)` before the rest of the file.
    for (name, ar) in loaded.defs {
        module_scope.insert(name, ar);
    }
    for (name, ar) in report.defs.iter().cloned() {
        module_scope.insert(name, ar);
    }
    let ctors: HashSet<String> = program
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Variant { ctors, .. } => {
                Some(ctors.iter().map(|(c, _)| c.to_string()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    let mut ck = Checker {
        scopes: vec![module_scope],
        diags: Vec::new(),
        caps: report.caps | loaded.caps,
        missing_caps: Vec::new(),
        ctors,
    };
    for item in &program.items {
        match item {
            Item::Macro { .. } => {
                // шаблон — данные: имена внутри разрешаются в момент раскрытия
            }
            Item::Record { .. } => {}
            Item::Variant { .. } => {}
            Item::Clause(c) => {
                let mut vars = HashMap::new();
                for p in &c.pats {
                    let mut names: Vec<Rc<str>> = Vec::new();
                    p.bindings(&mut names);
                    for n in names {
                        vars.insert(n.to_string(), Ar::Variadic);
                    }
                }
                if c.variadic && c.pats.is_empty() {
                    vars.insert("args".to_string(), Ar::Variadic);
                }
                ck.scopes.push(vars);
                if let Some(g) = &c.guard {
                    ck.walk(g, Some(c.line));
                }
                ck.walk(&c.body, Some(c.line));
                ck.scopes.pop();
            }
            Item::Binding { body, line, .. } => ck.walk(body, Some(*line)),
            Item::Expr(e) => ck.walk(e, None),
        }
    }
    report.diags.extend(ck.diags);
    report.diags.extend(pattern_diags(program, &report.defs));
    report.missing_caps = ck.missing_caps;
    report
}

struct Checker {
    scopes: Vec<HashMap<String, Ar>>,
    diags: Vec<Diag>,
    caps: u32,
    missing_caps: Vec<&'static str>,
    ctors: HashSet<String>,
}

/// Modules reached through top-level `load("…")`. Cycle-safe by canonical
/// path, depth-capped, and merging is idempotent: loading the same module
/// twice (directly or through a cycle) merges its names once.
#[derive(Default)]
struct Modules {
    defs: HashMap<String, Ar>,
    caps: u32,
    seen: HashSet<String>,
}

impl Modules {
    const MAX_DEPTH: usize = 32;

    fn follow(&mut self, items: &[Item], base: Option<&Path>) {
        if self.seen.len() >= Self::MAX_DEPTH {
            return;
        }
        for item in items {
            if let Some(target) = load_target(item) {
                self.load_module(&target, base);
            }
        }
    }

    fn load_module(&mut self, target: &str, base: Option<&Path>) {
        let Some(path) = resolve_target(target, base) else {
            return;
        };
        let key = std::fs::canonicalize(&path)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string_lossy().to_string());
        if !self.seen.insert(key) {
            return; // a cycle or a repeated load — merge once
        }
        let Ok(source) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(program) = crate::parse::parse(&source) else {
            return;
        };
        for item in &program.items {
            match item {
                Item::Clause(c) => {
                    let ar = if c.variadic {
                        Ar::Variadic
                    } else {
                        Ar::Exact(c.params.len())
                    };
                    self.defs.insert(c.name.to_string(), ar);
                }
                Item::Record { name, fields, .. } => {
                    self.defs.insert(name.to_string(), Ar::Exact(fields.len()));
                }
                Item::Variant { ctors, .. } => {
                    for (ctor, params) in ctors {
                        self.defs.insert(ctor.to_string(), Ar::Exact(params.len()));
                    }
                }
                Item::Macro { name, params, .. } => {
                    self.defs.insert(name.to_string(), Ar::Exact(params.len()));
                }
                Item::Binding { name, .. } => {
                    self.defs.insert(name.to_string(), Ar::Variadic);
                }
                Item::Expr(Val::List(items)) => {
                    if let Some(Val::Sym(h)) = items.first() {
                        if &**h == "caps" {
                            for a in &items[1..] {
                                if let Val::Key(k) = a {
                                    if let Some(c) = Cap::from_key(k) {
                                        self.caps |= c.bit();
                                    }
                                }
                            }
                        }
                    }
                }
                Item::Expr(_) => {}
            }
        }
        self.follow(&program.items, base);
    }
}

/// Resolution order as in the runtime: absolute paths as-is, then relative to
/// the current directory, then relative to the file holding the `load`
/// (`base`). `None` when no candidate exists — the caller skips silently.
fn resolve_target(target: &str, base: Option<&Path>) -> Option<PathBuf> {
    let direct = PathBuf::from(target);
    if direct.is_absolute() || direct.exists() {
        return Some(direct);
    }
    let candidate = base?.join(target);
    candidate.exists().then_some(candidate)
}

impl Checker {
    fn resolve(&self, name: &str) -> Option<Ar> {
        for s in self.scopes.iter().rev() {
            if let Some(a) = s.get(name) {
                return Some(*a);
            }
        }
        builtins::def(name).map(|d| match d.arity {
            Some(n) => Ar::Exact(n as usize),
            None => Ar::Variadic,
        })
    }

    fn err(&mut self, code: &'static str, line: Option<u32>, msg: String, hint: String) {
        self.diags.push(Diag {
            code,
            line,
            msg,
            hint,
        });
    }

    fn walk(&mut self, form: &Val, line: Option<u32>) {
        match form {
            Val::Sym(s) => {
                if self.resolve(s).is_none() {
                    self.err(
                        "E-UNBOUND",
                        line,
                        format!("unbound name `{}`", s),
                        format!("define it first: {} = ... .", s),
                    );
                }
            }
            Val::List(items) => {
                if items.is_empty() {
                    return;
                }
                let head = &items[0];
                if let Val::Sym(h) = head {
                    match &**h {
                        "quote" | "caps" => return,
                        "case" => {
                            if let Some(scrut) = items.get(1) {
                                self.walk(scrut, line);
                            }
                            for branch in &items[2..] {
                                let Val::List(parts) = branch else {
                                    continue;
                                };
                                let Some(Val::Sym(kind)) = parts.first() else {
                                    continue;
                                };
                                if &**kind == "when" && parts.len() >= 3 {
                                    let mut vars = HashMap::new();
                                    let mut names = Vec::new();
                                    collect_case_bindings(&parts[1], &self.ctors, &mut names);
                                    for n in names {
                                        vars.insert(n, Ar::Variadic);
                                    }
                                    self.scopes.push(vars);
                                    self.walk(&parts[2], line);
                                    self.scopes.pop();
                                } else if &**kind == "else" {
                                    if let Some(body) = parts.get(1) {
                                        self.walk(body, line);
                                    }
                                }
                            }
                            return;
                        }
                        "lambda" => {
                            let params = items.get(1).and_then(|p| p.as_list()).unwrap_or(&[]);
                            let mut vars = HashMap::new();
                            for p in params {
                                if let Val::Sym(s) = p {
                                    vars.insert(s.to_string(), Ar::Variadic);
                                }
                            }
                            self.scopes.push(vars);
                            if let Some(body) = items.get(2) {
                                self.walk(body, line);
                            }
                            self.scopes.pop();
                            return;
                        }
                        "if" | "and" | "or" | "dbg" | "cond" => {
                            for a in &items[1..] {
                                self.walk(a, line);
                            }
                            return;
                        }
                        _ => {}
                    }
                    match self.resolve(h) {
                        None => {
                            self.err(
                                "E-UNBOUND",
                                line,
                                format!("unknown function `{}`", h),
                                format!("define it first: {}(...) = ... .", h),
                            );
                        }
                        Some(Ar::Exact(n)) => {
                            let got = items.len() - 1;
                            if got != n {
                                self.err(
                                    "E-ARITY",
                                    line,
                                    format!("`{}` expects {} argument(s), got {}", h, n, got),
                                    "check the call site".to_string(),
                                );
                            }
                        }
                        Some(Ar::Variadic) => {}
                    }
                    if let Some(d) = builtins::def(h) {
                        if d.cap != Cap::Pure && (self.caps & d.cap.bit()) == 0 {
                            if !self.missing_caps.contains(&d.cap.key()) {
                                self.missing_caps.push(d.cap.key());
                            }
                            self.err(
                                "E-EFFECT",
                                line,
                                format!(
                                    "`{}` requires capability :{} but the module declares none",
                                    d.name,
                                    d.cap.key()
                                ),
                                format!("add caps(:{}) at the top of the module", d.cap.key()),
                            );
                        }
                    }
                    for a in &items[1..] {
                        self.walk(a, line);
                    }
                } else {
                    for a in items.iter() {
                        self.walk(a, line);
                    }
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- patterns
//
// Level A: pattern usefulness / exhaustiveness (Maranget 2008, no SMT).
// Level B: syntactic guard relations (identical, `not`, inverse comparison),
// open-map downgrade.  Diagnostics never block execution.

#[derive(Clone)]
enum CPat {
    Wild,
    Lit(Val),
    /// Empty list `[]`.
    Nil,
    Cons(Box<CPat>, Box<CPat>),
    Map(Vec<Rc<str>>),
}

fn cp_alts(p: &Pat) -> Vec<CPat> {
    match p {
        Pat::Wild | Pat::Var(_) => vec![CPat::Wild],
        Pat::Lit(v) => vec![CPat::Lit(v.clone())],
        Pat::List(ps, tail) => {
            let mut tail_alts = match tail {
                Some(t) => cp_alts(t),
                None => vec![CPat::Nil],
            };
            for p in ps.iter().rev() {
                let heads = cp_alts(p);
                let mut next = Vec::new();
                for h in &heads {
                    for t in &tail_alts {
                        next.push(CPat::Cons(Box::new(h.clone()), Box::new(t.clone())));
                    }
                }
                tail_alts = next;
            }
            tail_alts
        }
        Pat::Map(fields) => vec![CPat::Map(fields.clone())],
        Pat::Or(bs) => bs.iter().flat_map(cp_alts).collect(),
        Pat::Ctor(_, _) => vec![CPat::Wild],
    }
}

/// Имена, связываемые паттерном `case`: всё, что не конструктор и не `_`.
fn collect_case_bindings(pat: &Val, ctors: &HashSet<String>, out: &mut Vec<String>) {
    match pat {
        Val::Sym(name) => {
            if &**name != "_" && !ctors.contains(&**name) {
                out.push(name.to_string());
            }
        }
        Val::List(items) if !items.is_empty() => {
            for item in &items[1..] {
                collect_case_bindings(item, ctors, out);
            }
        }
        Val::List(_) => {}
        _ => {}
    }
}

fn cp_rows(pats: &[Pat]) -> Vec<Vec<CPat>> {
    let mut acc = vec![Vec::new()];
    for p in pats {
        let alts = cp_alts(p);
        let mut next = Vec::new();
        for pre in &acc {
            for a in &alts {
                let mut r = pre.clone();
                r.push(a.clone());
                next.push(r);
            }
        }
        acc = next;
    }
    acc
}

fn cp_subsumes(a: &CPat, b: &CPat) -> bool {
    match (a, b) {
        (CPat::Wild, _) => true,
        (CPat::Lit(x), CPat::Lit(y)) => val_eq(x, y),
        (CPat::Nil, CPat::Nil) => true,
        (CPat::Cons(h1, t1), CPat::Cons(h2, t2)) => cp_subsumes(h1, h2) && cp_subsumes(t1, t2),
        (CPat::Map(f1), CPat::Map(f2)) => f1.iter().all(|f| f2.contains(f)),
        _ => false,
    }
}

fn cp_row_subsumes(a: &[CPat], b: &[CPat]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| cp_subsumes(x, y))
}

#[derive(Clone)]
enum CK {
    Lit(Val),
    Nil,
    Cons,
}

fn default_value(tail: bool, ks: &[CK]) -> Val {
    if tail {
        let has_nil = ks.iter().any(|k| matches!(k, CK::Nil));
        let has_cons = ks.iter().any(|k| matches!(k, CK::Cons));
        if !has_nil {
            return Val::list(vec![]);
        }
        if !has_cons {
            return Val::list(vec![Val::Int(0)]);
        }
        return Val::Int(0);
    }
    for n in 0..1000i64 {
        let cand = Val::Int(n);
        if !ks
            .iter()
            .any(|k| matches!(k, CK::Lit(v) if val_eq(v, &cand)))
        {
            return cand;
        }
    }
    Val::string("x")
}

/// Usefulness with counterexample synthesis. `None` — the pattern vector is
/// covered by `rows`; `Some(witness)` — an uncovered value exists.
fn cp_useful(pats: &[CPat], hints: &[bool], rows: &[Vec<CPat>]) -> Option<Vec<Val>> {
    if pats.is_empty() {
        if rows.iter().any(|r| r.is_empty()) {
            return None;
        }
        return Some(Vec::new());
    }
    let j = pats
        .iter()
        .position(|p| !matches!(p, CPat::Wild))
        .unwrap_or(0);
    match &pats[j] {
        CPat::Lit(l) => {
            let mut new_pats = pats.to_vec();
            new_pats.remove(j);
            let mut new_hints = hints.to_vec();
            new_hints.remove(j);
            let mut new_rows = Vec::new();
            for r in rows {
                match &r[j] {
                    CPat::Wild => {
                        let mut nr = r.clone();
                        nr.remove(j);
                        new_rows.push(nr);
                    }
                    CPat::Lit(v) if val_eq(v, l) => {
                        let mut nr = r.clone();
                        nr.remove(j);
                        new_rows.push(nr);
                    }
                    _ => {}
                }
            }
            let mut w = cp_useful(&new_pats, &new_hints, &new_rows)?;
            w.insert(j, l.clone());
            Some(w)
        }
        CPat::Nil => {
            let mut new_pats = pats.to_vec();
            new_pats.remove(j);
            let mut new_hints = hints.to_vec();
            new_hints.remove(j);
            let mut new_rows = Vec::new();
            for r in rows {
                if matches!(&r[j], CPat::Wild | CPat::Nil) {
                    let mut nr = r.clone();
                    nr.remove(j);
                    new_rows.push(nr);
                }
            }
            let mut w = cp_useful(&new_pats, &new_hints, &new_rows)?;
            w.insert(j, Val::list(vec![]));
            Some(w)
        }
        CPat::Cons(h, t) => {
            let mut new_pats = pats.to_vec();
            new_pats.remove(j);
            new_pats.insert(j, (**h).clone());
            new_pats.insert(j + 1, (**t).clone());
            let mut new_hints = hints.to_vec();
            new_hints.remove(j);
            new_hints.insert(j, false);
            new_hints.insert(j + 1, true);
            let mut new_rows = Vec::new();
            for r in rows {
                match &r[j] {
                    CPat::Wild => {
                        let mut nr = r.clone();
                        nr.remove(j);
                        nr.insert(j, CPat::Wild);
                        nr.insert(j + 1, CPat::Wild);
                        new_rows.push(nr);
                    }
                    CPat::Cons(ph, pt) => {
                        let mut nr = r.clone();
                        nr.remove(j);
                        nr.insert(j, (**ph).clone());
                        nr.insert(j + 1, (**pt).clone());
                        new_rows.push(nr);
                    }
                    _ => {}
                }
            }
            let w = cp_useful(&new_pats, &new_hints, &new_rows)?;
            let head = w[j].clone();
            let tail = w[j + 1].clone();
            let built = match tail {
                Val::List(items) => {
                    let mut v = vec![head];
                    v.extend(items.iter().cloned());
                    Val::list(v)
                }
                other => Val::list(vec![head, other]),
            };
            let mut out = Vec::with_capacity(w.len() - 1);
            out.extend_from_slice(&w[..j]);
            out.push(built);
            out.extend_from_slice(&w[j + 2..]);
            Some(out)
        }
        CPat::Map(_) => {
            // Not used for map groups (they are analysed conservatively in
            // pattern_diags); report useful with a placeholder.
            Some(vec![Val::string("?"); pats.len()])
        }
        CPat::Wild => {
            let mut ks: Vec<CK> = Vec::new();
            for r in rows {
                match &r[j] {
                    CPat::Lit(v) => {
                        if !ks.iter().any(|k| matches!(k, CK::Lit(w) if val_eq(w, v))) {
                            ks.push(CK::Lit(v.clone()));
                        }
                    }
                    CPat::Nil => {
                        if !ks.iter().any(|k| matches!(k, CK::Nil)) {
                            ks.push(CK::Nil);
                        }
                    }
                    CPat::Cons(_, _) => {
                        if !ks.iter().any(|k| matches!(k, CK::Cons)) {
                            ks.push(CK::Cons);
                        }
                    }
                    _ => {}
                }
            }
            if ks.is_empty() {
                let mut new_pats = pats.to_vec();
                new_pats.remove(j);
                let mut new_hints = hints.to_vec();
                new_hints.remove(j);
                let mut new_rows = Vec::new();
                for r in rows {
                    let mut nr = r.clone();
                    nr.remove(j);
                    new_rows.push(nr);
                }
                let mut out = cp_useful(&new_pats, &new_hints, &new_rows)?;
                out.insert(j, default_value(hints[j], &ks));
                return Some(out);
            }
            for k in &ks {
                let mut new_pats = pats.to_vec();
                new_pats.remove(j);
                let mut new_hints = hints.to_vec();
                new_hints.remove(j);
                let mut new_rows = Vec::new();
                match k {
                    CK::Lit(l) => {
                        for r in rows {
                            match &r[j] {
                                CPat::Wild => {
                                    let mut nr = r.clone();
                                    nr.remove(j);
                                    new_rows.push(nr);
                                }
                                CPat::Lit(v) if val_eq(v, l) => {
                                    let mut nr = r.clone();
                                    nr.remove(j);
                                    new_rows.push(nr);
                                }
                                _ => {}
                            }
                        }
                        if let Some(mut w) = cp_useful(&new_pats, &new_hints, &new_rows) {
                            w.insert(j, l.clone());
                            return Some(w);
                        }
                    }
                    CK::Nil => {
                        new_hints.insert(j, true);
                        for r in rows {
                            if matches!(&r[j], CPat::Wild | CPat::Nil) {
                                let mut nr = r.clone();
                                nr.remove(j);
                                new_rows.push(nr);
                            }
                        }
                        if let Some(mut w) = cp_useful(&new_pats, &new_hints, &new_rows) {
                            w.insert(j, Val::list(vec![]));
                            return Some(w);
                        }
                    }
                    CK::Cons => {
                        new_pats.insert(j, CPat::Wild);
                        new_pats.insert(j + 1, CPat::Wild);
                        new_hints.insert(j, false);
                        new_hints.insert(j + 1, true);
                        for r in rows {
                            match &r[j] {
                                CPat::Wild => {
                                    let mut nr = r.clone();
                                    nr.remove(j);
                                    nr.insert(j, CPat::Wild);
                                    nr.insert(j + 1, CPat::Wild);
                                    new_rows.push(nr);
                                }
                                CPat::Cons(h, t) => {
                                    let mut nr = r.clone();
                                    nr.remove(j);
                                    nr.insert(j, (**h).clone());
                                    nr.insert(j + 1, (**t).clone());
                                    new_rows.push(nr);
                                }
                                _ => {}
                            }
                        }
                        if let Some(w) = cp_useful(&new_pats, &new_hints, &new_rows) {
                            let head = w[j].clone();
                            let tail = w[j + 1].clone();
                            let built = match tail {
                                Val::List(items) => {
                                    let mut v = vec![head];
                                    v.extend(items.iter().cloned());
                                    Val::list(v)
                                }
                                other => Val::list(vec![head, other]),
                            };
                            let mut out = Vec::with_capacity(w.len() - 1);
                            out.extend_from_slice(&w[..j]);
                            out.push(built);
                            out.extend_from_slice(&w[j + 2..]);
                            return Some(out);
                        }
                    }
                }
            }
            // default branch: values matching no constructor in the column
            let mut new_pats = pats.to_vec();
            new_pats.remove(j);
            let mut new_hints = hints.to_vec();
            new_hints.remove(j);
            let mut new_rows = Vec::new();
            for r in rows {
                if matches!(&r[j], CPat::Wild) {
                    let mut nr = r.clone();
                    nr.remove(j);
                    new_rows.push(nr);
                }
            }
            let mut out = cp_useful(&new_pats, &new_hints, &new_rows)?;
            out.insert(j, default_value(hints[j], &ks));
            Some(out)
        }
    }
}

fn pat_has_float(p: &Pat) -> bool {
    match p {
        Pat::Lit(Val::Flt(_)) => true,
        Pat::List(ps, tail) => {
            ps.iter().any(pat_has_float) || tail.as_ref().map(|t| pat_has_float(t)).unwrap_or(false)
        }
        Pat::Or(bs) => bs.iter().any(pat_has_float),
        _ => false,
    }
}

fn pat_uses_map(p: &Pat) -> bool {
    match p {
        Pat::Map(_) => true,
        Pat::List(ps, tail) => {
            ps.iter().any(pat_uses_map) || tail.as_ref().map(|t| pat_uses_map(t)).unwrap_or(false)
        }
        Pat::Or(bs) => bs.iter().any(pat_uses_map),
        _ => false,
    }
}

fn is_not_form(outer: &Val, inner: &Val) -> bool {
    if let Val::List(items) = outer {
        if items.len() == 2 {
            if let Val::Sym(h) = &items[0] {
                if &**h == "not" {
                    return val_eq(&items[1], inner);
                }
            }
        }
    }
    false
}

fn inverse_cmp(a: &Val, b: &Val) -> bool {
    let (Val::List(xs), Val::List(ys)) = (a, b) else {
        return false;
    };
    if xs.len() != 3 || ys.len() != 3 {
        return false;
    }
    let (Val::Sym(op1), Val::Sym(op2)) = (&xs[0], &ys[0]) else {
        return false;
    };
    let inv = match (&**op1, &**op2) {
        ("<", ">=") | (">=", "<") | (">", "<=") | ("<=", ">") => true,
        _ => false,
    };
    inv && val_eq(&xs[1], &ys[1]) && val_eq(&xs[2], &ys[2])
}

fn witness_value_text(v: &Val) -> String {
    match v {
        Val::List(items) => {
            let parts: Vec<String> = items.iter().map(witness_value_text).collect();
            format!("[{}]", parts.join(" "))
        }
        other => other.to_string(),
    }
}

fn witness_text(name: &str, w: &[Val]) -> String {
    let args: Vec<String> = w.iter().map(witness_value_text).collect();
    format!("{}({})", name, args.join(" "))
}

fn pattern_diags(program: &Program, _defs: &[(String, Ar)]) -> Vec<Diag> {
    let mut groups: Vec<(Rc<str>, Vec<&crate::parse::Clause>)> = Vec::new();
    for item in &program.items {
        if let Item::Clause(c) = item {
            match groups.iter_mut().find(|(n, _)| *n == c.name) {
                Some((_, v)) => v.push(c),
                None => groups.push((c.name.clone(), vec![c])),
            }
        }
    }
    let mut out: Vec<Diag> = Vec::new();
    for (name, clauses) in groups {
        for c in &clauses {
            if c.pats.iter().any(pat_has_float) {
                out.push(Diag {
                    code: "W-FLTPAT",
                    line: Some(c.line),
                    msg: format!(
                        "float literal in a pattern of `{}`: equality is exact",
                        name
                    ),
                    hint: "compare floats in a `when` guard with a tolerance, or use ints"
                        .to_string(),
                });
            }
        }
        if clauses.iter().any(|c| c.pats.iter().any(pat_uses_ctor)) {
            // Варианты в головах клауз проверяются выводом типов (сумма +
            // конструкторы); matrix-анализ паттернов знает только литералы,
            // списки и map-паттерны.
            continue;
        }
        let uses_map = clauses.iter().any(|c| c.pats.iter().any(pat_uses_map));
        let all_rows: Vec<Vec<Vec<CPat>>> = clauses.iter().map(|c| cp_rows(&c.pats)).collect();
        let arity = clauses.first().map(|c| c.pats.len()).unwrap_or(0);
        let wildq = vec![CPat::Wild; arity];
        let hints = vec![false; arity];

        // Level A: reachability of each clause.
        for i in 0..clauses.len() {
            let prior: Vec<Vec<CPat>> = (0..i)
                .filter(|j| clauses[*j].guard.is_none())
                .flat_map(|j| all_rows[j].clone())
                .collect();
            let reachable = if uses_map {
                all_rows[i]
                    .iter()
                    .any(|row| !prior.iter().any(|pr| cp_row_subsumes(pr, row)))
            } else {
                all_rows[i].iter().any(|row| {
                    let h = vec![false; row.len()];
                    cp_useful(row, &h, &prior).is_some()
                })
            };
            if !reachable {
                let culprit = (0..i)
                    .filter(|j| clauses[*j].guard.is_none())
                    .find(|j| {
                        all_rows[i]
                            .iter()
                            .all(|row| all_rows[*j].iter().any(|pr| cp_row_subsumes(pr, row)))
                    })
                    .map(|j| (j + 1).to_string())
                    .unwrap_or_else(|| "earlier clauses".to_string());
                out.push(Diag {
                    code: "W-UNREACH",
                    line: Some(clauses[i].line),
                    msg: format!(
                        "clause {} of `{}` can never fire — covered by {}",
                        i + 1,
                        name,
                        culprit
                    ),
                    hint: "delete it or change its pattern".to_string(),
                });
            }
        }

        // Level B: same-pattern guarded pairs.
        let mut guardfall_emitted = false;
        let mut complete_allwild = false;
        for i in 0..clauses.len() {
            let Some(g2) = &clauses[i].guard else {
                continue;
            };
            for j in 0..i {
                if clauses[j].pats != clauses[i].pats {
                    continue;
                }
                let Some(g1) = &clauses[j].guard else {
                    continue; // prior unguarded clause already gives W-UNREACH
                };
                if val_eq(g1, g2) {
                    out.push(Diag {
                        code: "W-DUPGUARD",
                        line: Some(clauses[i].line),
                        msg: format!(
                            "clauses {} and {} of `{}` have identical guards",
                            j + 1,
                            i + 1,
                            name
                        ),
                        hint: "the later clause is unreachable; remove it or change the guard"
                            .to_string(),
                    });
                } else if is_not_form(g2, g1)
                    || is_not_form(g1, g2)
                    || inverse_cmp(g1, g2)
                    || inverse_cmp(g2, g1)
                {
                    let all_wild = all_rows[i]
                        .iter()
                        .any(|r| r.iter().all(|p| matches!(p, CPat::Wild)));
                    if all_wild {
                        complete_allwild = true;
                    }
                } else {
                    let fallback = (i + 1..clauses.len()).any(|k| {
                        clauses[k].guard.is_none()
                            && all_rows[i]
                                .iter()
                                .all(|row| all_rows[k].iter().any(|pr| cp_row_subsumes(pr, row)))
                    });
                    if !fallback && !guardfall_emitted {
                        guardfall_emitted = true;
                        out.push(Diag {
                            code: "W-GUARDFALL",
                            line: Some(clauses[i].line),
                            msg: format!(
                                "guards of clauses {} and {} of `{}` leave a gap: a value matching the pattern with both guards false falls through",
                                j + 1,
                                i + 1,
                                name
                            ),
                            hint: "make the guards inverse (`<` / `>=`) or add an unguarded catch-all clause".to_string(),
                        });
                    }
                }
            }
        }

        // Group-level exhaustiveness.
        if uses_map {
            let catchall = clauses.iter().enumerate().any(|(i, c)| {
                c.guard.is_none()
                    && all_rows[i]
                        .iter()
                        .any(|r| r.iter().all(|p| matches!(p, CPat::Wild)))
            });
            if !catchall && !complete_allwild && !guardfall_emitted {
                out.push(Diag {
                    code: "W-GUARDFALL",
                    line: Some(clauses[0].line),
                    msg: format!(
                        "`{}` matches open maps: patterns do not guarantee a clause for every value",
                        name
                    ),
                    hint: format!("add an unguarded catch-all clause {}(_) = ...", name),
                });
            }
        } else {
            let all_flat: Vec<Vec<CPat>> = all_rows.iter().flatten().cloned().collect();
            if let Some(w) = cp_useful(&wildq, &hints, &all_flat) {
                out.push(Diag {
                    code: "W-NOMATCH",
                    line: Some(clauses[0].line),
                    msg: format!(
                        "some values pass `{}` by, e.g. {}",
                        name,
                        witness_text(&name, &w)
                    ),
                    hint: format!("add a catch-all clause {}(_) = ...", name),
                });
            } else {
                let unguarded: Vec<Vec<CPat>> = clauses
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.guard.is_none())
                    .flat_map(|(i, _)| all_rows[i].iter().cloned())
                    .collect();
                let safe = !unguarded.is_empty() && cp_useful(&wildq, &hints, &unguarded).is_none();
                if !safe && !guardfall_emitted && !complete_allwild {
                    out.push(Diag {
                        code: "W-GUARDFALL",
                        line: Some(clauses[0].line),
                        msg: format!(
                            "patterns of `{}` are covered only behind guards: if every guard is false, the call fails with E-ARITY",
                            name
                        ),
                        hint: format!("add an unguarded catch-all clause {}(_) = ...", name),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn codes(src: &str) -> Vec<&'static str> {
        let p = parse(src).expect("parse");
        check(&p).diags.into_iter().map(|d| d.code).collect()
    }

    #[test]
    fn clean_program_has_no_diagnostics() {
        assert!(codes("f(x) = x * 2.\nf(3).").is_empty());
    }

    #[test]
    fn unbound_name_is_reported() {
        assert_eq!(codes("f(1)."), vec!["E-UNBOUND"]);
    }

    #[test]
    fn arity_mismatch_is_caught_before_eval() {
        // The parser knows arities, so a wrong argument count is a parse error
        // (E-ARITY) and never reaches the checker or the evaluator.
        let e = crate::parse::parse("f(x y) = x + y.\nf(1).").unwrap_err();
        assert_eq!(e.kind, crate::ErrKind::Arity);
    }

    #[test]
    fn undeclared_effect_is_reported() {
        assert_eq!(codes("now()."), vec!["E-EFFECT"]);
        assert!(codes("caps(:time).\nnow().").is_empty());
    }

    #[test]
    fn lambda_params_are_locals() {
        assert!(codes("r = range(0 3)|map(_ * 2).").is_empty());
    }

    #[test]
    fn guards_are_checked_too() {
        // The guard is walked for names; the all-wild guarded clause also
        // earns W-GUARDFALL (if the guard is false there is no fallback).
        let got = codes("f(x) = 1 when undefined_thing.\n");
        assert!(got.contains(&"E-UNBOUND"), "{:?}", got);
        assert!(got.contains(&"W-GUARDFALL"), "{:?}", got);
    }

    #[test]
    fn defs_are_collected_for_forward_refs() {
        let p = parse("a(x) = b(x).\nb(y) = y.").unwrap();
        let r = check(&p);
        assert!(r.is_ok(), "{:?}", r.diags);
        assert_eq!(r.defs.len(), 2);
    }

    // ------------------------------------------------------------ load()s

    /// Unique scratch dir per call so tests never collide (shared /tmp).
    fn scratch(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "brev-check-{}-{}-{}",
            tag,
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn check_follows_load() {
        // Pre-fix this reported E-UNBOUND for `sorted`/`sum`/`mean`/… — the
        // false positives that made `check` useless for modules_demo.brev.
        let dir = scratch("follow");
        std::fs::write(
            dir.join("stats.brev"),
            "sum(xs) = len(xs).\nmean(xs) = sum(xs).\n",
        )
        .unwrap();
        let p = parse("caps(:fs).\nload(\"stats.brev\").\nr = mean(list(1 2 3)).\n").unwrap();
        let r = check_with_base(&p, Some(&dir));
        assert!(r.is_ok(), "{:?}", r.diags);

        // An absolute load path resolves without a base, like `check()` does.
        let abs = format!(
            "caps(:fs).\nload(\"{}\").\nr = sum(list(1)).\n",
            dir.join("stats.brev").display()
        );
        let p = parse(&abs).unwrap();
        assert!(check(&p).is_ok(), "{:?}", check(&p).diags);
    }

    #[test]
    fn own_defs_shadow_loaded_ones() {
        let dir = scratch("shadow");
        std::fs::write(dir.join("m.brev"), "f(x) = x.\n").unwrap();
        let p = parse("caps(:fs).\nload(\"m.brev\").\nf(x y) = x + y.\nf(1 2).\n").unwrap();
        assert!(check_with_base(&p, Some(&dir)).is_ok());
    }

    #[test]
    fn load_cycles_terminate() {
        let dir = scratch("cycle");
        std::fs::write(dir.join("a.brev"), "load(\"b.brev\").\na(x) = x.\n").unwrap();
        std::fs::write(dir.join("b.brev"), "load(\"a.brev\").\nb(x) = a(x).\n").unwrap();
        let p = parse("caps(:fs).\nload(\"a.brev\").\nr = b(1).\n").unwrap();
        let r = check_with_base(&p, Some(&dir));
        assert!(r.is_ok(), "{:?}", r.diags);
    }

    #[test]
    fn repeated_loads_merge_once() {
        let dir = scratch("repeat");
        std::fs::write(dir.join("m.brev"), "f(x) = x.\n").unwrap();
        let p = parse("caps(:fs).\nload(\"m.brev\").\nload(\"m.brev\").\nr = f(1).\n").unwrap();
        let r = check_with_base(&p, Some(&dir));
        assert!(r.is_ok(), "{:?}", r.diags);
    }

    #[test]
    fn missing_load_target_is_skipped_silently() {
        // The checker cannot know how the runtime would resolve a relative
        // path, so an unresolvable load is never a diagnostic.
        let dir = scratch("missing");
        let p = parse("caps(:fs).\nload(\"definitely-not-here.brev\").\nx = 1.\n").unwrap();
        let r = check_with_base(&p, Some(&dir));
        assert!(r.is_ok(), "{:?}", r.diags);
    }

    #[test]
    fn loaded_module_capabilities_are_merged() {
        // A module may declare the caps its users rely on (`caps(:fs)` in the
        // lib); the importing file should not get a false E-EFFECT for them.
        let dir = scratch("caps");
        std::fs::write(dir.join("fs.brev"), "caps(:fs).\nloader(p) = read(p).\n").unwrap();
        let p = parse("load(\"fs.brev\").\nr = read(\"x\").\n").unwrap();
        let r = check_with_base(&p, Some(&dir));
        assert!(r.is_ok(), "{:?}", r.diags);
    }

    // ------------------------------------------------------------ patterns

    #[test]
    fn pattern_bound_names_are_in_scope() {
        let got = codes("area({x y}) = x * y.\nlen2([h | rest]) = h.\n");
        assert!(!got.contains(&"E-UNBOUND"), "{:?}", got);
    }

    #[test]
    fn unreachable_clause_is_reported() {
        let got = codes("f(x) = 1.\nf(0) = 2.\n");
        assert_eq!(got, vec!["W-UNREACH"]);
        let got = codes("f([x | r]) = 1.\nf([a b]) = 2.\n");
        assert!(got.contains(&"W-UNREACH"), "{:?}", got);
    }

    #[test]
    fn non_exhaustive_clauses_warn_with_a_witness() {
        let p = parse("f(0) = 1.\nf(1) = 2.\n").unwrap();
        let r = check(&p);
        assert_eq!(r.diags.len(), 1, "{:?}", r.diags);
        assert_eq!(r.diags[0].code, "W-NOMATCH");
        assert!(r.diags[0].msg.contains("f(2)"), "{}", r.diags[0].msg);

        // a guard-free catch-all is exhaustive: no warning
        let got = codes("f(0) = 1.\nf(x) = x.\n");
        assert!(got.is_empty(), "{:?}", got);
    }

    #[test]
    fn guard_fallthrough_and_duplicate_guards_are_reported() {
        // single all-wild guarded clause: no unguarded fallback
        assert!(codes("f(x) = 1 when x > 0.\n").contains(&"W-GUARDFALL"));
        // gap between two guards with no fallback
        let got = codes("f(x) = 1 when x > 0.\nf(x) = 2 when x < 0.\n");
        assert!(got.contains(&"W-GUARDFALL"), "{:?}", got);
        // inverse comparisons form a complete pair: silent
        let got = codes("f(x) = 1 when x >= 0.\nf(x) = 2 when x < 0.\n");
        assert!(!got.contains(&"W-GUARDFALL"), "{:?}", got);
        assert!(!got.contains(&"W-DUPGUARD"), "{:?}", got);
        // `not g` completes g
        let got = codes("f(x) = 1 when x = 0.\nf(x) = 2 when not (x = 0).\n");
        assert!(got.is_empty(), "{:?}", got);
        // duplicate guard
        let got = codes("f(x) = 1 when x > 0.\nf(x) = 2 when x > 0.\n");
        assert!(got.contains(&"W-DUPGUARD"), "{:?}", got);
        // unguarded fallback means a gap never reaches E-ARITY
        let got = codes("f(x) = 1 when x > 0.\nf(x) = 2.\n");
        assert!(got.is_empty(), "{:?}", got);
    }

    #[test]
    fn open_map_patterns_downgrade_to_guardfall() {
        let got = codes("g({a}) = a.\n");
        assert!(got.contains(&"W-GUARDFALL"), "{:?}", got);
        assert!(!got.contains(&"W-NOMATCH"), "{:?}", got);
        // a catch-all silences it
        let got = codes("g({a}) = a.\ng(_) = nil.\n");
        assert!(got.is_empty(), "{:?}", got);
    }

    #[test]
    fn float_pattern_warns() {
        let got = codes("f(0.5) = 1.\nf(_) = 2.\n");
        assert!(got.contains(&"W-FLTPAT"), "{:?}", got);
    }

    #[test]
    fn malformed_pattern_is_e_pat_on_parse() {
        let e = parse("f([x | 1]) = x.\n").unwrap_err();
        assert!(e.msg.contains("E-PAT"), "{}", e.msg);
        let e = parse("f({x 0}) = x.\n").unwrap_err();
        assert!(e.msg.contains("E-PAT"), "{}", e.msg);
    }
}
fn pat_uses_ctor(p: &Pat) -> bool {
    match p {
        Pat::Ctor(_, _) => true,
        Pat::List(ps, tail) => {
            ps.iter().any(pat_uses_ctor) || tail.as_ref().map(|t| pat_uses_ctor(t)).unwrap_or(false)
        }
        Pat::Or(bs) => bs.iter().any(pat_uses_ctor),
        _ => false,
    }
}
