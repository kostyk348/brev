//! Primitive table: name, arity, effect capability, type signature.
//!
//! The table is the single source of truth for three consumers: the evaluator
//! (call + capability gate), the static checker (arity / undeclared effect) and
//! the type inference (W3: one `Sig` per primitive, no handwritten arms).
//! Adding a primitive means adding one row here and one arm in `eval::call_builtin`.

use crate::infer::{DynSrc, Ty};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cap {
    Pure,
    Fs,
    Time,
    Rand,
    Env,
    Proc,
    Net,
}

impl Cap {
    pub fn bit(self) -> u32 {
        match self {
            Cap::Pure => 0,
            Cap::Fs => 1 << 0,
            Cap::Time => 1 << 1,
            Cap::Rand => 1 << 2,
            Cap::Env => 1 << 3,
            Cap::Proc => 1 << 4,
            Cap::Net => 1 << 5,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Cap::Pure => "",
            Cap::Fs => "fs",
            Cap::Time => "time",
            Cap::Rand => "rand",
            Cap::Env => "env",
            Cap::Proc => "proc",
            Cap::Net => "net",
        }
    }
    pub fn from_key(k: &str) -> Option<Cap> {
        Some(match k {
            "fs" => Cap::Fs,
            "time" => Cap::Time,
            "rand" => Cap::Rand,
            "env" => Cap::Env,
            "proc" => Cap::Proc,
            "net" => Cap::Net,
            _ => return None,
        })
    }
    /// Every capability an agent could be granted, for `brev caps` / docs.
    pub fn all() -> [Cap; 6] {
        [Cap::Fs, Cap::Proc, Cap::Time, Cap::Rand, Cap::Env, Cap::Net]
    }
}

/// One overload branch: `params -> result`. Resolved at a call site by the
/// left argument (W3: `+`, `<` are data, not handwritten arms in infer).
#[derive(Clone, Debug, PartialEq)]
pub struct Overload {
    pub params: Vec<Ty>,
    pub result: Ty,
}

/// Static type signature of a primitive. `qvars` are the quantified type
/// variables (`∀qvars. params → result`), instantiated fresh at every call by
/// the same `instantiate` used for user clauses. `overloads` non-empty selects
/// by the left argument; `variadic` marks the trailing argument type for
/// variadic primitives (`list`, `format`, `exec`, ...).
#[derive(Clone, Debug, PartialEq)]
pub struct Sig {
    pub params: Vec<Ty>,
    pub result: Ty,
    pub qvars: Vec<u32>,
    pub overloads: Vec<Overload>,
    pub variadic: Option<Box<Ty>>,
}

impl Sig {
    pub fn simple(params: Vec<Ty>, result: Ty) -> Sig {
        Sig {
            params,
            result,
            qvars: Vec::new(),
            overloads: Vec::new(),
            variadic: None,
        }
    }
    pub fn poly(qvars: &[u32], params: Vec<Ty>, result: Ty) -> Sig {
        Sig {
            params,
            result,
            qvars: qvars.to_vec(),
            overloads: Vec::new(),
            variadic: None,
        }
    }
    pub fn over(overloads: Vec<Overload>, qvars: &[u32]) -> Sig {
        Sig {
            params: Vec::new(),
            result: Ty::Dyn(DynSrc::Unknown),
            qvars: qvars.to_vec(),
            overloads,
            variadic: None,
        }
    }
    pub fn variadic(leading: Vec<Ty>, rest: Ty, result: Ty, qvars: &[u32]) -> Sig {
        Sig {
            params: leading,
            result,
            qvars: qvars.to_vec(),
            overloads: Vec::new(),
            variadic: Some(Box::new(rest)),
        }
    }
}

pub struct BuiltinDef {
    pub name: &'static str,
    /// `None` = variadic, some = exact arity.
    pub arity: Option<u8>,
    pub cap: Cap,
    /// Signature builder, called once per inference use (keeps the table static
    /// with zero dependencies: `Ty` owns vectors/boxes, so it cannot be `const`).
    pub sig: fn() -> Sig,
}

impl BuiltinDef {
    pub fn signature(&self) -> Sig {
        (self.sig)()
    }
}

const fn b(name: &'static str, arity: Option<u8>, cap: Cap, sig: fn() -> Sig) -> BuiltinDef {
    BuiltinDef {
        name,
        arity,
        cap,
        sig,
    }
}

