//! BREV core: a clause-syntax, agent-native language.
//!
//! Module boundaries (see ARCHITECTURE.md):
//! * [`parse`]    — text -> programs (lexer, arity pre-scan, parser). Knows
//!   nothing about values or environments.
//! * [`value`]    — `Val`, `Scope`, `Closure`, clause lists. Knows nothing about
//!   text.
//! * [`builtins`] — primitive table: name, arity, effect capability.
//! * [`eval`]     — clause dispatch, fuel, recursion depth, capabilities, hot reload.
//! * [`check`]    — static diagnostics over programs: unbound names, arity,
//!   undeclared effects.
//! * [`test`]     — `brev test`: the in-language test framework (W1-test).
//!
//! M0 is a tree-walking interpreter on purpose: hot reload needs a live image,
//! and a live image is exactly what an AOT binary cannot give you.

pub mod builtins;
pub mod bytecode;
pub mod check;
pub mod effects;
pub mod error;
pub mod eval;
pub mod fmt;
pub mod host;
pub mod infer;
pub mod json;
pub mod lsp;
pub mod parse;
pub mod rx;
pub mod sct;
pub mod serve;
pub mod test;
pub mod types;
pub mod value;
pub mod verify;

pub use error::{ErrKind, Error};
pub use eval::{eval, load, Vm};
pub use parse::{parse, Program};
pub use value::{Env, Val};

/// Read and load every clause from `src` into the live image `env`.
/// Returns the value of the last binding or statement.
pub fn run_source(vm: &mut Vm, src: &str, env: &Env) -> Result<Val, Error> {
    let program = parse(src)?;
    load(vm, &program, env)
}
