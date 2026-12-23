//! W4: a small linear (difference-logic) solver over guard formulas, guard
//! exhaustiveness with a concrete witness, backward base-reachability for
//! recursive dispatchers, and static contract checks (needs/ensures).
//!
//! Fragment: comparisons `x op c`, `x op y`, `x ± c op y` over integers, `and`,
//! `or`, `not`, `x is int` / `x is nat` / `x is pos`.  Everything else is
//! *opaque*: the analysis then answers "unknown" instead of guessing.  There is
//! no SMT here and none is pretended: non-linear arithmetic, modulo, string
//! predicates and calls of user predicates in guards are opaque.
//!
//! Domains: numeric parameters are treated as integers (the clause style is
//! arithmetic on `:int`); a contract `needs` narrows the domain explicitly.

use std::collections::{BTreeSet, HashMap};

use crate::check::Diag;
use crate::fmt::render_expr;
use crate::parse::{Clause, Item, Pat, Program};
use crate::value::Val;

/// "Infinity" for difference bounds; far above any literal a glue script uses.
pub const BIG: i64 = 1 << 40;
const MAX_CUBES: usize = 96;

// ---------------------------------------------------------------- difference logic
//
// Variable 0 is the constant zero; parameters are variables 1..=p.
// `Atom { i, j, k }` means `x_i - x_j <= k`.

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Hash)]
pub struct Atom {
    pub i: usize,
    pub j: usize,
    pub k: i64,
}

pub type Cube = Vec<Atom>;
pub type Dnf = Vec<Cube>;

fn neg_atom(a: Atom) -> Atom {
    // ¬(x_i - x_j <= k)  ⟺  x_i - x_j >= k+1  ⟺  x_j - x_i <= -(k+1)
    Atom {
        i: a.j,
        j: a.i,
        k: (-a.k).saturating_sub(1),
    }
}

/// Closed difference-bound matrices (Floyd–Warshall on p+1 nodes).
fn dbm(cube: &[Atom], p: usize) -> Vec<Vec<i64>> {
    let n = p + 1;
    let mut d = vec![vec![BIG; n]; n];
    for (a, row) in d.iter_mut().enumerate() {
        row[a] = 0;
    }
    for a in cube {
        if a.i < n && a.j < n {
            let w = a.k.clamp(-BIG, BIG);
            if w < d[a.j][a.i] {
                d[a.j][a.i] = w;
            }
        }
    }
    for k in 0..n {
        for i in 0..n {
            if d[i][k] >= BIG {
                continue;
            }
            for j in 0..n {
                if d[k][j] >= BIG {
                    continue;
                }
                let cand = d[i][k].saturating_add(d[k][j]).clamp(-BIG, BIG);
                if cand < d[i][j] {
                    d[i][j] = cand;
                }
            }
        }
    }
    d
}

pub fn cube_sat(cube: &[Atom], p: usize) -> bool {
    let d = dbm(cube, p);
    (0..=p).all(|i| d[i][i] >= 0)
}

/// A concrete assignment satisfying a satisfiable cube: the shortest-path
/// potential from the constant node.  `None` when the cube is unsatisfiable.
pub fn cube_witness(cube: &[Atom], p: usize) -> Option<Vec<i64>> {
    let d = dbm(cube, p);
    if (0..=p).any(|i| d[i][i] < 0) {
        return None;
    }
    let mut x = vec![0i64; p + 1];
    for i in 1..=p {
        if d[0][i] < BIG {
            x[i] = d[0][i];
        } else if d[i][0] < BIG {
            x[i] = -d[i][0];
        }
    }
    for a in cube {
        if a.i <= p && a.j <= p && x[a.i].saturating_sub(x[a.j]) > a.k {
            return None;
        }
    }
    Some(x[1..].to_vec())
}

fn sort_cube(mut c: Cube) -> Cube {
    c.sort();
    c.dedup();
    c
}

fn cube_and(a: &[Atom], b: &[Atom], p: usize) -> Option<Cube> {
    let mut c: Cube = a.iter().chain(b.iter()).copied().collect();
    c.sort();
    c.dedup();
    cube_sat(&c, p).then_some(c)
}

fn dnf_and(a: &Dnf, b: &Dnf, p: usize) -> Option<Dnf> {
    let mut set: BTreeSet<Cube> = BTreeSet::new();
    for ca in a {
        for cb in b {
            if let Some(c) = cube_and(ca, cb, p) {
                set.insert(c);
                if set.len() > MAX_CUBES {
                    return None;
                }
            }
        }
    }
    Some(set.into_iter().collect())
}

fn dnf_negate(d: &Dnf, p: usize) -> Option<Dnf> {
    let mut acc: Dnf = vec![Vec::new()];
    for cube in d {
        if cube.is_empty() {
            return Some(Vec::new());
        }
        let nc: Dnf = cube
            .iter()
            .map(|a| vec![neg_atom(*a)])
            .filter(|c| cube_sat(c, p))
            .collect();
        acc = dnf_and(&acc, &nc, p)?;
    }
    Some(acc)
}

// ---------------------------------------------------------------- guards

/// A linear side of a comparison: `x_var + c` (or a constant when var is None).
#[derive(Clone, Copy, Debug)]
struct Lin {
    var: Option<usize>,
    c: i64,
}

