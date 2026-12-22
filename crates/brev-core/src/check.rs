//! Static checker: names, arity, declared effects. Not types — types are M2.
//!
//! Design rule: the checker never blocks execution. It returns diagnostics and
//! the caller (agent or human) decides. Every diagnostic names a fix.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::builtins::{self, Cap};
use crate::error::json_escape_into;
use crate::parse::{load_target, Item, Program};
use crate::value::Val;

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
        self.diags.is_empty()
    }

    pub fn to_json(&self, file: &str) -> String {
        let mut s = String::from("{\"file\":\"");
        json_escape_into(&mut s, file);
        s.push_str("\",\"ok\":");
        s.push_str(if self.is_ok() { "true" } else { "false" });
        s.push_str(",\"defs\":");
        s.push_str(&self.defs.len().to_string());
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
    let mut ck = Checker {
        scopes: vec![module_scope],
        diags: Vec::new(),
        caps: report.caps | loaded.caps,
        missing_caps: Vec::new(),
    };
    for item in &program.items {
        match item {
            Item::Macro { .. } => {
                // шаблон — данные: имена внутри разрешаются в момент раскрытия
            }
            Item::Record { .. } => {}
            Item::Clause(c) => {
                let mut vars = HashMap::new();
                for p in &c.params {
                    vars.insert(p.to_string(), Ar::Variadic);
                }
                if c.variadic && c.params.is_empty() {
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
    report.missing_caps = ck.missing_caps;
    report
}

struct Checker {
    scopes: Vec<HashMap<String, Ar>>,
    diags: Vec<Diag>,
    caps: u32,
    missing_caps: Vec<&'static str>,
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
        assert_eq!(codes("f(x) = 1 when undefined_thing.\n"), vec!["E-UNBOUND"]);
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
}
