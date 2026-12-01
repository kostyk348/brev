# Changelog

## 0.1.0 — 2026-12-01 (M0)

First working milestone. Not a language for production; a language whose core loop is measurable.

### Language

- **Clause syntax**: `name(params) = expr` with an optional `when` guard, terminated by `.` —
  the only required closing symbol. Indentation and line breaks are insignificant.
- **Arity-driven argument lists**: `area(2 3) + area(4 5)` needs no closing paren; `)` is optional
  and required only when the callee's arity is not statically known.
- **Greedy arguments**: `f(a + 1 b)` is two arguments, so `fact(n - 1)` needs no extra parentheses.
- **Guards instead of `if/else` ladders**: several clauses of one name are tried top-down.
- **Pipes** `|` with value-last semantics; **`_` placeholder** turns a stage argument into a 1-arg lambda.
- **Operator functions**: `add sub mul div mod eq lt gt le ge`, so `reduce(add 0 xs)` works.
- **Variadic clauses**: `sum(...) = reduce(add 0 args).`
- **Homoiconicity**: `'fact(3)` is data, `eval` runs it, printing a form yields readable data.
- **Capabilities**: `caps(:fs :time :rand :env).` gates `read/write/now/rand/env/args`.
- **Determinism**: `--fuel` step budget and `--max-depth` recursion limit; both are errors, never hangs.
- 52 primitives, zero external crates.

### Tooling

- `mova run | eval | repl | watch | check [--json] | tokens | caps`.
- `watch`: 200 ms mtime poll, re-emits the file into the same live image; a rejected reload keeps the
  previous definitions.
- `check --json`: machine-readable diagnostics `{code,line,msg,hint}` for unbound names, arity and
  undeclared effects. Exit code 3 on problems.
- `tokens`: chars/lines/lexemes/approximate subwords — the measurement behind the −28 % claim.

### Fixed during bring-up

- Primitives were not resolvable from the symbol table (all arithmetic was "unbound").
- Special forms were reported as unknown functions by the checker (`if`, `do`, `while`).
- Logical depth limit 512 was reached after the 1 MB Windows main stack; the CLI now runs on a 32 MB
  interpreter thread.
- Pipes broke arity-driven parsing; partial application is now allowed only in a pipe stage.
- `join`/`split` took their collection first, which contradicted value-last pipes.

### Known gaps

No `fmt`, no modules, no static types, no macros, no image dump, no dictionaries. `main` runs at load
(script semantics). See `docs/SPEC.md` §7 for the milestone that closes each gap.