fn lin_of(v: &Val, vars: &HashMap<String, usize>) -> Option<Lin> {
    match v {
        Val::Int(i) => Some(Lin { var: None, c: *i }),
        Val::Sym(s) => vars.get(&**s).map(|i| Lin {
            var: Some(*i),
            c: 0,
        }),
        Val::List(items) if items.len() == 3 => {
            let Val::Sym(op) = &items[0] else {
                return None;
            };
            let a = lin_of(&items[1], vars)?;
            let b = lin_of(&items[2], vars)?;
            match &**op {
                "+" => match (a.var, b.var) {
                    (Some(v), None) => Some(Lin {
                        var: Some(v),
                        c: a.c.checked_add(b.c)?,
                    }),
                    (None, Some(v)) => Some(Lin {
                        var: Some(v),
                        c: a.c.checked_add(b.c)?,
                    }),
                    (None, None) => Some(Lin {
                        var: None,
                        c: a.c.checked_add(b.c)?,
                    }),
                    (Some(_), Some(_)) => None,
                },
                "-" => match (a.var, b.var) {
                    (Some(v), None) => Some(Lin {
                        var: Some(v),
                        c: a.c.checked_sub(b.c)?,
                    }),
                    (None, None) => Some(Lin {
                        var: None,
                        c: a.c.checked_sub(b.c)?,
                    }),
                    _ => None,
                },
                _ => None,
            }
        }
        Val::List(items) if items.len() == 2 => {
            let Val::Sym(op) = &items[0] else {
                return None;
            };
            if &**op == "-" {
                let a = lin_of(&items[1], vars)?;
                if a.var.is_none() {
                    return Some(Lin {
                        var: None,
                        c: a.c.checked_neg()?,
                    });
                }
            }
            None
        }
        _ => None,
    }
}

/// Guard formula in the linear fragment.
#[derive(Clone, Debug)]
pub enum Guard {
    Dnf(Dnf),
    Opaque,
}

fn cmp_dnf(op: &str, lhs: &Val, rhs: &Val, vars: &HashMap<String, usize>, p: usize) -> Option<Dnf> {
    let l = lin_of(lhs, vars)?;
    let r = lin_of(rhs, vars)?;
    let i = l.var.unwrap_or(0);
    let j = r.var.unwrap_or(0);
    // lhs - rhs = x_i - x_j + (l.c - r.c);  op is against zero.
    let d = r.c.checked_sub(l.c)?;
    let atoms: Vec<Atom> = match op {
        "<=" => vec![Atom { i, j, k: d }],
        "<" => vec![Atom {
            i,
            j,
            k: d.checked_sub(1)?,
        }],
        ">=" => vec![Atom {
            i: j,
            j: i,
            k: d.checked_neg()?,
        }],
        ">" => vec![Atom {
            i: j,
            j: i,
            k: d.checked_neg()?.checked_sub(1)?,
        }],
        "=" => vec![
            Atom { i, j, k: d },
            Atom {
                i: j,
                j: i,
                k: d.checked_neg()?,
            },
        ],
        _ => return None,
    };
    let c = sort_cube(atoms);
    if cube_sat(&c, p) {
        Some(vec![c])
    } else {
        Some(Vec::new())
    }
}

/// Normalise a guard expression.  `p` is the number of parameters; the map
/// sends this clause's parameter names to positional variables 1..=p.
pub fn guard_dnf(expr: &Val, vars: &HashMap<String, usize>, p: usize) -> Guard {
    match expr {
        Val::Bool(true) => Guard::Dnf(vec![Vec::new()]),
        Val::Bool(false) => Guard::Dnf(Vec::new()),
        Val::List(items) if !items.is_empty() => {
            let Val::Sym(h) = &items[0] else {
                return Guard::Opaque;
            };
            match &**h {
                "and" => {
                    let mut acc: Dnf = vec![Vec::new()];
                    for a in &items[1..] {
                        match guard_dnf(a, vars, p) {
                            Guard::Dnf(d) => match dnf_and(&acc, &d, p) {
                                Some(x) => acc = x,
                                None => return Guard::Opaque,
                            },
                            Guard::Opaque => return Guard::Opaque,
                        }
                    }
                    Guard::Dnf(acc)
                }
                "or" => {
                    let mut acc: Dnf = Vec::new();
                    for a in &items[1..] {
                        match guard_dnf(a, vars, p) {
                            Guard::Dnf(d) => {
                                acc.extend(d);
                                if acc.len() > MAX_CUBES {
                                    return Guard::Opaque;
                                }
                            }
                            Guard::Opaque => return Guard::Opaque,
                        }
                    }
                    Guard::Dnf(acc)
                }
                "not" if items.len() == 2 => match guard_dnf(&items[1], vars, p) {
                    Guard::Dnf(d) => match dnf_negate(&d, p) {
                        Some(x) => Guard::Dnf(x),
                        None => Guard::Opaque,
                    },
                    Guard::Opaque => Guard::Opaque,
                },
                "is" if items.len() == 3 => {
                    let Some(l) = lin_of(&items[1], vars) else {
                        return Guard::Opaque;
                    };
                    let Val::Key(k) = &items[2] else {
                        return Guard::Opaque;
                    };
                    let fact = match &**k {
                        "int" => Some(None),
                        "nat" => Some(Some(0i64)),
                        "pos" => Some(Some(1i64)),
                        _ => None,
                    };
                    let Some(bound) = fact else {
                        // `x is str/list/...` is outside the numeric fragment.
                        return Guard::Opaque;
                    };
                    match (bound, l.var) {
                        (None, _) => Guard::Dnf(vec![Vec::new()]),
                        (Some(b), Some(v)) => {
                            // x_v >= b  ⟺  x_0 - x_v <= -b
                            let c = vec![Atom { i: 0, j: v, k: -b }];
                            Guard::Dnf(vec![c])
                        }
                        (Some(b), None) => {
                            if l.c >= b {
                                Guard::Dnf(vec![Vec::new()])
                            } else {
                                Guard::Dnf(Vec::new())
                            }
                        }
                    }
                }
                "<" | "<=" | ">" | ">=" | "=" if items.len() == 3 => {
                    match cmp_dnf(h, &items[1], &items[2], vars, p) {
                        Some(d) => Guard::Dnf(d),
                        None => Guard::Opaque,
                    }
                }
                _ => Guard::Opaque,
            }
        }
        _ => Guard::Opaque,
    }
}

