//! W4 termination: the size-change principle (Lee–Jones–Ben-Amram, POPL 2001)
//! over clause bodies.
//!
//! For every call `f → g` a size-change graph is built from the argument
//! shapes: `x` gives `i →≤ j`, `x - c` (and `x + c` with a negative total)
//! gives `i →⬇ j`, `slice(x 1 …)` gives `i →⬇ j`, `x / 2` gives `i →⬇ j` when
//! the contract proves `x >= 0`, and a lambda element of a `map`/`filter`/
//! `reduce` over a parameter is a proper subterm of that parameter (`⬇`).
//! Everything else (`x + c`, `x % y`, `flipped(x)`, arbitrary expressions)
//! gives no arc.
//!
//! Graphs are closed under composition; `f` terminates when every idempotent
//! `f → f` graph has a strict diagonal arc.  When one does not, the witness is
//! the call path `f → … → f` that can go round without decreasing.
//!
//! This proves termination or says "not proven" — it never proves divergence,
//! so the diagnostic is a warning (`W-TERM`), not an error.

use std::collections::{HashMap, HashSet};

use crate::parse::{Clause, Pat};
use crate::value::Val;

const MAX_ARITY: usize = 6;
const MAX_GRAPHS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    /// Termination proven for every input.
    Proven,
    /// A recursive cycle whose size-change graphs do not decrease; the vector
    /// is the witness path of function names (`spin → spin`).
    Maybe(Vec<String>),
    /// No call cycle: termination comes from the callees (div is inherited).
    NotRecursive,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Graph {
    from: usize,
    to: usize,
    /// rows = arity(from), cols = arity(to); 0 none, 1 `≤`, 2 `⬇`
    m: Vec<Vec<u8>>,
    /// node path for the witness, e.g. `[even, odd, even]`
    path: Vec<usize>,
}

fn compose(a: &Graph, b: &Graph) -> Option<Graph> {
    if a.to != b.from {
        return None;
    }
    let rows = a.m.len();
    let mid = if a.m.is_empty() { 0 } else { a.m[0].len() };
    let cols = if b.m.is_empty() { 0 } else { b.m[0].len() };
    if mid != b.m.len() {
        return None;
    }
    let mut m = vec![vec![0u8; cols]; rows];
    for i in 0..rows {
        for k in 0..cols {
            let mut best = 0u8;
            for j in 0..mid {
                let (x, y) = (a.m[i][j], b.m[j][k]);
                if x == 0 || y == 0 {
                    continue;
                }
                best = best.max(x.max(y));
            }
            m[i][k] = best;
        }
    }
    let mut path = a.path.clone();
    path.extend_from_slice(&b.path[1..]);
    Some(Graph {
        from: a.from,
        to: b.to,
        m,
        path,
    })
}

/// Scope facts of one clause: names bound to parameter positions, which of
/// them are proper subterms of the parameter (a list tail), and which
/// parameters the contract proves non-negative.
#[derive(Clone)]
struct Scope {
    vars: HashMap<String, usize>,
    subs: HashSet<String>,
    nonneg: Vec<bool>,
}

fn head_facts(c: &Clause) -> (HashMap<String, usize>, HashSet<String>) {
    let mut vars = HashMap::new();
    let mut subs = HashSet::new();
    for (i, p) in c.pats.iter().enumerate() {
        if let Pat::Var(n) = p {
            vars.insert(n.to_string(), i);
        }
        if let Pat::List(_, Some(tail)) = p {
            if let Pat::Var(n) = &**tail {
                vars.insert(n.to_string(), i);
                subs.insert(n.to_string());
            }
        }
    }
    (vars, subs)
}

