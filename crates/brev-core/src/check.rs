//! Static checker: names, arity, declared effects. Not types — types are M2.
//!
//! Design rule: the checker never blocks execution. It returns diagnostics and
//! the caller (agent or human) decides. Every diagnostic names a fix.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::builtins::{self, Cap};
use crate::effects::{self, ContractSummary};
use crate::error::json_escape_into;
use crate::parse::{load_target, Item, Pat, Program};
use crate::value::{val_eq, Val};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ar {
    Exact(usize),
    Variadic,
}

/// W4: per-definition profile published by `check` (JSON and text).
#[derive(Debug, Clone)]
pub struct DefInfo {
    pub name: String,
    pub arity: Ar,
    /// Capability keys the function needs (`fs`, `time`, …); `∀` marks an
    /// unknown callee (higher-order parameter, `eval`, unbound name).
    pub effects: Vec<&'static str>,
    pub effect_poly: bool,
    /// May raise (`error(...)`, partial primitives, unknown callee).
    pub exn: bool,
    /// `yes` | `no` | `unknown` — defined on every input of the domain and
    /// terminating.
    pub total: &'static str,
    /// `no` | `maybe` — may diverge (size-change graphs did not prove it).
    pub div: &'static str,
    pub contract: Option<ContractSummary>,
}

impl DefInfo {
    fn plain(name: &str, arity: Ar) -> DefInfo {
        DefInfo {
            name: name.to_string(),
            arity,
            effects: Vec::new(),
            effect_poly: false,
            exn: false,
            total: "yes",
            div: "no",
            contract: None,
        }
    }

    pub fn arity_text(&self) -> String {
        match self.arity {
            Ar::Exact(n) => n.to_string(),
            Ar::Variadic => "variadic".to_string(),
        }
    }

    /// `{"name":"fact","arity":1,"effects":[],"effect-poly":false,"exn":false,
    ///   "total":"yes","div":"no","contract":null}`
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"name\":\"");
        json_escape_into(&mut s, &self.name);
        s.push_str("\",\"arity\":");
        match self.arity {
            Ar::Exact(n) => s.push_str(&n.to_string()),
            Ar::Variadic => s.push_str("\"variadic\""),
        }
        s.push_str(",\"effects\":[");
        for (i, e) in self.effects.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push('"');
            json_escape_into(&mut s, e);
            s.push('"');
        }
        s.push_str("],\"effect-poly\":");
        s.push_str(if self.effect_poly { "true" } else { "false" });
        s.push_str(",\"exn\":");
        s.push_str(if self.exn { "true" } else { "false" });
        s.push_str(",\"total\":\"");
        s.push_str(self.total);
        s.push_str("\",\"div\":\"");
        s.push_str(self.div);
        s.push_str("\",\"contract\":");
        match &self.contract {
            None => s.push_str("null"),
            Some(c) => {
                s.push_str("{\"needs\":");
                push_opt_str(&mut s, c.needs.as_deref());
                s.push_str(",\"ensures\":");
                push_opt_str(&mut s, c.ensures.as_deref());
                s.push_str(",\"ensures-status\":\"");
                s.push_str(c.ensures_status);
                s.push_str("\"}");
            }
        }
        s.push('}');
        s
    }

    pub fn profile_text(&self) -> String {
        let eff = if self.effects.is_empty() {
            "[]".to_string()
        } else {
            format!("[{}]", self.effects.join(" "))
        };
        let mut line = format!(
            "  {}/{}  effects: {}  exn: {}  total: {}  div: {}",
            self.name,
            self.arity_text(),
            eff,
            self.exn,
            self.total,
            self.div
        );
        if let Some(c) = &self.contract {
            line.push_str("  contract:");
            if let Some(n) = &c.needs {
                line.push_str(&format!(" needs `{}`", n));
            }
            if let Some(e) = &c.ensures {
                line.push_str(&format!(" ensures `{}` [{}]", e, c.ensures_status));
            }
        }
        line
    }
}