// ---------------------------------------------------------------- groups & domains

/// Parameter names of a clause head when every slot is a variable or `_`.
/// `None` when the head has structural patterns (those are the pattern
/// matrix's job — `W-NOMATCH`/`W-UNREACH` — and this solver stays out).
pub fn param_names(c: &Clause) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for p in &c.pats {
        match p {
            Pat::Var(n) => out.push(n.to_string()),
            Pat::Wild => out.push(String::new()),
            _ => return None,
        }
    }
    Some(out)
}

fn vars_of_names(names: &[String]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for (i, n) in names.iter().enumerate() {
        if !n.is_empty() {
            m.insert(n.clone(), i + 1);
        }
    }
    m
}

/// A clause group ready for guard analysis (all heads are variable/wild).
pub struct Group<'a> {
    pub name: String,
    pub clauses: Vec<&'a Clause>,
    pub params: Vec<String>,
    pub p: usize,
    /// `needs` formula of the function's contract, if any.
    pub needs: Option<&'a Val>,
}

impl<'a> Group<'a> {
    pub fn new(
        name: &str,
        clauses: Vec<&'a Clause>,
        contracts: &'a HashMap<String, &'a ContractDecl>,
    ) -> Option<Group<'a>> {
        let first = clauses.first()?;
        let params = param_names(first)?;
        let p = params.len();
        for c in &clauses[1..] {
            param_names(c)?;
        }
        let needs = contracts.get(name).and_then(|c| c.needs.as_ref());
        Some(Group {
            name: name.to_string(),
            clauses,
            params,
            p,
            needs,
        })
    }

    fn domain(&self) -> Option<Dnf> {
        match self.needs {
            None => Some(vec![Vec::new()]),
            Some(n) => {
                let vars = vars_of_names(&self.params);
                match guard_dnf(n, &vars, self.p) {
                    Guard::Dnf(d) => Some(d),
                    Guard::Opaque => None,
                }
            }
        }
    }
}

/// Guard-based dispatch coverage: do the guards (with the contract domain, when
/// present) cover every input?  `Gap` carries the witness values (parameter
/// order of the first clause).
pub fn guard_coverage(g: &Group) -> Coverage {
    let p = g.p;
    let Some(mut remaining) = g.domain() else {
        return Coverage::Unknown;
    };
    for c in &g.clauses {
        let own = param_names(c).unwrap();
        let vars = vars_of_names(&own);
        let dnf = match &c.guard {
            None => vec![Vec::new()],
            Some(e) => match guard_dnf(e, &vars, p) {
                Guard::Dnf(d) => d,
                Guard::Opaque => return Coverage::Unknown,
            },
        };
        let mut next: BTreeSet<Cube> = BTreeSet::new();
        for r in &remaining {
            if dnf.is_empty() {
                next.insert(r.clone());
                continue;
            }
            // r ∧ ¬g ;  ¬(∨ cubes) = ∧ _cube (∨ _atom ¬atom)
            let mut acc: Dnf = vec![r.clone()];
            for cube in &dnf {
                if cube.is_empty() {
                    acc = Vec::new(); // this cube is `true`
                    break;
                }
                let nc: Dnf = cube.iter().map(|a| vec![neg_atom(*a)]).collect();
                acc = match dnf_and(&acc, &nc, p) {
                    Some(x) => x,
                    None => return Coverage::Unknown,
                };
                if acc.is_empty() {
                    break;
                }
            }
            for c2 in acc {
                next.insert(c2);
                if next.len() > MAX_CUBES {
                    return Coverage::Unknown;
                }
            }
        }
        remaining = next.into_iter().collect();
        if remaining.is_empty() {
            return Coverage::Covered;
        }
    }
    for cube in &remaining {
        if let Some(w) = cube_witness(cube, p) {
            return Coverage::Gap(w);
        }
    }
    Coverage::Unknown
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Coverage {
    Covered,
    Gap(Vec<i64>),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    All,
    Gap(Vec<i64>),
    Unknown,
}

// ---------------------------------------------------------------- backward base reachability

#[derive(Clone, Debug, PartialEq, Eq)]
struct IBox {
    lo: Vec<i64>,
    hi: Vec<i64>,
}

impl IBox {
    fn full(p: usize) -> IBox {
        IBox {
            lo: vec![-BIG; p],
            hi: vec![BIG; p],
        }
    }
    fn contains(&self, o: &IBox) -> bool {
        self.lo.iter().zip(&o.lo).all(|(a, b)| a <= b)
            && self.hi.iter().zip(&o.hi).all(|(a, b)| a >= b)
    }
    fn intersect(&self, o: &IBox) -> Option<IBox> {
        let lo: Vec<i64> = self.lo.iter().zip(&o.lo).map(|(a, b)| *a.max(b)).collect();
        let hi: Vec<i64> = self.hi.iter().zip(&o.hi).map(|(a, b)| *a.min(b)).collect();
        if lo.iter().zip(&hi).any(|(l, h)| l > h) {
            None
        } else {
            Some(IBox { lo, hi })
        }
    }
    fn cube(&self, p: usize) -> Cube {
        let mut c = Vec::new();
        for k in 0..p {
            if self.hi[k] < BIG {
                c.push(Atom {
                    i: k + 1,
                    j: 0,
                    k: self.hi[k],
                });
            }
            if self.lo[k] > -BIG {
                // x >= lo  ⟺  x_0 - x <= -lo
                c.push(Atom {
                    i: 0,
                    j: k + 1,
                    k: -self.lo[k],
                });
            }
        }
        sort_cube(c)
    }
}

fn prune(mut bs: Vec<IBox>) -> Vec<IBox> {
    bs.sort_by_key(|b| (b.lo.clone(), b.hi.clone()));
    bs.dedup();
    let mut out: Vec<IBox> = Vec::new();
    for (i, b) in bs.iter().enumerate() {
        let covered = bs
            .iter()
            .enumerate()
            .any(|(j, o)| j != i && o.contains(b) && (o != b || j < i));
        if !covered {
            out.push(b.clone());
        }
    }
    out
}

fn boxes_of_guard(
    expr: Option<&Val>,
    vars: &HashMap<String, usize>,
    p: usize,
) -> Option<Vec<IBox>> {
    let d = match expr {
        None => vec![Vec::new()],
        Some(e) => match guard_dnf(e, vars, p) {
            Guard::Dnf(d) => d,
            Guard::Opaque => return None,
        },
    };
    let mut out = Vec::new();
    for cube in &d {
        let mut b = IBox::full(p);
        let mut ok = true;
        for a in cube {
            if a.i == a.j {
                if a.k < 0 {
                    ok = false;
                }
                continue;
            }
            if a.j == 0 && a.i >= 1 && a.i <= p {
                b.hi[a.i - 1] = b.hi[a.i - 1].min(a.k);
            } else if a.i == 0 && a.j >= 1 && a.j <= p {
                b.lo[a.j - 1] = b.lo[a.j - 1].max(-a.k);
            }
            // difference constraints between two parameters are dropped: the
            // box is an over-approximation (sound for warnings, may miss a gap)
        }
        if ok && b.lo.iter().zip(&b.hi).all(|(l, h)| l <= h) {
            out.push(b);
        }
    }
    Some(out)
}

#[derive(Clone, Copy)]
enum ArgT {
    Var(usize, i64),
    Const(i64),
    Unknown,
}

struct RecClause {
    calls: Vec<Vec<ArgT>>,
    guard_boxes: Vec<IBox>,
}

fn collect_self_calls<'a>(v: &'a Val, fname: &str, out: &mut Vec<&'a [Val]>) {
    match v {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(h) = &items[0] {
                if &**h == "quote" {
                    return;
                }
                if &**h == "lambda" {
                    if let Some(b) = items.get(2) {
                        collect_self_calls(b, fname, out);
                    }
                    return;
                }
                if &**h == fname {
                    out.push(&items[1..]);
                }
            }
            for it in items.iter() {
                collect_self_calls(it, fname, out);
            }
        }
        _ => {}
    }
}

