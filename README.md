<div align="center">

# MOVA

**A clause-syntax language built for agents that write the code — and for the humans who have to read it later.**

`fact(n) = 1 when n <= 1.` · `fact(n) = n * fact(n - 1).` · hot reload · capability-gated effects · deterministic budgets

[![CI](https://github.com/kostyk348/mova/actions/workflows/ci.yml/badge.svg)](https://github.com/kostyk348/mova/actions/workflows/ci.yml)
[![tests](https://img.shields.io/badge/tests-36%20passing-22c55e)](#proofs)
[![Rust](https://img.shields.io/badge/rust-2021%2C%20zero%20deps-orange)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

English · [Русский](README.ru.md)

</div>

---

## Why another language

An LLM writes `f(a, b)` and `a + b * c` reliably. It loses **closing brackets**, **`end`s** and
**indentation** in long blocks. MOVA is built around that asymmetry:

| Design decision | What it buys |
|---|---|
| a clause is one statement ended by `.` | the only closing symbol in the language; blank lines and indentation mean nothing |
| argument lists close by **arity** | `area(2 3) + area(4 5)` needs no `)` at all |
| `when` guards instead of `if/else` ladders | each branch is one patchable line |
| `\|` pipes with a value-last rule | `xs\|filter(even?)\|map(sq)` instead of nested calls |
| `_` placeholder | `map(_ * 2)` — a closure in five tokens, no braces |
| `--fuel`, `--max-depth`, `caps(...)` | an agent cannot hang the process or touch the disk uninvited |

Same meaning, measured on this machine: **60 lexemes (s-expressions) → 43 lexemes (MOVA), −28 %**.

## Syntax at a glance

```mova
# mova — factorial: two clauses, one guard, no closing parens
fact(n) = 1 when n <= 1.
fact(n) = n * fact(n - 1).
println("6! =", fact(6)).

sq(x) = x * x.
even?(x) = x % 2 = 0.
nums = range(0 10).
println("sum of squares of evens 0..9 =", nums|filter(even?)|map(sq)|reduce(add 0)).

caps(:fs).
size(path) = len(read(path)).
println("chars:", size("examples/caps.mva")).
```

Full grammar and the eight disambiguation rules: **[docs/SYNTAX.md](docs/SYNTAX.md)**.
Requirements and trade-offs: **[docs/SPEC.md](docs/SPEC.md)**.
Module boundaries and limits: **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)**.

## Install and run

```bash
cargo build --release          # zero dependencies, ~571 KB binary
./target/release/mova run examples/fact.mva
./target/release/mova repl
./target/release/mova watch examples/live.mva   # edit & save: the image reloads in place
```

| Command | What it does |
|---|---|
| `mova run <file>` | execute a program (`--print` shows the last value, `--trace` prints the call tree) |
| `mova eval "<source>"` | one program from the shell; the final `.` may be omitted |
| `mova repl` | live image; a blank line submits a pasted multi-clause group |
| `mova watch <file>` | hot reload on save, image and state kept |
| `mova check <file> [--json]` | static diagnostics: unbound names, arity, undeclared effects |
| `mova tokens <file...>` | token budget: chars, lines, lexemes, approximate subwords |
| `mova caps` | list capabilities |

Exit codes: `0` ok · `1` runtime/read error · `2` usage · `3` static problems found.

## Proofs

Every number below is from a real run on Windows 11, rustc 1.97.1, release profile.

| Claim | Evidence |
|---|---|
| 36 tests, all green | `cargo test` → `36 passed; 0 failed` |
| hot reload in one process | `mova watch examples/live.mva` → three `[reload]` lines after three saves: `frame: 0 10 …` → `0 100 …` → `0 1000 …` |
| hot reload in the REPL | `fact(5).` → `120`; redefine → `fact(5).` → `99` |
| no hangs for agents | `mova eval "spin(n) = spin(n + 1). spin(0)"` → `E-DEPTH`, `--fuel 50000` → `E-FUEL`, process exits |
| effects are gated | `read("…")` without `caps(:fs)` → `E-CAP`, and `check` reports `E-EFFECT` |
| errors before execution | `area(w h) = w * h.` then `area(2)` → `E-ARITY` at parse time |
| 200 000-element pipeline | `0.353 s` |
| 300 000 recursive calls | `0.178 s` |
| binary size | `571 392` bytes, zero crates |

## Roadmap

- [x] **M0** clauses, guards, pipes, placeholders, caps, fuel, depth, `check`, `watch`, `repl`, 36 tests
- [ ] **M1** `fmt` (canonical form), image dump/load, `check --fix`
- [ ] **M2** types (HM, `--strict`), arenas, bytecode VM
- [ ] **M3** hygienic macros with expansion in diagnostics, modules
- [ ] **M4** AOT via cranelift for frozen modules, Rust FFI, application runtime
- [ ] **M5** networked live image, LSP

## What MOVA deliberately is not (yet)

No macros, no static types, no modules, no dictionaries, no package ecosystem. Those are named gaps
with target milestones — see `docs/SPEC.md` §7. The claim of M0 is narrower and testable: **an agent
can write, check, reload and debug a program without ever balancing a bracket.**
