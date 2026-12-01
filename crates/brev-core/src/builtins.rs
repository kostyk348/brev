//! Primitive table: name, arity, effect capability.
//!
//! The table is the single source of truth for two consumers: the evaluator
//! (call + capability gate) and the static checker (arity / undeclared effect).
//! Adding a primitive means adding one row here and one arm in `eval::call_builtin`.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cap {
    Pure,
    Fs,
    Time,
    Rand,
    Env,
    Proc,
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
        }
    }
    pub fn from_key(k: &str) -> Option<Cap> {
        Some(match k {
            "fs" => Cap::Fs,
            "time" => Cap::Time,
            "rand" => Cap::Rand,
            "env" => Cap::Env,
            "proc" => Cap::Proc,
            _ => return None,
        })
    }
    /// Every capability an agent could be granted, for `brev caps` / docs.
    pub fn all() -> [Cap; 5] {
        [Cap::Fs, Cap::Proc, Cap::Time, Cap::Rand, Cap::Env]
    }
}

pub struct BuiltinDef {
    pub name: &'static str,
    /// `None` = variadic, some = exact arity.
    pub arity: Option<u8>,
    pub cap: Cap,
}

const fn b(name: &'static str, arity: Option<u8>, cap: Cap) -> BuiltinDef {
    BuiltinDef { name, arity, cap }
}

pub const BUILTINS: &[BuiltinDef] = &[
    // arithmetic
    b("+", None, Cap::Pure),
    b("-", None, Cap::Pure),
    b("*", None, Cap::Pure),
    b("/", Some(2), Cap::Pure),
    b("%", Some(2), Cap::Pure),
    // operators are syntax; these are the same functions as values, so
    // `reduce(add 0 xs)` works without a quoting ceremony
    b("add", None, Cap::Pure),
    b("sub", None, Cap::Pure),
    b("mul", None, Cap::Pure),
    b("div", Some(2), Cap::Pure),
    b("mod", Some(2), Cap::Pure),
    // comparison
    b("=", Some(2), Cap::Pure),
    b("<", Some(2), Cap::Pure),
    b(">", Some(2), Cap::Pure),
    b("<=", Some(2), Cap::Pure),
    b(">=", Some(2), Cap::Pure),
    b("eq", Some(2), Cap::Pure),
    b("lt", Some(2), Cap::Pure),
    b("gt", Some(2), Cap::Pure),
    b("le", Some(2), Cap::Pure),
    b("ge", Some(2), Cap::Pure),
    b("not", Some(1), Cap::Pure),
    // lists
    b("len", Some(1), Cap::Pure),
    b("list", None, Cap::Pure),
    b("nth", Some(2), Cap::Pure),
    b("push", Some(2), Cap::Pure),
    b("cons", Some(2), Cap::Pure),
    b("concat", Some(2), Cap::Pure),
    b("rev", Some(1), Cap::Pure),
    b("range", Some(2), Cap::Pure),
    b("map", Some(2), Cap::Pure),
    b("filter", Some(2), Cap::Pure),
    b("reduce", Some(3), Cap::Pure),
    // dictionaries and JSON (no dependencies)
    b("dict", None, Cap::Pure),
    b("get", Some(2), Cap::Pure),
    b("set", Some(3), Cap::Pure),
    b("has", Some(2), Cap::Pure),
    b("del", Some(2), Cap::Pure),
    b("keys", Some(1), Cap::Pure),
    b("vals", Some(1), Cap::Pure),
    b("json_parse", Some(1), Cap::Pure),
    b("json_print", Some(1), Cap::Pure),
    // error containment: `attempt` returns a map, `try` calls a handler
    b("attempt", Some(1), Cap::Pure),
    b("try", Some(2), Cap::Pure),
    // strings
    b("str", None, Cap::Pure),
    b("join", Some(2), Cap::Pure),
    b("split", Some(2), Cap::Pure),
    b("upper", Some(1), Cap::Pure),
    b("lower", Some(1), Cap::Pure),
    b("trim", Some(1), Cap::Pure),
    b("format", None, Cap::Pure),
    // M3: повседневная арифметика над списками и строками
    b("min", Some(1), Cap::Pure),
    b("max", Some(1), Cap::Pure),
    b("abs", Some(1), Cap::Pure),
    b("round", Some(1), Cap::Pure),
    b("floor", Some(1), Cap::Pure),
    b("ceil", Some(1), Cap::Pure),
    b("sort", Some(1), Cap::Pure),
    b("contains?", Some(2), Cap::Pure),
    b("starts?", Some(2), Cap::Pure),
    b("ends?", Some(2), Cap::Pure),
    b("slice", Some(3), Cap::Pure),
    b("repeat", Some(2), Cap::Pure),
    b("index_of", Some(2), Cap::Pure),
    // regex без зависимостей: свой матчер (M3, текстовый клей вместо Python)
    b("matches?", Some(2), Cap::Pure),
    b("find", Some(2), Cap::Pure),
    b("find_all", Some(2), Cap::Pure),
    b("replace", Some(3), Cap::Pure),
    // output
    b("prn", None, Cap::Pure),
    b("println", None, Cap::Pure),
    b("print", Some(1), Cap::Pure),
    // reflection / meta
    b("type", Some(1), Cap::Pure),
    b("eval", Some(1), Cap::Pure),
    b("int", Some(1), Cap::Pure),
    b("float", Some(1), Cap::Pure),
    b("error", Some(1), Cap::Pure),
    // effects (gated)
    b("read", Some(1), Cap::Fs),
    // M2c: пути и каталоги — то, из чего состоит bash-скрипт
    b("load", Some(1), Cap::Fs),
    b("ls", Some(1), Cap::Fs),
    b("glob", Some(1), Cap::Fs),
    b("exists?", Some(1), Cap::Fs),
    b("is_dir?", Some(1), Cap::Fs),
    b("is_file?", Some(1), Cap::Fs),
    b("mkdir", Some(1), Cap::Fs),
    b("size", Some(1), Cap::Fs),
    b("basename", Some(1), Cap::Fs),
    b("dirname", Some(1), Cap::Fs),
    b("path_join", None, Cap::Fs),
    b("ext", Some(1), Cap::Fs),
    b("write", Some(2), Cap::Fs),
    b("exec", None, Cap::Proc),
    b("now", Some(0), Cap::Time),
    b("rand", Some(0), Cap::Rand),
    b("env", Some(1), Cap::Env),
    b("args", Some(0), Cap::Env),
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
}
