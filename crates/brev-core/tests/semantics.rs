//! Pinned semantics for W1-fixes defects 3 and 4 (RESEARCH-ecosystem §1).
//!
//! Defect 3 — `attempt`: the two branches are asymmetric in the shipped
//! runtime. The fix is a one-arm change in `eval.rs` (`"attempt" =>` match),
//! which belongs to another wave, so the *current* behavior is pinned here
//! and the symmetric target contract sits next to it, `#[ignore]`d until
//! the eval.rs owner lands the change.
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
fn attempt_shapes_pinned_before_the_symmetry_fix() {
    // Defect 3, actual behavior: success is the value under "ok"; failure
    // is a map WITHOUT "ok" carrying "error" and "code" — so `has("ok" r)`
    // works as a success predicate only by accident of asymmetry.
    let ok = run("r = attempt(\\() 42).\nhas(\"ok\" r).").unwrap();
    assert!(is_bool(&ok, true), "{ok:?}");
    let v = run("r = attempt(\\() 42).\nget(\"ok\" r).").unwrap();
    assert_eq!(as_int(&v), Some(42));

    let no_ok = run("r = attempt(\\() 1 / 0).\nhas(\"ok\" r).").unwrap();
    assert!(is_bool(&no_ok, false), "{no_ok:?}");
    let code = run("r = attempt(\\() 1 / 0).\nget(\"code\" r).").unwrap();
    assert_eq!(as_str(&code), Some("E-RUNTIME"));

    // IO errors are catchable; capability denials are not (verified above
    // by `caps` staying out of this file except where needed).
    let src = "caps(:fs).\nr = attempt(\\() read(\"definitely-missing-file\")).\nhas(\"error\" r).";
    let caught = run(src).unwrap();
    assert!(is_bool(&caught, true), "{caught:?}");
}

#[test]
#[ignore = "defect 3 fix lives in eval.rs (\"attempt\" arm, owned by another wave); un-ignore and flip attempt_shapes_pinned_before_the_symmetry_fix when it lands"]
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
