//! Pinned semantics for W1-fixes defects 3 and 4 (RESEARCH-ecosystem §1).
//!
//! Defect 3 — `attempt`: fixed in W2. Both branches now return the same
//! symmetric map shape: success `{ok: v}`, failure `{err: e, code: kind}`.
//!
//! Defect 4 — integer division: `1 / 3 → 0` is real, deliberate Rust-style
//! semantics (truncate toward zero, no auto-promotion). The semantics is
//! NOT changed; it is pinned by these tests and documented in
//! docs/SYNTAX.md («Деление и остаток»).

use brev_core::value::{Scope, Val};
use brev_core::{run_source, Error, Vm};

fn run(src: &str) -> Result<Val, Error> {
    let mut vm = Vm::new();
    let env = Scope::child(None);
    run_source(&mut vm, src, &env)
}

fn is_bool(v: &Val, want: bool) -> bool {
    matches!(v, Val::Bool(b) if *b == want)
}

fn as_int(v: &Val) -> Option<i64> {
    match v {
        Val::Int(i) => Some(*i),
        _ => None,
    }
}

fn as_str(v: &Val) -> Option<&str> {
    match v {
        Val::Str(s) => Some(&**s),
        _ => None,
    }
}

fn as_flt(v: &Val) -> Option<f64> {
    match v {
        Val::Flt(f) => Some(*f),
        _ => None,
    }
}

// ---------------------------------------------------------------- division

#[test]
fn integer_division_truncates_toward_zero() {
    assert_eq!(as_int(&run("1 / 3.").unwrap()), Some(0));
    assert_eq!(as_int(&run("3 / 2.").unwrap()), Some(1));
    assert_eq!(as_int(&run("-7 / 2.").unwrap()), Some(-3));
    assert_eq!(as_int(&run("7 / -2.").unwrap()), Some(-3));
    // the named form behaves the same
    assert_eq!(as_int(&run("div(1 3).").unwrap()), Some(0));
    assert_eq!(as_int(&run("div(-7 2).").unwrap()), Some(-3));
}

#[test]
fn any_float_operand_gives_float_division() {
    let third = 1.0 / 3.0;
    let f = as_flt(&run("1.0 / 3.").unwrap()).unwrap();
    assert!((f - third).abs() < 1e-12, "{f}");
    let f = as_flt(&run("1 / 3.0.").unwrap()).unwrap();
    assert!((f - third).abs() < 1e-12, "{f}");
    let f = as_flt(&run("float(1) / 3.").unwrap()).unwrap();
    assert!((f - third).abs() < 1e-12, "{f}");
}

#[test]
fn remainder_takes_the_dividend_sign() {
    assert_eq!(as_int(&run("7 % 2.").unwrap()), Some(1));
    assert_eq!(as_int(&run("-7 % 2.").unwrap()), Some(-1));
    assert_eq!(as_flt(&run("7.0 % 2.").unwrap()).unwrap(), 1.0);
}

#[test]
fn division_by_zero_is_a_catchable_runtime_error() {
    let e = run("1 / 0.").unwrap_err();
    assert_eq!(e.kind.code(), "E-RUNTIME");
    let e = run("7 % 0.").unwrap_err();
    assert_eq!(e.kind.code(), "E-RUNTIME");
    // and `attempt` contains it (unlike capability denials)
    let code = run("r = attempt(\\() 1 / 0).\nget(\"code\" r).").unwrap();
    assert_eq!(as_str(&code), Some("E-RUNTIME"));
}

// ----------------------------------------------------------------- attempt

#[test]
fn attempt_is_symmetric() {
    // Symmetry fix: success is {ok: v}, failure is {err: e, code: ...}; both
    // branches carry the same shape so `has("err" r)` is the failure test.
    let ok = run("r = attempt(\\() 42).\nhas(\"ok\" r).").unwrap();
    assert!(is_bool(&ok, true), "{ok:?}");
    let v = run("r = attempt(\\() 42).\nget(\"ok\" r).").unwrap();
    assert_eq!(as_int(&v), Some(42));
    let no_err = run("r = attempt(\\() 42).\nhas(\"err\" r).").unwrap();
    assert!(is_bool(&no_err, false), "{no_err:?}");

    let no_ok = run("r = attempt(\\() 1 / 0).\nhas(\"ok\" r).").unwrap();
    assert!(is_bool(&no_ok, false), "{no_ok:?}");
    let has_err = run("r = attempt(\\() 1 / 0).\nhas(\"err\" r).").unwrap();
    assert!(is_bool(&has_err, true), "{has_err:?}");
    let msg = run("r = attempt(\\() 1 / 0).\nget(\"err\" r).").unwrap();
    assert!(as_str(&msg).is_some(), "{msg:?}");
    let code = run("r = attempt(\\() 1 / 0).\nget(\"code\" r).").unwrap();
    assert_eq!(as_str(&code), Some("E-RUNTIME"));

    // IO errors are catchable; capability denials are not (verified above
    // by `caps` staying out of this file except where needed).
    let src = "caps(:fs).\nr = attempt(\\() read(\"definitely-missing-file\")).\nhas(\"err\" r).";
    let caught = run(src).unwrap();
    assert!(is_bool(&caught, true), "{caught:?}");
}