fn preimage(b: &IBox, rc: &RecClause, p: usize) -> Option<IBox> {
    let mut lo = vec![-BIG; p];
    let mut hi = vec![BIG; p];
    for call in &rc.calls {
        if call.len() != p {
            return None;
        }
        for (k, arg) in call.iter().enumerate() {
            let (bl, bh) = (b.lo[k], b.hi[k]);
            match arg {
                ArgT::Const(c) => {
                    if *c < bl || *c > bh {
                        return None;
                    }
                }
                ArgT::Var(j, c) => {
                    let j = j.checked_sub(1)?;
                    if j >= p {
                        return None;
                    }
                    lo[j] = lo[j].max(bl.saturating_sub(*c).clamp(-BIG, BIG));
                    hi[j] = hi[j].min(bh.saturating_sub(*c).clamp(-BIG, BIG));
                }
                ArgT::Unknown => return None,
            }
        }
    }
    if lo.iter().zip(&hi).any(|(l, h)| l > h) {
        return None;
    }
    Some(IBox { lo, hi })
}

/// Backward reachability of base clauses: the least set of inputs that reach a
/// clause without a self-call, computed by interval abstraction with widening
/// over the `x - c` / `x` argument shifts.  Returns `(has_base, reach)`.
pub fn base_reachable(g: &Group) -> (bool, Reach) {
    let p = g.p;
    let fname = g.name.as_str();
    let first_vars = vars_of_names(&g.params);
    let domain = match needs_boxes(g.needs, &first_vars, p) {
        Some(d) => d,
        None => return (false, Reach::Unknown),
    };
    let mut base_boxes: Vec<IBox> = Vec::new();
    let mut recs: Vec<RecClause> = Vec::new();
    for c in &g.clauses {
        let own = param_names(c).unwrap();
        let vars = vars_of_names(&own);
        let mut calls: Vec<&[Val]> = Vec::new();
        collect_self_calls(&c.body, fname, &mut calls);
        let gb = match boxes_of_guard(c.guard.as_ref(), &vars, p) {
            Some(b) => b,
            None => return (false, Reach::Unknown),
        };
        if calls.is_empty() {
            base_boxes.extend(gb);
            continue;
        }
        let mut parsed_calls: Vec<Vec<ArgT>> = Vec::new();
        for call in calls {
            let mut args = Vec::new();
            for a in call {
                args.push(match lin_of(a, &vars) {
                    Some(Lin { var: Some(j), c: k }) => ArgT::Var(j, k),
                    Some(Lin { var: None, c }) => ArgT::Const(c),
                    None => ArgT::Unknown,
                });
            }
            parsed_calls.push(args);
        }
        if parsed_calls
            .iter()
            .any(|c| c.iter().any(|a| matches!(a, ArgT::Unknown)))
        {
            return (false, Reach::Unknown);
        }
        recs.push(RecClause {
            calls: parsed_calls,
            guard_boxes: gb,
        });
    }
    let has_base = !base_boxes.is_empty();
    if !has_base {
        return (false, Reach::Unknown);
    }
    // restrict the seeds to the contract domain
    let mut boxes: Vec<IBox> = Vec::new();
    for b in &base_boxes {
        for d in &domain {
            if let Some(x) = b.intersect(d) {
                boxes.push(x);
            }
        }
    }
    boxes = prune(boxes);
    if boxes.is_empty() {
        // domain excludes every base case: nothing terminates inside it
        return (true, Reach::Gap(vec![0; p]));
    }
    let mut ext = vec![[0u32; 2]; p];
    for _ in 0..16 {
        let mut fresh: Vec<IBox> = Vec::new();
        for b in &boxes {
            for rc in &recs {
                if let Some(pre) = preimage(b, rc, p) {
                    for gb in &rc.guard_boxes {
                        if let Some(ib) = pre.intersect(gb) {
                            fresh.push(ib);
                        }
                    }
                }
            }
        }
        let mut all = boxes.clone();
        let mut changed = false;
        for f in &fresh {
            if all.iter().any(|b| b.contains(f)) {
                continue;
            }
            all.push(f.clone());
            changed = true;
        }
        if !changed {
            break;
        }
        let mut widened = false;
        let mut nlo = vec![-BIG; p];
        let mut nhi = vec![BIG; p];
        for k in 0..p {
            let old_lo = boxes.iter().map(|b| b.lo[k]).min().unwrap();
            let old_hi = boxes.iter().map(|b| b.hi[k]).max().unwrap();
            let new_lo = all.iter().map(|b| b.lo[k]).min().unwrap();
            let new_hi = all.iter().map(|b| b.hi[k]).max().unwrap();
            if new_lo < old_lo {
                ext[k][0] += 1;
            }
            if new_hi > old_hi {
                ext[k][1] += 1;
            }
            nlo[k] = if ext[k][0] >= 2 { -BIG } else { new_lo };
            nhi[k] = if ext[k][1] >= 2 { BIG } else { new_hi };
            if ext[k][0] >= 2 || ext[k][1] >= 2 {
                widened = true;
            }
        }
        boxes = if widened {
            vec![IBox { lo: nlo, hi: nhi }]
        } else {
            prune(all)
        };
    }
    let t_dnf: Dnf = boxes.iter().map(|b| b.cube(p)).collect();
    let Some(mut comp) = dnf_negate(&t_dnf, p) else {
        return (has_base, Reach::Unknown);
    };
    if g.needs.is_some() {
        let domain_dnf: Dnf = domain.iter().map(|b| b.cube(p)).collect();
        match dnf_and(&comp, &domain_dnf, p) {
            Some(x) => comp = x,
            None => return (has_base, Reach::Unknown),
        }
    }
    if comp.is_empty() {
        return (has_base, Reach::All);
    }
    for cube in &comp {
        if let Some(w) = cube_witness(cube, p) {
            return (has_base, Reach::Gap(w));
        }
    }
    (has_base, Reach::Unknown)
}

