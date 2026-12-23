//! W4: verification orchestrator — per-function effect profiles (fixed point
//! over the call graph), termination via size-change graphs, guard
//! exhaustiveness with witnesses, and contract checks.
//!
//! Rule of the house: the checker never blocks execution.  Profiles and
//! diagnostics are published, diagnostics only under `--totality` /
//! `--contracts`; the runtime is untouched unless `--assert` is passed.

use std::collections::{HashMap, HashSet};

use crate::builtins::{self, Cap};
use crate::check::{Ar, Diag};
use crate::fmt::render_expr;
use crate::parse::{Clause, Item, Pat, Program};
use crate::value::Val;
use crate::{sct, verify};

/// Builtins that can raise at runtime with arguments of the right type.
/// (Type-error paths of pure primitives are the strict lens's business.)
fn exn_builtin(name: &str) -> bool {
    matches!(
        name,
        "error"
            | "nth"
            | "slice"
            | "int"
            | "float"
            | "read"
            | "write"
            | "load"
            | "ls"
            | "glob"
            | "mkdir"
            | "exec"
            | "json_parse"
            | "env"
            | "eval"
            | "net_connect"
            | "tcp_send"
            | "tcp_recv"
            | "tcp_close"
            | "find"
            | "find_all"
            | "matches?"
            | "replace"
            | "/"
            | "%"
            | "div"
            | "mod"
            | "range"
    )
}

fn hof_builtin(name: &str) -> bool {
    matches!(name, "map" | "filter" | "reduce" | "attempt" | "try")
}

#[derive(Default)]
struct Direct {
    caps: u32,
    poly: bool,
    exn: bool,
    edges: HashSet<String>,
}

struct EffWalk<'a> {
    dir: &'a mut Direct,
    fn_names: &'a HashSet<String>,
    ctors: &'a HashSet<String>,
}

fn pattern_bindings(pat: &Val, ctors: &HashSet<String>, out: &mut Vec<String>) {
    match pat {
        Val::Sym(n) => {
            if &**n != "_" && !ctors.contains(&**n) {
                out.push(n.to_string());
            }
        }
        Val::List(items) if !items.is_empty() => {
            for it in &items[1..] {
                pattern_bindings(it, ctors, out);
            }
        }
        _ => {}
    }
}

impl<'a> EffWalk<'a> {
    fn fn_arg(&mut self, a: &Val, scope: &HashSet<String>) {
        match a {
            Val::List(items) => {
                // a lambda body is walked as part of this function; any other
                // expression as a callback value is unknown
                let is_lambda = matches!(items.first(), Some(Val::Sym(h)) if &**h == "lambda");
                if !is_lambda {
                    self.dir.poly = true;
                }
            }
            Val::Sym(n) => {
                if scope.contains(&**n) {
                    self.dir.poly = true;
                } else if let Some(def) = builtins::def(n) {
                    self.dir.caps |= def.cap.bit();
                    if exn_builtin(n) {
                        self.dir.exn = true;
                    }
                } else if self.fn_names.contains(&**n) {
                    self.dir.edges.insert(n.to_string());
                } else {
                    self.dir.poly = true;
                }
            }
            _ => self.dir.poly = true,
        }
    }