/// `arg` as `x_i + delta`.
fn offset_of(v: &Val, vars: &HashMap<String, usize>) -> Option<(usize, i64)> {
    match v {
        Val::Sym(s) => vars.get(&**s).map(|i| (*i, 0)),
        Val::List(items) if items.len() == 3 => {
            let Val::Sym(op) = &items[0] else {
                return None;
            };
            match &**op {
                "+" => {
                    if let Val::Int(c) = &items[2] {
                        let (i, d) = offset_of(&items[1], vars)?;
                        Some((i, d + c))
                    } else if let Val::Int(c) = &items[1] {
                        let (i, d) = offset_of(&items[2], vars)?;
                        Some((i, d + c))
                    } else {
                        None
                    }
                }
                "-" => {
                    if let Val::Int(c) = &items[2] {
                        let (i, d) = offset_of(&items[1], vars)?;
                        Some((i, d - c))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Arc level contributed by one argument expression: 1 `≤`, 2 `⬇`, None none.
fn arg_arc(arg: &Val, sc: &Scope) -> Option<(usize, u8)> {
    if let Val::Sym(x) = arg {
        if let Some(i) = sc.vars.get(&**x) {
            return Some((*i, if sc.subs.contains(&**x) { 2 } else { 1 }));
        }
    }
    if let Some((i, d)) = offset_of(arg, &sc.vars) {
        if d < 0 {
            return Some((i, 2));
        }
        if d == 0 {
            return Some((i, 1));
        }
        return None;
    }
    if let Val::List(items) = arg {
        if let Some(Val::Sym(h)) = items.first() {
            // x / c — strictly decreases on a non-negative integer domain only
            if &**h == "/" && items.len() == 3 {
                if let (Val::Sym(x), Val::Int(c)) = (&items[1], &items[2]) {
                    if *c >= 2 {
                        if let Some(i) = sc.vars.get(&**x) {
                            if sc.nonneg.get(*i).copied().unwrap_or(false) {
                                return Some((*i, 2));
                            }
                        }
                    }
                }
            }
            // slice(x 1 …) — structural descent by list length
            if &**h == "slice" && items.len() >= 3 {
                if let Val::Int(a) = &items[2] {
                    if *a >= 1 {
                        if let Val::Sym(x) = &items[1] {
                            if let Some(i) = sc.vars.get(&**x) {
                                return Some((*i, 2));
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// Names of every call head in `v` (for recursion detection).
fn all_call_names(v: &Val, out: &mut Vec<String>) {
    match v {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(h) = &items[0] {
                if &**h == "quote" {
                    return;
                }
                out.push(h.to_string());
            }
            for it in items.iter() {
                all_call_names(it, out);
            }
        }
        _ => {}
    }
}

fn shadow(sc: &Scope, names: &[Val]) -> Scope {
    let mut inner = sc.clone();
    for p in names {
        if let Val::Sym(n) = p {
            inner.vars.remove(&**n);
            inner.subs.remove(&**n);
        }
    }
    inner
}

/// Arc-level arguments of every call to `target` in `v` under scope `sc`.
fn collect_for(v: &Val, target: &str, sc: &Scope, out: &mut Vec<Vec<Option<(usize, u8)>>>) {
    match v {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(h) = &items[0] {
                if &**h == "quote" {
                    return;
                }
                if &**h == "lambda" {
                    let ps = items.get(1).and_then(|p| p.as_list()).unwrap_or(&[]);
                    let inner = shadow(sc, ps);
                    if let Some(b) = items.get(2) {
                        collect_for(b, target, &inner, out);
                    }
                    return;
                }
                // HOF bridges: the lambda element is a strict subterm of the
                // list parameter (map/filter: arg 1 → lambda slot 0; reduce:
                // arg 2 → lambda slot 1; arg 0 is the accumulator).
                let hof_elem = match &**h {
                    "map" | "filter" if items.len() == 3 => Some((2usize, 0usize)),
                    "reduce" if items.len() == 4 => Some((3usize, 1usize)),
                    _ => None,
                };
                if let Some((xs_idx, elem_pos)) = hof_elem {
                    if let Some(Val::List(f)) = items.get(1) {
                        let is_lambda = matches!(f.first(), Some(Val::Sym(n)) if &**n == "lambda");
                        if is_lambda {
                            let ps = f.get(1).and_then(|p| p.as_list()).unwrap_or(&[]);
                            let mut inner = shadow(sc, ps);
                            if let Some(Val::Sym(n)) = ps.get(elem_pos) {
                                if let Some((slot, _)) = offset_of(&items[xs_idx], &sc.vars) {
                                    inner.vars.insert(n.to_string(), slot);
                                    inner.subs.insert(n.to_string());
                                }
                            }
                            if let Some(b) = f.get(2) {
                                collect_for(b, target, &inner, out);
                            }
                        }
                    }
                    for (k, a) in items.iter().enumerate().skip(1) {
                        if k != 1 {
                            collect_for(a, target, sc, out);
                        }
                    }
                    return;
                }
                if &**h == target {
                    let mut args = Vec::new();
                    for a in &items[1..] {
                        args.push(arg_arc(a, sc));
                    }
                    out.push(args);
                }
            }
            for it in items.iter() {
                collect_for(it, target, sc, out);
            }
        }
        _ => {}
    }
}

/// Detect the call cycles and return, per function, whether termination is
/// proven, with a witness path when not.
pub fn analyze(
    groups: &[(String, Vec<&Clause>)],
    needs_map: &HashMap<String, (Vec<String>, Val)>,
) -> HashMap<String, Term> {
    let names: Vec<String> = groups.iter().map(|(n, _)| n.clone()).collect();
    let index: HashMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let mut arity: Vec<usize> = Vec::new();
    let mut analyzable: Vec<bool> = Vec::new();
    for (_, cls) in groups {
        let a = cls.first().map(|c| c.pats.len()).unwrap_or(0);
        arity.push(a);
        let ok = !cls.is_empty()
            && a <= MAX_ARITY
            && cls.iter().all(|c| !c.variadic && c.pats.len() == a);
        analyzable.push(ok);
    }

    // name-level call graph (for recursion detection, independent of arcs)
    let mut calls_of: Vec<HashSet<usize>> = vec![HashSet::new(); names.len()];
    let mut base: Vec<Graph> = Vec::new();
    for (fi, (fname, cls)) in groups.iter().enumerate() {
        let nonneg: Vec<bool> = if let Some((np, nf)) = needs_map.get(fname) {
            crate::verify::params_nonneg(nf, np, arity[fi]).unwrap_or_default()
        } else {
            Vec::new()
        };
        for c in cls {
            let (vars, subs) = head_facts(c);
            let sc = Scope {
                vars,
                subs,
                nonneg: nonneg.clone(),
            };
            let mut every: Vec<String> = Vec::new();
            all_call_names(&c.body, &mut every);
            for h in every {
                if let Some(&gi) = index.get(h.as_str()) {
                    calls_of[fi].insert(gi);
                }
            }
            if !analyzable[fi] {
                continue;
            }
            for (gi, gi_name) in names.iter().enumerate() {
                if !analyzable[gi] || arity[gi] == 0 {
                    continue;
                }
                let mut calls: Vec<Vec<Option<(usize, u8)>>> = Vec::new();
                collect_for(&c.body, gi_name, &sc, &mut calls);
                for args in calls {
                    if args.len() != arity[gi] {
                        continue;
                    }
                    let mut m = vec![vec![0u8; arity[gi]]; arity[fi]];
                    for (j, a) in args.iter().enumerate() {
                        if let Some((i, lvl)) = a {
                            if *i < arity[fi] {
                                m[*i][j] = m[*i][j].max(*lvl);
                            }
                        }
                    }
                    base.push(Graph {
                        from: fi,
                        to: gi,
                        m,
                        path: vec![fi, gi],
                    });
                }
            }
        }
    }

    // reachability for recursion detection
    let mut reach: Vec<HashSet<usize>> = calls_of.clone();
    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..names.len() {
            let direct: Vec<usize> = reach[i].iter().copied().collect();
            for j in direct {
                for k in reach[j].clone() {
                    if reach[i].insert(k) {
                        changed = true;
                    }
                }
            }
        }
    }
    let recursive: Vec<bool> = (0..names.len()).map(|i| reach[i].contains(&i)).collect();

    // closure under composition
    let mut set: Vec<Graph> = Vec::new();
    for g in base {
        if !set.iter().any(|x| same_graph(x, &g)) {
            set.push(g);
        }
    }
    let mut added = true;
    'close: while added {
        added = false;
        let snap = set.clone();
        for a in &snap {
            for b in &snap {
                if a.to != b.from {
                    continue;
                }
                if let Some(c) = compose(a, b) {
                    if !set.iter().any(|x| same_graph(x, &c)) {
                        set.push(c);
                        added = true;
                        if set.len() > MAX_GRAPHS {
                            break 'close;
                        }
                    }
                }
            }
        }
    }

    let mut out: HashMap<String, Term> = HashMap::new();
    for f in 0..names.len() {
        if !recursive[f] {
            out.insert(names[f].clone(), Term::NotRecursive);
            continue;
        }
        let mut proven = true;
        let mut witness: Option<Vec<String>> = None;
        let mut saw_idem = false;
        for g in set.iter().filter(|g| g.from == f && g.to == f) {
            let idem = compose(g, g).map(|c| c.m == g.m).unwrap_or(false);
            if !idem {
                continue;
            }
            saw_idem = true;
            let strict = (0..g.m.len()).any(|i| g.m[i][i] == 2);
            if !strict {
                proven = false;
                let path: Vec<String> = g.path.iter().map(|i| names[*i].clone()).collect();
                witness = Some(path);
                break;
            }
        }
        let term = if proven && saw_idem {
            Term::Proven
        } else {
            Term::Maybe(witness.unwrap_or_else(|| vec![names[f].clone(), names[f].clone()]))
        };
        out.insert(names[f].clone(), term);
    }
    out
}

/// Two size-change graphs are the same when their matrices coincide; the
/// path is only a witness label, not part of the identity (otherwise
/// composition would keep growing paths forever).
fn same_graph(a: &Graph, b: &Graph) -> bool {
    a.from == b.from && a.to == b.to && a.m == b.m
}

/// Rendered witness path (`spin → spin`).
pub fn path_text(path: &[String]) -> String {
    path.join(" → ")
}