fn needs_boxes(needs: Option<&Val>, vars: &HashMap<String, usize>, p: usize) -> Option<Vec<IBox>> {
    match needs {
        None => Some(vec![IBox::full(p)]),
        Some(n) => boxes_of_guard(Some(n), vars, p),
    }
}

// ---------------------------------------------------------------- contracts

#[derive(Clone, Debug)]
pub struct ContractDecl {
    pub name: String,
    pub needs: Option<Val>,
    pub ensures: Option<Val>,
    pub line: u32,
}

/// Collect `contract` items (first declaration wins; a duplicate is a hint,
/// not an error — the checker reports it as W-CONTRACT-UNPROVEN in `contract_diags`).
pub fn collect_contracts(program: &Program) -> Vec<ContractDecl> {
    let mut out: Vec<ContractDecl> = Vec::new();
    for item in &program.items {
        if let Item::Contract {
            name,
            needs,
            ensures,
            line,
        } = item
        {
            if out.iter().any(|c| c.name == &**name) {
                continue;
            }
            out.push(ContractDecl {
                name: name.to_string(),
                needs: needs.clone(),
                ensures: ensures.clone(),
                line: *line,
            });
        }
    }
    out
}

pub fn contract_map(decls: &[ContractDecl]) -> HashMap<String, &ContractDecl> {
    decls.iter().map(|c| (c.name.clone(), c)).collect()
}

/// Substitute linear arguments into a DNF over callee parameters: callee
/// variable `i` becomes `caller_var map[i-1] + offset`.
fn subst_dnf(d: &Dnf, map: &[(usize, i64)], p: usize) -> Option<Dnf> {
    let at = |v: usize, off: i64| -> (usize, i64) {
        if v == 0 {
            (0, off)
        } else if v - 1 < map.len() {
            (map[v - 1].0, off + map[v - 1].1)
        } else {
            (0, off)
        }
    };
    let mut out: Dnf = Vec::new();
    for cube in d {
        let mut atoms: Cube = Vec::new();
        let mut ok = true;
        for a in cube {
            let (mi, oi) = at(a.i, 0);
            let (mj, oj) = at(a.j, 0);
            let k = match a.k.checked_sub(oi).and_then(|x| x.checked_add(oj)) {
                Some(k) => k,
                None => {
                    ok = false;
                    break;
                }
            };
            atoms.push(Atom { i: mi, j: mj, k });
        }
        if !ok {
            continue;
        }
        let c = sort_cube(atoms);
        if cube_sat(&c, p) {
            out.push(c);
        }
    }
    Some(out)
}