#[test]
fn attempt_symmetric_target_contract() {
    // RFC-full-language W1: both branches return the same form —
    // success {ok: v}, failure {err: e, code: ...}.
    let ok = run("r = attempt(\\() 42).\nget(\"ok\" r).").unwrap();
    assert_eq!(as_int(&ok), Some(42));
    let err = run("r = attempt(\\() 1 / 0).\nhas(\"err\" r).").unwrap();
    assert!(is_bool(&err, true), "{err:?}");
    let msg = run("r = attempt(\\() 1 / 0).\nget(\"err\" r).").unwrap();
    assert!(as_str(&msg).is_some(), "{msg:?}");
    let code = run("r = attempt(\\() 1 / 0).\nget(\"code\" r).").unwrap();
    assert_eq!(as_str(&code), Some("E-RUNTIME"));
}

// ---------------------------------------------------------------- W7: memory cap

fn run_capped(src: &str, max_alloc: u64, tree: bool) -> Result<Val, Error> {
    let mut vm = Vm::new();
    vm.max_alloc = max_alloc;
    vm.vm_disabled = tree;
    let env = Scope::child(None);
    run_source(&mut vm, src, &env)
}

fn assert_e_limit_both_paths(src: &str) {
    for tree in [false, true] {
        let e = run_capped(src, 4096, tree).expect_err("должен быть E-LIMIT");
        assert_eq!(e.kind.code(), "E-LIMIT", "tree={tree}: {e}");
        assert!(
            e.msg.contains("memory budget exceeded"),
            "tree={tree}: {}",
            e.msg
        );
        assert!(e.hint.as_deref().unwrap_or("").contains("--max-alloc"));
    }
}

#[test]
fn alloc_cap_stops_string_doubling_on_vm_and_tree() {
    // Fuel alone would let this run for millions of steps while the string
    // doubles; the allocation budget fires cleanly on both execution paths.
    assert_e_limit_both_paths("grow(s) = grow(s + s). grow(\"x\").");
}

#[test]
fn alloc_cap_stops_list_growth_on_vm_and_tree() {
    assert_e_limit_both_paths("grow(xs) = grow(push(xs \"x\")). grow(list()).");
}

#[test]
fn alloc_cap_rejects_a_single_huge_request_before_allocating() {
    assert_e_limit_both_paths("repeat(\"x\" 100000000).");
    assert_e_limit_both_paths("range(0 1000000).");
    assert_e_limit_both_paths("s = \"0123456789\". repeat(s 1000000).");
}

#[test]
fn alloc_cap_is_not_catchable_by_attempt() {
    for tree in [false, true] {
        let src = "grow(xs) = grow(push(xs \"x\")). g = attempt(\\() grow(list())). g.";
        let e = run_capped(src, 4096, tree).expect_err("E-LIMIT не ловится");
        assert_eq!(e.kind.code(), "E-LIMIT", "tree={tree}: {e}");
    }
}

#[test]
fn alloc_cap_zero_means_unlimited() {
    let ok = run_capped("len(repeat(\"x\" 100000)).", 0, false).unwrap();
    assert_eq!(as_int(&ok), Some(100000));
    let tiny = run_capped("len(repeat(\"x\" 100000)).", 4096, false).unwrap_err();
    assert_eq!(tiny.kind.code(), "E-LIMIT");
}

#[test]
fn read_only_lookups_do_not_spend_the_allocation_budget() {
    // W11: `get`/`nth` return shared existing values, so they are not charged
    // as fresh allocations. Before the fix, 500 lookups of a 1000-byte string
    // burned ~1 MB and tripped a 40 KB cap; ranges alone stay well under it.
    let src = "d = dict(\"s\" repeat(\"x\" 1000)).\n\
               ys = list(repeat(\"x\" 1000) repeat(\"x\" 1000)).\n\
               a = reduce(\\(acc i) acc + len(get(\"s\" d)), 0, range(0 500)).\n\
               b = reduce(\\(acc i) acc + len(nth(ys 0)), 0, range(0 500)).\n\
               a + b.";
    for tree in [false, true] {
        let v =
            run_capped(src, 40_000, tree).unwrap_or_else(|e| panic!("tree={tree}: unexpected {e}"));
        assert_eq!(as_int(&v), Some(1_000_000), "tree={tree}");
    }
}