fn push_opt_str(out: &mut String, v: Option<&str>) {
    match v {
        None => out.push_str("null"),
        Some(s) => {
            out.push('"');
            json_escape_into(out, s);
            out.push('"');
        }
    }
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
    pub defs: Vec<DefInfo>,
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
        s.push_str(",\"n_defs\":");
        s.push_str(&self.defs.len().to_string());
        s.push_str(",\"defs\":[");
        for (i, d) in self.defs.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&d.to_json());
        }
        s.push_str("],\"debt\":");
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
        let mut out = String::new();
        if self.diags.is_empty() {
            out.push_str(&format!(
                "{}: ok ({} definition(s))\n",
                file,
                self.defs.len()
            ));
        } else {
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
                "{}: {} problem(s), {} definition(s)\n",
                file,
                self.diags.len(),
                self.defs.len()
            ));
        }
        for d in &self.defs {
            out.push_str(&d.profile_text());
            out.push('\n');
        }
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
    check_with_opts(program, base, effects::Opts::default())
}

/// W4: `check` with `--totality` / `--contracts`.  Profiles (effects, total,
/// div, contract) are always computed for JSON; the flags add diagnostics.
pub fn check_with_opts(program: &Program, base: Option<&Path>, opts: effects::Opts) -> Report {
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
                    .push(DefInfo::plain(name, Ar::Exact(params.len())));
            }
            Item::Variant { name, ctors, .. } => {
                for (ctor, params) in ctors {
                    report
                        .defs
                        .push(DefInfo::plain(ctor, Ar::Exact(params.len())));
                }
                let _ = name;
            }
            Item::Record { name, fields, .. } => {
                report
                    .defs
                    .push(DefInfo::plain(name, Ar::Exact(fields.len())));
            }
            Item::Contract { .. } => {}
            // W6: export/undef — декларации, видимость разбирается в проходе 2.
            Item::Export { .. } | Item::Undef { .. } => {}
            Item::Clause(c) => {
                let ar = if c.variadic {
                    Ar::Variadic
                } else {
                    Ar::Exact(c.params.len())
                };
                // one profile per definition: later clauses of the same name
                // share it (they are a single function)
                if !report.defs.iter().any(|d| d.name == &*c.name) {
                    report.defs.push(DefInfo::plain(&c.name, ar));
                }
            }
            Item::Binding { name, .. } => report.defs.push(DefInfo::plain(name, Ar::Variadic)),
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
                                        hint: "known: :fs :proc :time :rand :env :net".to_string(),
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
    for d in &report.defs {
        module_scope.insert(d.name.clone(), d.arity);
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
            Item::Contract { .. } => {}
            // W6: `export` объявляет публичный интерфейс — каждое имя обязано
            // существовать в модуле; `undef` убирает имя из видимости для
            // последующих строк (рантайм тоже удаляет его из образа).
            Item::Export { names, line } => {
                for n in names {
                    if !ck.scopes[0].contains_key(&**n) {
                        ck.err(
                            "E-EXPORT",
                            Some(*line),
                            format!("`export` names `{}`, which is not defined here", n),
                            format!("define `{}` or drop it from the export list", n),
                        );
                    }
                }
            }
            Item::Undef { names, .. } => {
                for n in names {
                    ck.scopes[0].remove(&**n);
                    report.defs.retain(|d| d.name != &**n);
                }
            }
        }
    }
    report.diags.extend(ck.diags);
    report.diags.extend(pattern_diags(program));
    report.missing_caps = ck.missing_caps;

    // W4: per-definition profiles (effects, total, div, contract) and the
    // `--totality` / `--contracts` diagnostics.  Profiles are always filled;
    // flags only decide whether new diagnostics are emitted.
    let analysis = effects::analyze(program, &loaded.programs, opts);
    for d in &mut report.defs {
        if let Some(s) = analysis.summaries.get(&d.name) {
            d.effects = s.effects.clone();
            d.effect_poly = s.effect_poly;
            d.exn = s.exn;
            d.total = s.total;
            d.div = s.div;
            if let Some(c) = &s.contract {
                d.contract = Some(ContractSummary {
                    needs: c.needs.clone(),
                    ensures: c.ensures.clone(),
                    ensures_status: c.ensures_status,
                });
            }
        }
    }
    // The semantic guard analysis supersedes the syntactic W-GUARDFALL:
    // where coverage is proven exhaustive the syntactic warning is a false
    // alarm, and under --totality a W-PARTIAL witness takes its place.
    {
        let mut lines: HashSet<u32> = HashSet::new();
        for item in &program.items {
            if let Item::Clause(c) = item {
                let n = c.name.to_string();
                let proven = analysis.exhaustive.iter().any(|x| x == &n);
                let witnessed = opts.totality && analysis.partial.iter().any(|x| x == &n);
                if proven || witnessed {
                    lines.insert(c.line);
                }
            }
        }
        report.diags.retain(|d| {
            !(d.code == "W-GUARDFALL" && d.line.map(|l| lines.contains(&l)).unwrap_or(false))
        });
    }
    report.diags.extend(analysis.diags);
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
    /// Parsed module programs — W4 profiles span loaded modules too.
    programs: Vec<Program>,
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
        // W6 `export`: если модуль объявляет публичный список, импортёр видит
        // только его имена (чекер/LSP); без `export` — все, как раньше.
        let exports: Option<Vec<String>> = {
            let mut list: Vec<String> = Vec::new();
            let mut any = false;
            for item in &program.items {
                if let Item::Export { names, .. } = item {
                    any = true;
                    for n in names {
                        list.push(n.to_string());
                    }
                }
            }
            if any {
                Some(list)
            } else {
                None
            }
        };
        // `undef` в модуле убирает имя из его поверхности (и из образа).
        let mut undefd: Vec<String> = Vec::new();
        for item in &program.items {
            if let Item::Undef { names, .. } = item {
                for n in names {
                    undefd.push(n.to_string());
                }
            }
        }
        let visible = |name: &str| -> bool {
            if undefd.iter().any(|u| u == name) {
                return false;
            }
            match &exports {
                None => true,
                Some(list) => list.iter().any(|e| e == name),
            }
        };
        for item in &program.items {
            match item {
                Item::Clause(c) => {
                    let ar = if c.variadic {
                        Ar::Variadic
                    } else {
                        Ar::Exact(c.params.len())
                    };
                    if visible(&c.name) {
                        self.defs.insert(c.name.to_string(), ar);
                    }
                }
                Item::Record { name, fields, .. } => {
                    if visible(name) {
                        self.defs.insert(name.to_string(), Ar::Exact(fields.len()));
                    }
                }
                Item::Variant { name, ctors, .. } => {
                    for (ctor, params) in ctors {
                        if visible(name) || visible(ctor) {
                            self.defs.insert(ctor.to_string(), Ar::Exact(params.len()));
                        }
                    }
                }
                Item::Macro { name, params, .. } => {
                    if visible(name) {
                        self.defs.insert(name.to_string(), Ar::Exact(params.len()));
                    }
                }
                Item::Binding { name, .. } => {
                    if visible(name) {
                        self.defs.insert(name.to_string(), Ar::Variadic);
                    }
                }
                Item::Contract { .. } | Item::Export { .. } | Item::Undef { .. } => {}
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
        self.programs.push(program);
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

fn pattern_diags(program: &Program) -> Vec<Diag> {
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

    // ------------------------------------------------------------ W4: verification

    fn check_opts(src: &str, totality: bool, contracts: bool) -> Report {
        let p = parse(src).expect("parse");
        check_with_opts(
            &p,
            None,
            effects::Opts {
                totality,
                contracts,
            },
        )
    }

    fn codes_of(r: &Report) -> Vec<&'static str> {
        r.diags.iter().map(|d| d.code).collect()
    }

    fn def<'a>(r: &'a Report, name: &str) -> &'a DefInfo {
        r.defs
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("no def {name}"))
    }

    #[test]
    fn w4_effects_are_a_fixed_point_over_the_call_graph() {
        // a wrapper hides the capability from the caller's source, the profile
        // still reports it: my_read -> read(:fs)
        let src = "caps(:fs).\nmy_read(p) = read(p).\nwrap(p) = my_read(p).\n";
        let r = check_opts(src, false, false);
        assert_eq!(def(&r, "my_read").effects, vec!["fs"]);
        assert!(def(&r, "my_read").exn);
        assert_eq!(def(&r, "wrap").effects, vec!["fs"]);
        assert!(!def(&r, "wrap").effect_poly);

        // higher-order parameter: the effect depends on the callback -> ∀
        let r = check_opts(
            "hof(f xs) = map(f xs).\napply(f xs) = hof(f xs).\n",
            false,
            false,
        );
        assert!(def(&r, "hof").effect_poly);
        assert!(def(&r, "hof").effects.contains(&"∀"));
        assert!(def(&r, "apply").effect_poly);
        // a lambda callback keeps the concrete effect
        let r = check_opts(
            "caps(:time).\nstamp(x) = x.\nwith_time(xs) = map((\\(x) now()) xs).\n",
            false,
            false,
        );
        assert_eq!(def(&r, "with_time").effects, vec!["time"]);
        assert!(!def(&r, "with_time").effect_poly);
    }

    #[test]
    fn w4_json_has_per_def_profiles() {
        let r = check_opts("f(x) = x + 1.\n", false, false);
        let j = r.to_json("f.brev");
        assert!(j.contains("\"defs\":[{\"name\":\"f\""), "{}", j);
        assert!(j.contains("\"arity\":1"), "{}", j);
        assert!(j.contains("\"effects\":[]"), "{}", j);
        assert!(j.contains("\"total\":\"yes\""), "{}", j);
        assert!(j.contains("\"contract\":null"), "{}", j);
        // human-readable check lists the same profile
        assert!(r
            .to_text("f.brev")
            .contains("f/1  effects: []  exn: false  total: yes"));
    }

    #[test]
    fn w4_partial_guards_warn_with_a_witness_only_under_totality() {
        let src = "f(x) = 1 when x > 0.\nf(x) = 2 when x < 0.\n";
        // default check: no new diagnostics
        let plain = check_opts(src, false, false);
        assert!(
            !codes_of(&plain).contains(&"W-PARTIAL"),
            "{:?}",
            plain.diags
        );
        // --totality: zero is the witness (x = 0 matches neither guard)
        let t = check_opts(src, true, false);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "W-PARTIAL")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("f(0)"), "{}", d.msg);
        assert_eq!(def(&t, "f").total, "no");

        // inverse guards cover everything: silent
        let ok = check_opts("g(x) = 1 when x >= 0.\ng(x) = 2 when x < 0.\n", true, false);
        assert!(ok.diags.is_empty(), "{:?}", ok.diags);
        assert_eq!(def(&ok, "g").total, "yes");

        // the contract domain narrows the analysis: needs x >= 0 closes the gap
        let dom = check_opts(
            "contract h needs x >= 0.\nh(x) = 1 when x > 0.\nh(x) = 2 when x = 0.\n",
            true,
            false,
        );
        assert!(!codes_of(&dom).contains(&"W-PARTIAL"), "{:?}", dom.diags);
        assert_eq!(def(&dom, "h").total, "yes");
    }

    #[test]
    fn w4_backward_reachability_finds_the_uncovered_input_of_sum() {
        // dispatch is exhaustive (second clause is unguarded), yet n = -1 never
        // reaches the base clause `n = 0`: backward reachability says so.
        let src = "sum(n) = 0 when n = 0.\nsum(n) = n + sum(n - 1).\n";
        let t = check_opts(src, true, false);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "W-PARTIAL")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("sum(-1)"), "{}", d.msg);
        assert_eq!(def(&t, "sum").total, "no");
        // the domain contract makes it total: needs n >= 0
        let fixed = check_opts(
            "contract sum needs n >= 0.\nsum(n) = 0 when n = 0.\nsum(n) = n + sum(n - 1).\n",
            true,
            false,
        );
        assert!(
            !codes_of(&fixed).contains(&"W-PARTIAL"),
            "{:?}",
            fixed.diags
        );
        assert_eq!(def(&fixed, "sum").total, "yes");
        assert_eq!(def(&fixed, "sum").div, "no");
    }

    #[test]
    fn w4_fact_terminates_and_is_total_but_a_wrong_body_is_unproven() {
        let src = "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\n";
        let t = check_opts(src, true, false);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
        assert_eq!(def(&t, "fact").total, "yes");
        assert_eq!(def(&t, "fact").div, "no");
    }

    #[test]
    fn w4_spin_has_no_decreasing_arc_and_a_witness_path() {
        let src = "spin(n) = spin(n + 1).\n";
        let t = check_opts(src, true, false);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "W-TERM")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("spin(n + 1)"), "{}", d.msg);
        assert_eq!(def(&t, "spin").div, "maybe");
        assert_eq!(def(&t, "spin").total, "unknown");
        // no diagnostics without the flag, profile still honest
        let plain = check_opts(src, false, false);
        assert!(!codes_of(&plain).contains(&"W-TERM"));
        assert_eq!(def(&plain, "spin").div, "maybe");
    }

    #[test]
    fn w4_mutual_recursion_is_closed_by_composition() {
        // decreasing in both directions: proven
        let ok = "even(n) = true when n = 0.\neven(n) = odd(n - 1).\nodd(n) = false when n = 0.\nodd(n) = even(n - 1).\n";
        let t = check_opts(ok, true, false);
        assert!(!codes_of(&t).contains(&"W-TERM"), "{:?}", t.diags);
        assert_eq!(def(&t, "even").div, "no");
        // increasing: the idempotent even -> odd -> even graph has no strict diag
        let bad = "even(n) = true when n = 0.\neven(n) = odd(n + 1).\nodd(n) = false when n = 0.\nodd(n) = even(n + 1).\n";
        let t = check_opts(bad, true, false);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "W-TERM")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("even → odd → even"), "{}", d.msg);
        assert_eq!(def(&t, "even").div, "maybe");
    }

    #[test]
    fn w4_size_change_reads_descents_and_subterms() {
        // slice(x 1 ...) descends on list length
        let src = "size([]) = 0.\nsize([_ | rest]) = 1 + size(rest).\n";
        let t = check_opts(src, true, false);
        assert!(!codes_of(&t).contains(&"W-TERM"), "{:?}", t.diags);
        // a lambda element of reduce is a subterm of the list parameter
        let src = "dup(xs) = reduce((\\(acc x) push(acc dup(x))) list() xs).\n";
        let t = check_opts(src, true, false);
        assert!(!codes_of(&t).contains(&"W-TERM"), "{:?}", t.diags);
        // x / 2 needs a non-negative domain fact from the contract
        let with =
            "contract halve needs n >= 0.\nhalve(n) = 0 when n = 0.\nhalve(n) = halve(n / 2).\n";
        let t = check_opts(with, true, false);
        assert!(!codes_of(&t).contains(&"W-TERM"), "{:?}", t.diags);
        let without = "halve(n) = 0 when n = 0.\nhalve(n) = halve(n / 2).\n";
        let t = check_opts(without, true, false);
        assert!(codes_of(&t).contains(&"W-TERM"), "{:?}", t.diags);
    }

    #[test]
    fn w4_guard_solver_handles_and_or_not() {
        // `and` inside one clause and `or` in the other complement each other
        let ok = "f(x) = 1 when x > 0 and x < 10.\nf(x) = 2 when x >= 10 or x <= 0.\n";
        let t = check_opts(ok, true, false);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
        assert_eq!(def(&t, "f").total, "yes");
        // negation in a guard: the gap is at x = 5
        let bad = "g(x) = 1 when x < 0.\ng(x) = 2 when not (x < 0) and x < 5.\n";
        let t = check_opts(bad, true, false);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "W-PARTIAL")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("g(5)"), "{}", d.msg);
        // two parameters, difference constraint x <= y
        let diff = "h(x y) = 1 when x < y.\nh(x y) = 2 when x >= y.\n";
        let t = check_opts(diff, true, false);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
        // opaque guard (nonlinear / predicate call): no W-PARTIAL, status unknown
        let op = "k(x) = 1 when x * x < 4.\n";
        let t = check_opts(op, true, false);
        assert!(!codes_of(&t).contains(&"W-PARTIAL"), "{:?}", t.diags);
        assert_eq!(def(&t, "k").total, "unknown");
    }

    #[test]
    fn w4_contract_checks_do_not_read_calls_inside_lambdas() {
        // `map(\(x) fact(x) xs)` — x is an element, not the clause parameter:
        // no false E-CONTRACT witness
        let src = "contract fact needs n >= 0.\nfact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\nrun(xs) = map((\\(x) fact(x)) xs).\n";
        let t = check_opts(src, false, true);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
    }

    #[test]
    fn w4_contract_parses_and_formats_idempotently() {
        let src = "contract clamp_low needs n >= 0 and n is int ensures result >= 1.\nclamp_low(n) = 1 when n <= 1.\nclamp_low(n) = n.\n";
        let p = parse(src).expect("parse contract");
        assert!(matches!(p.items[0], Item::Contract { .. }));
        let once = crate::fmt::format_program(&p);
        assert!(once.contains("contract clamp_low needs "), "{}", once);
        assert!(once.contains(" ensures "), "{}", once);
        let p2 = parse(&once).expect("re-parse");
        let twice = crate::fmt::format_program(&p2);
        assert_eq!(once, twice, "fmt is idempotent on contracts");
        // `x is int` folds to the builtin call and round-trips
        let guard = parse("f(x) = 1 when x is int and x is nat.\n").unwrap();
        assert!(crate::fmt::format_program(&guard).contains("x is int and x is nat"));
    }

    #[test]
    fn w4_is_operator_semantics() {
        let src = "f(x) = 1 when x is nat.\nf(x) = 2.\nr = list(f(-1) f(0) f(3) (5 is int) (1.5 is int) (0 is pos) (0 is nat) (1 is pos)).\nr.";
        let p = parse(src).unwrap();
        let mut vm = crate::Vm::new();
        let env: crate::Env = crate::value::Scope::child(None);
        let v = crate::eval::load(&mut vm, &p, &env).expect("load");
        assert_eq!(v.to_string(), "(2 1 1 true false false true true)");
        // the same on the tree-only path
        let mut vm2 = crate::Vm::new();
        vm2.vm_disabled = true;
        let env2: crate::Env = crate::value::Scope::child(None);
        let v2 = crate::eval::load(&mut vm2, &p, &env2).expect("load");
        assert_eq!(v2.to_string(), "(2 1 1 true false false true true)");
    }

    #[test]
    fn w4_contract_needs_are_checked_at_call_sites() {
        let src = "contract nat_add needs a >= 0 and b >= 0.\nnat_add(a b) = a + b.\ngood(n) = nat_add(n 0) when n >= 0.\nmaybe(n) = nat_add(n 0).\n";
        let t = check_opts(src, false, true);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "E-CONTRACT")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("nat_add(-1 0)"), "{}", d.msg);
        assert!(d.msg.contains("n = -1"), "{}", d.msg);
        assert!(
            !t.diags
                .iter()
                .any(|d| d.code == "E-CONTRACT" && d.msg.contains("good")),
            "{:?}",
            t.diags
        );
        // without --contracts nothing new fires
        let plain = check_opts(src, false, false);
        assert!(!codes_of(&plain).contains(&"E-CONTRACT"));
    }

    #[test]
    fn w4_contract_ensures_is_proven_or_reported_failed() {
        let ok = "contract clamp_low needs n >= 0 ensures result >= 1.\nclamp_low(n) = 1 when n <= 1.\nclamp_low(n) = n.\n";
        let t = check_opts(ok, false, true);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
        let c = def(&t, "clamp_low").contract.as_ref().expect("contract");
        assert_eq!(c.ensures_status, "proven");
        assert_eq!(c.needs.as_deref(), Some("n >= 0"));
        assert_eq!(c.ensures.as_deref(), Some("result >= 1"));

        // a body that returns 0 violates result >= 1
        let bad = "contract g needs n >= 0 ensures result >= 1.\ng(n) = 0.\n";
        let t = check_opts(bad, false, true);
        let d = t
            .diags
            .iter()
            .find(|d| d.code == "E-CONTRACT")
            .unwrap_or_else(|| panic!("{:?}", t.diags));
        assert!(d.msg.contains("ensures"), "{}", d.msg);
        assert_eq!(
            def(&t, "g").contract.as_ref().unwrap().ensures_status,
            "failed"
        );

        // a recursive multiplication body is outside the simple wp fragment
        let rec = "contract fact needs n >= 0 ensures result >= 1.\nfact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\n";
        let t = check_opts(rec, false, true);
        assert!(t.diags.is_empty(), "{:?}", t.diags);
        assert_eq!(
            def(&t, "fact").contract.as_ref().unwrap().ensures_status,
            "unproven"
        );
        // nested recursive calls inside a contracted function are proven from needs
        assert!(!t.diags.iter().any(|d| d.code == "E-CONTRACT"));
    }

    #[test]
    fn w4_assert_checks_contracts_at_runtime_but_never_blocks_by_default() {
        let src = "contract clamp_low needs n >= 0 ensures result >= 1.\nclamp_low(n) = 1 when n <= 1.\nclamp_low(n) = n.\nprintln(clamp_low(-1)).\n";
        let p = parse(src).unwrap();
        // default: executes fine (checker never blocks execution)
        for no_vm in [false, true] {
            let mut vm = crate::Vm::new();
            vm.vm_disabled = no_vm;
            let env: crate::Env = crate::value::Scope::child(None);
            assert!(crate::eval::load(&mut vm, &p, &env).is_ok());
        }
        // --assert: needs fails with E-ASSERT on both the tree and the VM path
        for no_vm in [false, true] {
            let mut vm = crate::Vm::new();
            vm.vm_disabled = no_vm;
            vm.assert_mode = 3;
            let env: crate::Env = crate::value::Scope::child(None);
            let err = crate::eval::load(&mut vm, &p, &env).unwrap_err();
            assert_eq!(err.kind, crate::ErrKind::Assert, "{}", err.msg);
            assert!(err.msg.contains("needs"), "{}", err.msg);
        }
        // ensures only: the postcondition holds for clamp_low(-1) = 1
        let mut vm = crate::Vm::new();
        vm.assert_mode = 2;
        let env: crate::Env = crate::value::Scope::child(None);
        assert!(crate::eval::load(&mut vm, &p, &env).is_ok());
    }

    #[test]
    fn w6_export_is_validated_and_restricts_importer_visibility() {
        let r = check(&parse("f() = 1.\nexport f.\n").unwrap());
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        let bad = check(&parse("f() = 1.\nexport g.\n").unwrap());
        let d = bad
            .diags
            .iter()
            .find(|d| d.code == "E-EXPORT")
            .unwrap_or_else(|| panic!("{:?}", bad.diags));
        assert!(d.msg.contains("g"), "{}", d.msg);

        let dir = std::env::temp_dir().join(format!("brev-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        std::fs::write(
            dir.join("lib.brev"),
            "pub(x) = hidden(x).\nhidden(x) = x + 1.\nexport pub.\n",
        )
        .expect("модуль");
        let base = Some(dir.as_path());
        // exported name resolves; non-exported is not visible to the importer
        let p = parse("caps(:fs).\nload(\"lib.brev\").\na = pub(1).\nb = hidden(1).\n").unwrap();
        let r = check_with_base(&p, base);
        let codes: Vec<&str> = r.diags.iter().map(|d| d.code).collect();
        assert!(codes.contains(&"E-UNBOUND"), "{:?}", r.diags);
        assert!(
            r.diags
                .iter()
                .any(|d| d.code == "E-UNBOUND" && d.msg.contains("hidden")),
            "{:?}",
            r.diags
        );
        assert!(
            !r.diags
                .iter()
                .any(|d| d.code == "E-UNBOUND" && d.msg.contains("pub")),
            "{:?}",
            r.diags
        );
        // a module without `export` keeps the old behaviour: all names visible
        std::fs::write(dir.join("plain.brev"), "a(x) = b(x).\nb(x) = x.\n").expect("модуль");
        let p = parse("caps(:fs).\nload(\"plain.brev\").\ny = a(1).\n").unwrap();
        let r = check_with_base(&p, base);
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w6_undef_removes_the_name_from_visibility() {
        let got = codes("f(x) = x.\nundef f.\nf(1).\n");
        assert_eq!(got, vec!["E-UNBOUND"], "{:?}", got);
        // fmt round-trips the new forms idempotently
        let src = "export f g.\nundef x y.\n";
        let once = crate::fmt::format_program(&parse(src).unwrap());
        let twice = crate::fmt::format_program(&parse(&once).unwrap());
        assert_eq!(once, "export f g.\nundef x y.\n");
        assert_eq!(once, twice);
        // bad forms are parse errors, not silent noise
        assert!(parse("export.\n").is_err());
        assert!(parse("undef.\n").is_err());
        assert!(parse("export f f.\n").is_err());
    }

    #[test]
    fn w6_undef_removes_from_the_live_image_on_both_paths() {
        for no_vm in [false, true] {
            let mut vm = crate::Vm::new();
            vm.vm_disabled = no_vm;
            let env: crate::Env = crate::value::Scope::child(None);
            crate::run_source(&mut vm, "f(x) = x + 1.\nx = f(1).\n", &env).unwrap();
            assert_eq!(crate::value::lookup(&env, "x").unwrap().to_string(), "2");
            // undef removes the function but keeps other bindings
            crate::run_source(&mut vm, "undef f.\n", &env).unwrap();
            assert!(crate::value::lookup(&env, "f").is_none());
            assert_eq!(crate::value::lookup(&env, "x").unwrap().to_string(), "2");
            let err = crate::run_source(&mut vm, "f(1).\n", &env).unwrap_err();
            assert_eq!(err.kind, crate::ErrKind::Unbound, "{}", err.msg);
            // redefining after undef works again
            assert_eq!(
                crate::run_source(&mut vm, "f(x) = x * 10.\nf(2).\n", &env)
                    .unwrap()
                    .to_string(),
                "20"
            );
            // undef of a binding and of a macro
            crate::run_source(
                &mut vm,
                "undef x.\nmacro unless(c t) = `(if ,c nil ,t).\n",
                &env,
            )
            .unwrap();
            assert!(crate::value::lookup(&env, "x").is_none());
            crate::run_source(&mut vm, "undef unless.\n", &env).unwrap();
            assert!(vm.macros.is_empty());
            assert!(crate::run_source(
                &mut vm,
                "macro unless(c t) = `(if ,c nil ,t).\nunless(false 7).\n",
                &env
            )
            .is_ok());
        }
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