struct CallerCtx {
    fname: String,
    params: Vec<String>,
    vars: HashMap<String, usize>,
    p: usize,
    /// DNF of what is known at this point (guards of this clause + prior guards
    /// negated + the caller's own `needs`), over the caller's parameters.
    known: Dnf,
    opaque: bool,
    line: u32,
}

fn collect_calls<'a>(v: &'a Val, out: &mut Vec<(&'a str, &'a [Val])>) {
    match v {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(h) = &items[0] {
                // Lambdas and `case` branches bind names of their own; a call
                // inside them could be misread against the clause parameters,
                // so contract checking stays out of them (conservative).
                if &**h == "quote" || &**h == "lambda" || &**h == "case" {
                    return;
                }
                out.push((&h, &items[1..]));
            }
            for it in items.iter() {
                collect_calls(it, out);
            }
        }
        _ => {}
    }
}

impl CallerCtx {
    fn new() -> CallerCtx {
        CallerCtx {
            fname: String::new(),
            params: Vec::new(),
            vars: HashMap::new(),
            p: 0,
            known: vec![Vec::new()],
            opaque: false,
            line: 0,
        }
    }

    fn for_clause(
        fname: &str,
        group: &[&Clause],
        idx: usize,
        contracts: &HashMap<String, &ContractDecl>,
    ) -> CallerCtx {
        let c = group[idx];
        let params = param_names(c).unwrap_or_default();
        let p = params.len();
        let vars = vars_of_names(&params);
        let first_params = param_names(group[0]).unwrap_or_default();
        let fvars = vars_of_names(&first_params);
        let mut parts: Vec<Dnf> = Vec::new();
        let mut opaque = false;
        if let Some(cd) = contracts.get(fname) {
            if let Some(n) = &cd.needs {
                match guard_dnf(n, &fvars, p) {
                    Guard::Dnf(d) => parts.push(d),
                    Guard::Opaque => opaque = true,
                }
            }
        }
        if let Some(g) = &c.guard {
            match guard_dnf(g, &vars, p) {
                Guard::Dnf(d) => parts.push(d),
                Guard::Opaque => opaque = true,
            }
        }
        for j in 0..idx {
            let prior = group[j];
            if param_names(prior).is_none() {
                opaque = true;
                continue;
            }
            match &prior.guard {
                None => {
                    // an unguarded all-var prior clause shadows this one
                    return CallerCtx {
                        fname: fname.to_string(),
                        params,
                        vars,
                        p,
                        known: Vec::new(),
                        opaque: false,
                        line: c.line,
                    };
                }
                Some(g) => {
                    let own = param_names(prior).unwrap();
                    match guard_dnf(g, &vars_of_names(&own), p) {
                        Guard::Dnf(d) => match dnf_negate(&d, p) {
                            Some(nd) => parts.push(nd),
                            None => opaque = true,
                        },
                        Guard::Opaque => opaque = true,
                    }
                }
            }
        }
        let known = parts.iter().fold(Some(vec![Vec::new()]), |acc, part| {
            acc.and_then(|a| dnf_and(&a, part, p))
        });
        let (known, opaque) = match known {
            Some(k) => (k, opaque),
            None => (vec![Vec::new()], true),
        };
        CallerCtx {
            fname: fname.to_string(),
            params,
            vars,
            p,
            known,
            opaque,
            line: c.line,
        }
    }
}

fn fmt_vals(params: &[String], w: &[i64]) -> String {
    let parts: Vec<String> = params
        .iter()
        .zip(w)
        .filter(|(n, _)| !n.is_empty())
        .map(|(n, v)| format!("{} = {}", n, v))
        .collect();
    if parts.is_empty() {
        "the constant arguments".to_string()
    } else {
        parts.join(", ")
    }
}

fn call_text(name: &str, args: &[Val], vars: &HashMap<String, usize>, w: &[i64]) -> String {
    let mut parts = Vec::new();
    for a in args {
        let t = match lin_of(a, vars) {
            Some(Lin { var: Some(i), c }) => {
                let base = w.get(i - 1).copied().unwrap_or(0);
                format!("{}", base.saturating_add(c))
            }
            Some(Lin { var: None, c }) => format!("{}", c),
            None => render_expr(a),
        };
        parts.push(t);
    }
    format!("{}({})", name, parts.join(" "))
}