    fn walk(&mut self, v: &Val, scope: &HashSet<String>) {
        match v {
            Val::List(items) if !items.is_empty() => {
                if let Val::Sym(h) = &items[0] {
                    match &**h {
                        "quote" | "caps" | "quasiquote" | "unquote" => return,
                        "lambda" => {
                            let mut s = scope.clone();
                            if let Some(Val::List(ps)) = items.get(1) {
                                for p in ps.iter() {
                                    if let Val::Sym(n) = p {
                                        s.insert(n.to_string());
                                    }
                                }
                            }
                            if let Some(b) = items.get(2) {
                                self.walk(b, &s);
                            }
                            return;
                        }
                        "case" => {
                            if let Some(s) = items.get(1) {
                                self.walk(s, scope);
                            }
                            for br in &items[2..] {
                                let Val::List(parts) = br else { continue };
                                let Some(Val::Sym(kind)) = parts.first() else {
                                    continue;
                                };
                                if &**kind == "when" && parts.len() >= 3 {
                                    let mut names = Vec::new();
                                    pattern_bindings(&parts[1], self.ctors, &mut names);
                                    let mut s = scope.clone();
                                    s.extend(names);
                                    self.walk(&parts[2], &s);
                                } else if &**kind == "else" {
                                    if let Some(b) = parts.get(1) {
                                        self.walk(b, scope);
                                    }
                                }
                            }
                            return;
                        }
                        "if" | "and" | "or" | "not" | "cond" | "dbg" => {
                            for a in &items[1..] {
                                self.walk(a, scope);
                            }
                            return;
                        }
                        _ => {}
                    }
                    // a call: head resolution
                    if scope.contains(&**h) {
                        self.dir.poly = true;
                    } else if let Some(def) = builtins::def(h) {
                        self.dir.caps |= def.cap.bit();
                        if exn_builtin(h) {
                            self.dir.exn = true;
                        }
                        if hof_builtin(h) {
                            let slots: &[usize] = match &**h {
                                "map" | "filter" | "reduce" | "attempt" => &[0],
                                "try" => &[0, 1],
                                _ => &[],
                            };
                            for &k in slots {
                                if let Some(a) = items.get(k + 1) {
                                    self.fn_arg(a, scope);
                                }
                            }
                        }
                        if &**h == "eval" {
                            self.dir.poly = true;
                            self.dir.exn = true;
                        }
                    } else if self.fn_names.contains(&**h) {
                        self.dir.edges.insert(h.to_string());
                    } else if self.ctors.contains(&**h) {
                        // constructor: pure data
                    } else {
                        self.dir.poly = true;
                    }
                    for a in &items[1..] {
                        self.walk(a, scope);
                    }
                } else {
                    for a in items.iter() {
                        self.walk(a, scope);
                    }
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContractSummary {
    pub needs: Option<String>,
    pub ensures: Option<String>,
    pub ensures_status: &'static str,
}

pub struct DefSummary {
    pub name: String,
    pub arity: Ar,
    pub effects: Vec<&'static str>,
    pub effect_poly: bool,
    pub exn: bool,
    pub total: &'static str,
    pub div: &'static str,
    pub contract: Option<ContractSummary>,
}

#[derive(Clone, Copy, Default)]
pub struct Opts {
    pub totality: bool,
    pub contracts: bool,
}

pub struct Analysis {
    /// Per-definition profiles, keyed by name.
    pub summaries: HashMap<String, DefSummary>,
    /// `--totality` / `--contracts` diagnostics.
    pub diags: Vec<Diag>,
    /// Functions for which a W-PARTIAL witness was found (used by the checker
    /// to drop the generic W-GUARDFALL on the same function).
    pub partial: Vec<String>,
    /// Functions whose guards were proven exhaustive — the syntactic
    /// W-GUARDFALL would be a false alarm there.
    pub exhaustive: Vec<String>,
}

fn witness_call(name: &str, w: &[i64]) -> String {
    let parts: Vec<String> = w.iter().map(|v| v.to_string()).collect();
    format!("{}({})", name, parts.join(" "))
}

/// Functions of the programs (source order, first clause per name).  When a
/// later program redefines a name (the main file shadows a loaded module), the
/// later definition replaces the earlier one instead of merging clauses.
fn group_clauses<'a>(programs: &[&'a Program]) -> (Vec<String>, HashMap<String, Vec<&'a Clause>>) {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Vec<&'a Clause>> = HashMap::new();
    // `programs[0]` is the main file; iterate in reverse so it wins on clashes
    for p in programs.iter().rev() {
        let mut local_order: Vec<String> = Vec::new();
        let mut local: HashMap<String, Vec<&'a Clause>> = HashMap::new();
        for item in &p.items {
            if let Item::Clause(c) = item {
                let n = c.name.to_string();
                if !local.contains_key(&n) {
                    local_order.push(n.clone());
                }
                local.entry(n).or_default().push(c);
            }
        }
        for n in local_order {
            if !map.contains_key(&n) {
                order.push(n.clone());
            }
            map.insert(n.clone(), local.remove(&n).unwrap());
        }
    }
    (order, map)
}

/// Orchestrate the whole verification pass over the program and any modules it
/// loads.  `loaded` is analysis-only: its defs feed the call graph and the
/// fixed point, but summaries and diagnostics are reported for `program`.
pub fn analyze(program: &Program, loaded: &[Program], opts: Opts) -> Analysis {
    let mut all: Vec<&Program> = vec![program];
    all.extend(loaded.iter());
    let (order, groups) = group_clauses(&all);
    let fn_names: HashSet<String> = order.iter().cloned().collect();

    // constructors (variant ctors and record names) are pure data builders
    let mut ctors: HashSet<String> = HashSet::new();
    for p in &all {
        for item in &p.items {
            match item {
                Item::Variant {
                    name, ctors: cs, ..
                } => {
                    ctors.insert(name.to_string());
                    for (c, _) in cs {
                        ctors.insert(c.to_string());
                    }
                }
                Item::Record { name, .. } => {
                    ctors.insert(name.to_string());
                }
                _ => {}
            }
        }
    }

    // ---- direct effects
    let mut direct: HashMap<String, Direct> = HashMap::new();
    for name in &order {
        let mut d = Direct::default();
        for c in &groups[name] {
            let mut scope: HashSet<String> = HashSet::new();
            for p in &c.pats {
                let mut names = Vec::new();
                p.bindings(&mut names);
                scope.extend(names.into_iter().map(|n| n.to_string()));
            }
            if c.variadic && c.pats.is_empty() {
                scope.insert("args".to_string());
            }
            let mut w = EffWalk {
                dir: &mut d,
                fn_names: &fn_names,
                ctors: &ctors,
            };
            if let Some(g) = &c.guard {
                w.walk(g, &scope);
            }
            w.walk(&c.body, &scope);
        }
        direct.insert(name.clone(), d);
    }

    // ---- fixed point over the call graph (caps, ∀, exn)
    let mut caps: HashMap<String, u32> = HashMap::new();
    let mut poly: HashMap<String, bool> = HashMap::new();
    let mut exn: HashMap<String, bool> = HashMap::new();
    for name in &order {
        let d = &direct[name];
        caps.insert(name.clone(), d.caps);
        poly.insert(name.clone(), d.poly);
        exn.insert(name.clone(), d.exn || d.poly);
    }
    for _ in 0..(order.len() + 2) {
        let mut changed = false;
        for name in &order {
            let d = &direct[name];
            let (mut c, mut po, mut ex) = (d.caps, d.poly, d.exn || d.poly);
            for g in &d.edges {
                if let Some(gc) = caps.get(g) {
                    c |= *gc;
                }
                if poly.get(g).copied().unwrap_or(false) {
                    po = true;
                }
                if exn.get(g).copied().unwrap_or(false) {
                    ex = true;
                }
            }
            if caps[name] != c {
                caps.insert(name.clone(), c);
                changed = true;
            }
            if poly[name] != po {
                poly.insert(name.clone(), po);
                changed = true;
            }
            if exn[name] != ex {
                exn.insert(name.clone(), ex);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // ---- contracts from all programs (the main program wins on conflict)
    let mut decls: Vec<verify::ContractDecl> = Vec::new();
    for p in all.iter().rev() {
        for d in verify::collect_contracts(p) {
            decls.retain(|x| x.name != d.name);
            decls.push(d);
        }
    }
    let cmap = verify::contract_map(&decls);

    // ---- termination (SCT)
    let mut needs_map: HashMap<String, (Vec<String>, Val)> = HashMap::new();
    for d in &decls {
        if let Some(n) = &d.needs {
            if let Some(cls) = groups.get(&d.name) {
                if let Some(params) = cls.first().and_then(|c| verify::param_names(c)) {
                    needs_map.insert(d.name.clone(), (params, n.clone()));
                }
            }
        }
    }
    let sct_groups: Vec<(String, Vec<&Clause>)> = order
        .iter()
        .map(|n| (n.clone(), groups[n].clone()))
        .collect();
    let terms = sct::analyze(&sct_groups, &needs_map);

    // ---- contract checks (ensures status always; diagnostics under --contracts)
    let (ensures_status, contract_diags) = verify::check_contracts(program, &decls, opts.contracts);

    // ---- div: may diverge (SCT maybe, or calls something that may)
    let mut div_maybe: HashMap<String, bool> = HashMap::new();
    for name in &order {
        let m = matches!(terms.get(name), Some(sct::Term::Maybe(_)));
        div_maybe.insert(name.clone(), m);
    }
    for _ in 0..(order.len() + 2) {
        let mut changed = false;
        for name in &order {
            let mut m = div_maybe[name];
            for g in &direct[name].edges {
                if div_maybe.get(g).copied().unwrap_or(false) {
                    m = true;
                }
            }
            if m != div_maybe[name] {
                div_maybe.insert(name.clone(), m);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // ---- exhaustiveness / totality and diagnostics
    let own_names: HashSet<String> = {
        let mut s = HashSet::new();
        for item in &program.items {
            match item {
                Item::Clause(c) => {
                    s.insert(c.name.to_string());
                }
                Item::Record { name, .. } => {
                    s.insert(name.to_string());
                }
                Item::Variant { ctors: cs, .. } => {
                    for (c, _) in cs {
                        s.insert(c.to_string());
                    }
                }
                Item::Macro { name, .. } => {
                    s.insert(name.to_string());
                }
                Item::Binding { name, .. } => {
                    s.insert(name.to_string());
                }
                _ => {}
            }
        }
        s
    };

    let mut exhaust: HashMap<String, &'static str> = HashMap::new();
    let mut diags: Vec<Diag> = Vec::new();
    let mut partial: Vec<String> = Vec::new();
    let mut exhaustive_names: Vec<String> = Vec::new();
    for name in &order {
        if !groups[name].is_empty() {
            let cls = &groups[name];
            let all_var = cls.iter().all(|c| verify::param_names(c).is_some());
            let recursive = !matches!(terms.get(name), Some(sct::Term::NotRecursive));
            if all_var {
                if let Some(g) = verify::Group::new(name, cls.clone(), &cmap) {
                    let own_first_line = cls.first().map(|c| c.line).unwrap_or(0);
                    match verify::guard_coverage(&g) {
                        verify::Coverage::Gap(w) => {
                            exhaust.insert(name.clone(), "no");
                            partial.push(name.clone());
                            if opts.totality && own_names.contains(name) {
                                diags.push(Diag {
                                    code: "W-PARTIAL",
                                    line: Some(own_first_line),
                                    msg: format!(
                                        "`{}` has no clause for some inputs: {} matches no guard",
                                        name,
                                        witness_call(name, &w)
                                    ),
                                    hint: format!(
                                        "add a clause covering this input, or state the domain: `contract {} needs ...`",
                                        name
                                    ),
                                });
                            }
                        }
                        verify::Coverage::Covered => {
                            exhaustive_names.push(name.clone());
                            if recursive {
                                let (has_base, reach) = verify::base_reachable(&g);
                                match reach {
                                    verify::Reach::All if has_base => {
                                        exhaust.insert(name.clone(), "yes");
                                    }
                                    verify::Reach::Gap(w) if has_base => {
                                        exhaust.insert(name.clone(), "no");
                                        partial.push(name.clone());
                                        if opts.totality && own_names.contains(name) {
                                            diags.push(Diag {
                                                code: "W-PARTIAL",
                                                line: Some(own_first_line),
                                                msg: format!(
                                                    "`{}` never reaches a base case for some inputs: {} passes every guard but recurses forever (no base clause covers it)",
                                                    name,
                                                    witness_call(name, &w)
                                                ),
                                                hint: format!(
                                                    "add a base clause covering it, or state the domain: `contract {} needs ...`",
                                                    name
                                                ),
                                            });
                                        }
                                    }
                                    _ => {
                                        exhaust.insert(name.clone(), "unknown");
                                    }
                                }
                            } else {
                                exhaust.insert(name.clone(), "yes");
                            }
                        }
                        verify::Coverage::Unknown => {
                            exhaust.insert(name.clone(), "unknown");
                        }
                    }
                } else {
                    exhaust.insert(name.clone(), "unknown");
                }
            } else {
                // patterns: guarded/uncaught shapes are W-NOMATCH/W-GUARDFALL's
                // business; we only recognise an unguarded all-wild catch-all
                let catchall = cls.iter().any(|c| {
                    c.guard.is_none() && c.pats.iter().all(|p| matches!(p, Pat::Wild | Pat::Var(_)))
                });
                exhaust.insert(name.clone(), if catchall { "yes" } else { "unknown" });
            }
        }
        // termination / partial diagnostics for the main program only
        if opts.totality && own_names.contains(name) {
            if let Some(sct::Term::Maybe(path)) = terms.get(name) {
                let first_line = groups[name].first().map(|c| c.line).unwrap_or(0);
                let direct_call = first_self_call(&groups[name], name);
                let msg = match &direct_call {
                    Some((text, _line)) => {
                        let _ = first_line;
                        format!(
                            "`{}` may not terminate: the recursive call `{}` does not decrease any parameter",
                            name, text
                        )
                    }
                    None => format!(
                        "`{}` may not terminate: the call cycle {} has no decreasing parameter",
                        name,
                        sct::path_text(path)
                    ),
                };
                let line = direct_call.map(|(_, l)| l).unwrap_or(first_line);
                diags.push(Diag {
                    code: "W-TERM",
                    line: Some(line),
                    msg,
                    hint: format!(
                        "make a parameter decrease on every recursive call: `{}(n - 1)`, `{}(n / 2)` with `needs n >= 0`, or `slice(xs 1 ...)`; an accumulator avoids deep recursion",
                        name, name
                    ),
                });
            }
        }
    }

    // ---- summaries
    let mut summaries: HashMap<String, DefSummary> = HashMap::new();
    for name in &order {
        let clauses = &groups[name];
        let ar = if clauses.iter().any(|c| c.variadic) {
            Ar::Variadic
        } else {
            Ar::Exact(clauses.first().map(|c| c.pats.len()).unwrap_or(0))
        };
        let mut effects: Vec<&'static str> = Vec::new();
        let cbits = caps.get(name).copied().unwrap_or(0);
        for cap in Cap::all() {
            if cbits & cap.bit() != 0 {
                effects.push(cap.key());
            }
        }
        let is_poly = poly.get(name).copied().unwrap_or(false);
        if is_poly {
            effects.push("∀");
        }
        let is_exn = exn.get(name).copied().unwrap_or(false);
        let div = if div_maybe.get(name).copied().unwrap_or(false) {
            "maybe"
        } else {
            "no"
        };
        let exh = exhaust.get(name).copied().unwrap_or("unknown");
        let total = match (exh, div) {
            ("no", _) => "no",
            ("yes", "no") => "yes",
            _ => "unknown",
        };
        let contract = cmap.get(name).map(|cd| {
            let (needs, ensures) = verify::contract_text(cd.needs.as_ref(), cd.ensures.as_ref());
            ContractSummary {
                needs,
                ensures,
                ensures_status: ensures_status.get(name).copied().unwrap_or("unproven"),
            }
        });
        summaries.insert(
            name.clone(),
            DefSummary {
                name: name.clone(),
                arity: ar,
                effects,
                effect_poly: is_poly,
                exn: is_exn,
                total,
                div,
                contract,
            },
        );
    }
    let mut diags = diags;
    diags.extend(contract_diags);
    // dedupe identical diagnostics while keeping order
    let mut seen: HashSet<(&'static str, Option<u32>, String)> = HashSet::new();
    diags.retain(|d| seen.insert((d.code, d.line, d.msg.clone())));
    Analysis {
        summaries,
        diags,
        partial,
        exhaustive: exhaustive_names,
    }
}

/// First direct self-call text and its clause line (`spin(n + 1)`).
fn first_self_call(clauses: &[&Clause], fname: &str) -> Option<(String, u32)> {
    fn find(v: &Val, fname: &str) -> Option<String> {
        match v {
            Val::List(items) if !items.is_empty() => {
                if let Val::Sym(h) = &items[0] {
                    if &**h == "quote" {
                        return None;
                    }
                    if &**h == fname {
                        let args: Vec<String> = items[1..].iter().map(render_expr).collect();
                        return Some(format!("{}({})", fname, args.join(" ")));
                    }
                    for it in &items[1..] {
                        if let Some(x) = find(it, fname) {
                            return Some(x);
                        }
                    }
                    return None;
                }
                for it in items.iter() {
                    if let Some(x) = find(it, fname) {
                        return Some(x);
                    }
                }
                None
            }
            _ => None,
        }
    }
    for c in clauses {
        if let Some(text) = find(&c.body, fname) {
            return Some((text, c.line));
        }
    }
    None
}