// --- signature helpers (non-capturing closures build owned Ty values) ---

fn v(i: u32) -> Ty {
    Ty::Var(crate::infer::QVAR_BASE + i)
}
fn i() -> Ty {
    Ty::Int
}
fn f() -> Ty {
    Ty::Flt
}
fn s() -> Ty {
    Ty::Str
}
fn b_() -> Ty {
    Ty::Bool
}
fn n() -> Ty {
    Ty::Num
}
fn list(t: Ty) -> Ty {
    Ty::List(Box::new(t))
}
fn u(alts: Vec<Ty>) -> Ty {
    Ty::Union(alts)
}
fn dyn_() -> Ty {
    Ty::Dyn(DynSrc::Unknown)
}
fn fn1(a: Ty, r: Ty) -> Ty {
    Ty::Fun(vec![a], Box::new(r))
}
fn fn2(a: Ty, b: Ty, r: Ty) -> Ty {
    Ty::Fun(vec![a, b], Box::new(r))
}
fn ov(params: &[Ty], result: Ty) -> Overload {
    Overload {
        params: params.to_vec(),
        result,
    }
}

fn cmp_overloads() -> Vec<Overload> {
    vec![ov(&[n(), n()], b_()), ov(&[s(), s()], b_())]
}

pub const BUILTINS: &[BuiltinDef] = &[
    // arithmetic — overload `+` by the left argument: number branch or string branch
    b("+", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n()), ov(&[s(), s()], s())], &[])
    }),
    b("-", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n()), ov(&[n()], n())], &[])
    }),
    b("*", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    b("/", Some(2), Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    b("%", Some(2), Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    // operators are syntax; these are the same functions as values, so
    // `reduce(add 0 xs)` works without a quoting ceremony
    b("add", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    b("sub", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n()), ov(&[n()], n())], &[])
    }),
    b("mul", None, Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    b("div", Some(2), Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    b("mod", Some(2), Cap::Pure, || {
        Sig::over(vec![ov(&[n(), n()], n())], &[])
    }),
    // comparison — equality is generic over one type, ordering overloads by left
    b("=", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![v(0), v(0)], b_())
    }),
    b("<", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b(">", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("<=", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b(">=", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("eq", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![v(0), v(0)], b_())
    }),
    b("lt", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("gt", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("le", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("ge", Some(2), Cap::Pure, || Sig::over(cmp_overloads(), &[])),
    b("not", Some(1), Cap::Pure, || Sig::simple(vec![b_()], b_())),
    // lists
    b("len", Some(1), Cap::Pure, || {
        Sig::poly(&[0], vec![u(vec![list(v(0)), Ty::Dict, s()])], i())
    }),
    b("list", None, Cap::Pure, || {
        Sig::variadic(vec![], v(0), list(v(0)), &[0])
    }),
    b("nth", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![u(vec![list(v(0)), s()]), i()], v(0))
    }),
    b("push", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![list(v(0)), v(0)], list(v(0)))
    }),
    b("cons", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![v(0), list(v(0))], list(v(0)))
    }),
    b("concat", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![list(v(0)), list(v(0))], list(v(0)))
    }),
    b("rev", Some(1), Cap::Pure, || {
        Sig::over(vec![ov(&[list(v(0))], list(v(0))), ov(&[s()], s())], &[0])
    }),
    b("range", Some(2), Cap::Pure, || {
        Sig::simple(vec![i(), i()], list(i()))
    }),
    b("map", Some(2), Cap::Pure, || {
        Sig::poly(&[0, 1], vec![fn1(v(0), v(1)), list(v(0))], list(v(1)))
    }),
    b("filter", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![fn1(v(0), b_()), list(v(0))], list(v(0)))
    }),
    b("reduce", Some(3), Cap::Pure, || {
        Sig::poly(&[0, 1], vec![fn2(v(0), v(1), v(0)), v(0), list(v(1))], v(0))
    }),
    // dictionaries and JSON (no dependencies)
    b("dict", None, Cap::Pure, || {
        Sig::variadic(vec![], dyn_(), Ty::Dict, &[])
    }),
    b("get", Some(2), Cap::Pure, || {
        Sig::simple(vec![dyn_(), Ty::Dict], dyn_())
    }),
    b("set", Some(3), Cap::Pure, || {
        Sig::simple(vec![dyn_(), dyn_(), Ty::Dict], Ty::Dict)
    }),
    b("has", Some(2), Cap::Pure, || {
        Sig::simple(vec![dyn_(), Ty::Dict], b_())
    }),
    b("del", Some(2), Cap::Pure, || {
        Sig::simple(vec![dyn_(), Ty::Dict], Ty::Dict)
    }),
    b("keys", Some(1), Cap::Pure, || {
        Sig::simple(vec![Ty::Dict], list(s()))
    }),
    b("vals", Some(1), Cap::Pure, || {
        Sig::simple(vec![Ty::Dict], list(dyn_()))
    }),
    b("json_parse", Some(1), Cap::Pure, || {
        Sig::simple(vec![s()], Ty::Dyn(DynSrc::Json))
    }),
    b("json_print", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], s())
    }),
    // error containment: `attempt` returns a map, `try` calls a handler
    b("attempt", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], dyn_())
    }),
    b("try", Some(2), Cap::Pure, || {
        Sig::simple(vec![dyn_(), dyn_()], dyn_())
    }),
    // strings
    b("str", None, Cap::Pure, || {
        Sig::variadic(vec![], dyn_(), s(), &[])
    }),
    b("join", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), list(dyn_())], s())
    }),
    b("split", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], list(s()))
    }),
    b("upper", Some(1), Cap::Pure, || Sig::simple(vec![s()], s())),
    b("lower", Some(1), Cap::Pure, || Sig::simple(vec![s()], s())),
    b("trim", Some(1), Cap::Pure, || Sig::simple(vec![s()], s())),
    b("format", None, Cap::Pure, || {
        Sig::variadic(vec![s()], dyn_(), s(), &[])
    }),
    // M3: повседневная арифметика над списками и строками
    b("min", Some(1), Cap::Pure, || {
        Sig::simple(vec![list(n())], n())
    }),
    b("max", Some(1), Cap::Pure, || {
        Sig::simple(vec![list(n())], n())
    }),
    b("abs", Some(1), Cap::Pure, || Sig::simple(vec![n()], n())),
    b("round", Some(1), Cap::Pure, || Sig::simple(vec![n()], i())),
    b("floor", Some(1), Cap::Pure, || Sig::simple(vec![n()], i())),
    b("ceil", Some(1), Cap::Pure, || Sig::simple(vec![n()], i())),
    b("sort", Some(1), Cap::Pure, || {
        Sig::poly(&[0], vec![list(v(0))], list(v(0)))
    }),
    b("contains?", Some(2), Cap::Pure, || {
        Sig::poly(&[0], vec![v(0), u(vec![list(v(0)), s()])], b_())
    }),
    b("starts?", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], b_())
    }),
    b("ends?", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], b_())
    }),
    b("slice", Some(3), Cap::Pure, || {
        Sig::over(
            vec![
                ov(&[list(v(0)), i(), i()], list(v(0))),
                ov(&[s(), i(), i()], s()),
            ],
            &[0],
        )
    }),
    b("repeat", Some(2), Cap::Pure, || {
        Sig::over(
            vec![ov(&[s(), n()], s()), ov(&[list(v(0)), n()], list(v(0)))],
            &[0],
        )
    }),
    b("index_of", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], i())
    }),
    // regex без зависимостей: свой матчер (M3, текстовый клей вместо Python)
    b("matches?", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], b_())
    }),
    b("find", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], s())
    }),
    b("find_all", Some(2), Cap::Pure, || {
        Sig::simple(vec![s(), s()], list(s()))
    }),
    b("replace", Some(3), Cap::Pure, || {
        Sig::simple(vec![s(), s(), s()], s())
    }),
    // output
    b("prn", None, Cap::Pure, || {
        Sig::variadic(vec![], dyn_(), Ty::Nil, &[])
    }),
    b("println", None, Cap::Pure, || {
        Sig::variadic(vec![], dyn_(), Ty::Nil, &[])
    }),
    b("print", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], Ty::Nil)
    }),
    // reflection / meta
    b("type", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], s())
    }),
    b("eval", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], dyn_())
    }),
    // `is(x :int)` — домен-предикат (W4): `x is int` разворачивается в этот вызов.
    b("is", Some(2), Cap::Pure, || {
        Sig::simple(vec![dyn_(), dyn_()], b_())
    }),
    b("int", Some(1), Cap::Pure, || Sig::simple(vec![dyn_()], i())),
    b("float", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], f())
    }),
    b("error", Some(1), Cap::Pure, || {
        Sig::simple(vec![dyn_()], dyn_())
    }),
    // effects (gated)
    b("read", Some(1), Cap::Fs, || Sig::simple(vec![s()], s())),
    // M2c: пути и каталоги — то, из чего состоит bash-скрипт
    b("load", Some(1), Cap::Fs, || Sig::simple(vec![s()], Ty::Nil)),
    b("ls", Some(1), Cap::Fs, || Sig::simple(vec![s()], list(s()))),
    b("glob", Some(1), Cap::Fs, || {
        Sig::simple(vec![s()], list(s()))
    }),
    b("exists?", Some(1), Cap::Fs, || Sig::simple(vec![s()], b_())),
    b("is_dir?", Some(1), Cap::Fs, || Sig::simple(vec![s()], b_())),
    b("is_file?", Some(1), Cap::Fs, || {
        Sig::simple(vec![s()], b_())
    }),
    b("mkdir", Some(1), Cap::Fs, || {
        Sig::simple(vec![s()], Ty::Nil)
    }),
    b("size", Some(1), Cap::Fs, || Sig::simple(vec![s()], i())),
    b("basename", Some(1), Cap::Fs, || Sig::simple(vec![s()], s())),
    b("dirname", Some(1), Cap::Fs, || Sig::simple(vec![s()], s())),
    b("path_join", None, Cap::Fs, || {
        Sig::variadic(vec![], s(), s(), &[])
    }),
    b("ext", Some(1), Cap::Fs, || Sig::simple(vec![s()], s())),
    b("write", Some(2), Cap::Fs, || {
        Sig::simple(vec![s(), dyn_()], i())
    }),
    b("exec", None, Cap::Proc, || {
        Sig::variadic(vec![], s(), Ty::Dyn(DynSrc::Exec), &[])
    }),
    b("now", Some(0), Cap::Time, || Sig::simple(vec![], i())),
    b("rand", Some(0), Cap::Rand, || Sig::simple(vec![], f())),
    b("env", Some(1), Cap::Env, || {
        Sig::simple(vec![s()], Ty::Dyn(DynSrc::Env))
    }),
    b("args", Some(0), Cap::Env, || Sig::simple(vec![], list(s()))),
    // W5: network — TCP client and HTTP GET, both under caps(:net). The core
    // only talks to the host vtable; the CLI installs a std::net host.
    b("net_connect", None, Cap::Net, || {
        Sig::variadic(vec![s(), i()], i(), i(), &[])
    }),
    b("tcp_send", Some(2), Cap::Net, || {
        Sig::simple(vec![i(), s()], i())
    }),
    b("tcp_recv", Some(2), Cap::Net, || {
        Sig::simple(vec![i(), i()], s())
    }),
    b("tcp_close", Some(1), Cap::Net, || {
        Sig::simple(vec![i()], Ty::Nil)
    }),
    b("http_get", None, Cap::Net, || {
        Sig::variadic(vec![s()], i(), Ty::Dict, &[])
    }),
];

pub fn index_of(name: &str) -> Option<usize> {
    BUILTINS.iter().position(|d| d.name == name)
}

pub fn def(name: &str) -> Option<&'static BuiltinDef> {
    index_of(name).map(|i| &BUILTINS[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for d in BUILTINS {
            assert!(seen.insert(d.name), "duplicate builtin {}", d.name);
        }
    }

    #[test]
    fn pure_primitives_are_marked_pure() {
        assert_eq!(def("map").unwrap().cap, Cap::Pure);
        assert_eq!(def("read").unwrap().cap, Cap::Fs);
    }

    #[test]
    fn every_primitive_has_a_signature() {
        for d in BUILTINS {
            let sig = d.signature();
            assert!(
                !sig.params.is_empty()
                    || !sig.overloads.is_empty()
                    || sig.variadic.is_some()
                    || d.arity == Some(0),
                "`{}` has an empty signature",
                d.name
            );
        }
    }
}