fn check_call_site(
    ctx: &CallerCtx,
    callee_args: &[Val],
    callee: &ContractDecl,
    callee_params: &[String],
    contracts: &HashMap<String, &ContractDecl>,
    diags: &mut Vec<Diag>,
    emit: bool,
) {
    let Some(needs) = &callee.needs else {
        return;
    };
    let _ = contracts;
    let p = callee_params.len();
    let cvars = vars_of_names(callee_params);
    let nd = match guard_dnf(needs, &cvars, p) {
        Guard::Dnf(d) => d,
        Guard::Opaque => {
            if emit {
                diags.push(Diag {
                    code: "W-CONTRACT-UNPROVEN",
                    line: Some(ctx.line),
                    msg: format!(
                        "cannot check `{}` against the contract of `{}`: its needs `{}` is outside the linear fragment",
                        ctx.fname,
                        callee.name,
                        render_expr(needs)
                    ),
                    hint: "keep needs to comparisons (`>=`, `<=`, `=`, `and`, `or`, `is int`) or rely on --assert".to_string(),
                });
            }
            return;
        }
    };
    // map callee params to caller variables / constants
    let mut map: Vec<(usize, i64)> = Vec::new();
    let mut opaque = ctx.opaque;
    for (k, a) in callee_args.iter().enumerate() {
        if k >= p {
            break;
        }
        match lin_of(a, &ctx.vars) {
            Some(Lin { var: Some(i), c }) => map.push((i, c)),
            Some(Lin { var: None, c }) => map.push((0, c)),
            None => {
                map.push((0, 0));
                opaque = true;
            }
        }
    }
    if map.len() < p {
        opaque = true;
    }
    let Some(nd) = subst_dnf(&nd, &map, ctx.p) else {
        return;
    };
    if opaque {
        if emit {
            diags.push(Diag {
                code: "W-CONTRACT-UNPROVEN",
                line: Some(ctx.line),
                msg: format!(
                    "cannot prove `needs` of `{}` at this call from the guards in scope",
                    callee.name
                ),
                hint: format!(
                    "make the guards linear (`n >= 0`), add a contract to `{}`, or check at runtime with --assert",
                    ctx.fname
                ),
            });
        }
        return;
    }
    let Some(neg) = dnf_negate(&nd, ctx.p) else {
        return;
    };
    let Some(counter) = dnf_and(&ctx.known, &neg, ctx.p) else {
        return;
    };
    if let Some(cube) = counter.first() {
        if emit {
            let w = cube_witness(cube, ctx.p).unwrap_or_else(|| vec![0; ctx.p]);
            let call = call_text(&callee.name, callee_args, &ctx.vars, &w);
            diags.push(Diag {
                code: "E-CONTRACT",
                line: Some(ctx.line),
                msg: format!(
                    "call `{}` violates `contract {}`: needs `{}` — counterexample: {}",
                    call,
                    callee.name,
                    render_expr(needs),
                    fmt_vals(&ctx.params, &w)
                ),
                hint: format!(
                    "guard the call (`when ...`) or strengthen the caller's `needs` so it implies `{}`",
                    render_expr(needs)
                ),
            });
        }
    }
}

/// Static contract checks (needs at call sites, ensures by weak precondition
/// on simple bodies).  `emit` controls diagnostics; the status map is always
/// computed (it feeds `check --json`).
pub fn check_contracts(
    program: &Program,
    decls: &[ContractDecl],
    emit: bool,
) -> (HashMap<String, &'static str>, Vec<Diag>) {
    let cmap = contract_map(decls);
    let mut diags: Vec<Diag> = Vec::new();
    // groups in source order
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&Clause>> = HashMap::new();
    for item in &program.items {
        if let Item::Clause(c) = item {
            let n = c.name.to_string();
            if !groups.contains_key(&n) {
                order.push(n.clone());
            }
            groups.entry(n).or_default().push(c);
        }
    }
    // orphan / duplicate contracts
    if emit {
        for d in decls {
            match groups.get(&d.name) {
                None => diags.push(Diag {
                    code: "W-CONTRACT-UNPROVEN",
                    line: Some(d.line),
                    msg: format!("contract for `{}`, but no clause defines it", d.name),
                    hint: "define the function or delete the contract".to_string(),
                }),
                Some(cls) if param_names(cls[0]).is_none() => diags.push(Diag {
                    code: "W-CONTRACT-UNPROVEN",
                    line: Some(d.line),
                    msg: format!(
                        "contract of `{}` is not checked: the head has structural patterns",
                        d.name
                    ),
                    hint: "contracts are checked for variable/wildcard heads".to_string(),
                }),
                _ => {}
            }
        }
    }
    // status map: needs-status is unknown unless a simple check applies;
    // ensures is proven only when every clause body is affine and the wp holds.
    let mut status: HashMap<String, &'static str> = HashMap::new();
    for name in &order {
        let Some(cd) = cmap.get(name) else {
            continue;
        };
        let Some(es) = &cd.ensures else {
            status.insert(name.clone(), "unproven");
            continue;
        };
        let cls = &groups[name];
        let Some(params) = param_names(cls[0]) else {
            status.insert(name.clone(), "unproven");
            continue;
        };
        let p = params.len();
        let q = p + 1; // + result
        let mut evars = vars_of_names(&params);
        evars.insert("result".to_string(), q);
        let ed = match guard_dnf(es, &evars, q) {
            Guard::Dnf(d) => d,
            Guard::Opaque => {
                status.insert(name.clone(), "unproven");
                continue;
            }
        };
        let mut any_failed = false;
        let mut all_proven = true;
        let first_names = param_names(cls[0]).unwrap_or_default();
        let fvars = vars_of_names(&first_names);
        // assumptions shared by every clause: the function's own `needs`
        let mut base_parts: Vec<Dnf> = Vec::new();
        let mut base_opaque = false;
        if let Some(n) = &cd.needs {
            match guard_dnf(n, &fvars, p) {
                Guard::Dnf(d) => base_parts.push(d),
                Guard::Opaque => base_opaque = true,
            }
        }
        for (idx, c) in cls.iter().enumerate() {
            let own = param_names(c).unwrap();
            let vars = vars_of_names(&own);
            let Some(body) = lin_of(&c.body, &vars) else {
                all_proven = false;
                continue;
            };
            let mut parts = base_parts.clone();
            let mut opaque = base_opaque;
            if let Some(g) = &c.guard {
                match guard_dnf(g, &vars, p) {
                    Guard::Dnf(d) => parts.push(d),
                    Guard::Opaque => opaque = true,
                }
            }
            let mut shadowed = false;
            for j in 0..idx {
                let prior = cls[j];
                let Some(pn) = param_names(prior) else {
                    opaque = true;
                    continue;
                };
                match &prior.guard {
                    None => {
                        shadowed = true;
                        break;
                    }
                    Some(g) => match guard_dnf(g, &vars_of_names(&pn), p) {
                        Guard::Dnf(d) => match dnf_negate(&d, p) {
                            Some(nd) => parts.push(nd),
                            None => opaque = true,
                        },
                        Guard::Opaque => opaque = true,
                    },
                }
            }
            if shadowed {
                continue; // an earlier unguarded clause always wins
            }
            if opaque {
                all_proven = false;
                continue;
            }
            let g = match parts.iter().fold(Some(vec![Vec::new()]), |acc, part| {
                acc.and_then(|a| dnf_and(&a, part, p))
            }) {
                Some(g) => g,
                None => {
                    all_proven = false;
                    continue;
                }
            };
            // substitute result := body (an affine function of the parameters)
            let bmap: Vec<(usize, i64)> = (1..=q)
                .map(|v| {
                    if v == q {
                        (body.var.unwrap_or(0), body.c)
                    } else {
                        (v, 0)
                    }
                })
                .collect();
            let Some(esub) = subst_dnf(&ed, &bmap, q) else {
                all_proven = false;
                continue;
            };
            let Some(neg) = dnf_negate(&esub, q) else {
                all_proven = false;
                continue;
            };
            let Some(counter) = dnf_and(&g, &neg, q) else {
                all_proven = false;
                continue;
            };
            if let Some(cube) = counter.first() {
                any_failed = true;
                all_proven = false;
                if emit {
                    let wfull = cube_witness(cube, q).unwrap_or_else(|| vec![0; q]);
                    let w = wfull[..p.min(wfull.len())].to_vec();
                    let w = if w.len() < p { vec![0; p] } else { w };
                    let rv = body
                        .var
                        .map(|i| w.get(i - 1).copied().unwrap_or(0) + body.c)
                        .unwrap_or(body.c);
                    diags.push(Diag {
                        code: "E-CONTRACT",
                        line: Some(c.line),
                        msg: format!(
                            "clause of `{}` does not establish ensures `{}`: with {} it returns {}",
                            name,
                            render_expr(es),
                            fmt_vals(&params, &w),
                            rv
                        ),
                        hint: "strengthen the guard of this clause or the contract's `ensures`"
                            .to_string(),
                    });
                }
            }
        }
        status.insert(
            name.clone(),
            if any_failed {
                "failed"
            } else if all_proven {
                "proven"
            } else {
                "unproven"
            },
        );
    }
    // needs at call sites
    for name in &order {
        let cls = &groups[name];
        for (idx, c) in cls.iter().enumerate() {
            if param_names(c).is_none() {
                continue;
            }
            let ctx = CallerCtx::for_clause(name, cls, idx, &cmap);
            if ctx.known.is_empty() {
                continue; // shadowed clause
            }
            let mut calls: Vec<(&str, &[Val])> = Vec::new();
            collect_calls(&c.body, &mut calls);
            for (h, args) in calls {
                let Some(callee) = cmap.get(h) else {
                    continue;
                };
                let Some(cparams) = groups
                    .get(h)
                    .and_then(|g| g.first())
                    .and_then(|cl| param_names(cl))
                else {
                    continue;
                };
                check_call_site(&ctx, args, callee, &cparams, &cmap, &mut diags, emit);
            }
        }
    }
    // top-level calls (bindings and expression statements)
    for item in &program.items {
        let expr = match item {
            Item::Binding { body, line, .. } => (body, *line),
            Item::Expr(e) => (e, 0),
            _ => continue,
        };
        let ctx = CallerCtx {
            fname: "<top-level>".to_string(),
            line: expr.1,
            ..CallerCtx::new()
        };
        let mut calls: Vec<(&str, &[Val])> = Vec::new();
        collect_calls(expr.0, &mut calls);
        for (h, args) in calls {
            let Some(callee) = cmap.get(h) else {
                continue;
            };
            let Some(cparams) = groups
                .get(h)
                .and_then(|g| g.first())
                .and_then(|cl| param_names(cl))
            else {
                continue;
            };
            check_call_site(&ctx, args, callee, &cparams, &cmap, &mut diags, emit);
        }
    }
    (status, diags)
}

/// Which parameters are provably `>= 0` under a `needs` formula.  Used by
/// size-change graphs to justify `x / 2` as a strict descent.
pub fn params_nonneg(needs: &Val, names: &[String], p: usize) -> Option<Vec<bool>> {
    let vars = vars_of_names(names);
    let d = match guard_dnf(needs, &vars, p) {
        Guard::Dnf(d) => d,
        Guard::Opaque => return None,
    };
    let mut out = vec![false; p];
    for v in 1..=p {
        let mut all = !d.is_empty();
        for cube in &d {
            let mut test = cube.clone();
            test.push(Atom { i: v, j: 0, k: -1 }); // x_v <= -1
            if cube_sat(&test, p) {
                all = false;
                break;
            }
        }
        out[v - 1] = all;
    }
    Some(out)
}

/// `ensures`/`needs` text for the JSON profile.
pub fn contract_text(
    needs: Option<&Val>,
    ensures: Option<&Val>,
) -> (Option<String>, Option<String>) {
    (needs.map(render_expr), ensures.map(render_expr))
}
