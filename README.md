<div align="center">

# BREV

**A clause-syntax language built for agents that write the code — and for the humans who have to read it later.**

`fact(n) = 1 when n <= 1.` · `fact(n) = n * fact(n - 1).` · hot reload · capability-gated effects · deterministic budgets

[![CI](https://github.com/kostyk348/brev/actions/workflows/ci.yml/badge.svg)](https://github.com/kostyk348/brev/actions/workflows/ci.yml)
[![tests](https://img.shields.io/badge/tests-56%20passing-22c55e)](#proofs)
[![Rust](https://img.shields.io/badge/rust-2021%2C%20zero%20deps-orange)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

English · [Русский](README.ru.md)

</div>

---

## Why another language

An LLM writes `f(a, b)` and `a + b * c` reliably. It loses **closing brackets**, **`end`s** and
**indentation** in long blocks. BREV is built around that asymmetry:

| Design decision | What it buys |
|---|---|
| a clause is one statement ended by `.` | the only closing symbol in the language; blank lines and indentation mean nothing |
| argument lists close by **arity** | `area(2 3) + area(4 5)` needs no `)` at all |
| `when` guards instead of `if/else` ladders | each branch is one patchable line |
| `\|` pipes with a value-last rule | `xs\|filter(even?)\|map(sq)` instead of nested calls |
| `_` placeholder | `map(_ * 2)` — a closure in five tokens, no braces |
| `--fuel`, `--max-depth`, `caps(...)` | an agent cannot hang the process or touch the disk uninvited |
| `dict`, `json_parse`, `json_print`, `try` | glue scripts: JSON in, dict out, failures as values — zero dependencies |
| `exec(...)` under `caps(:proc)` | run a real process and get `{code out err}`; shell access stays off unless granted |

Same meaning, measured on this machine: **60 lexemes (s-expressions) → 43 lexemes (BREV), −28 %**.

## Syntax at a glance

```brev
# brev — factorial: two clauses, one guard, no closing parens
fact(n) = 1 when n <= 1.
fact(n) = n * fact(n - 1).
println("6! =", fact(6)).

sq(x) = x * x.
even?(x) = x % 2 = 0.
nums = range(0 10).
println("sum of squares of evens 0..9 =", nums|filter(even?)|map(sq)|reduce(add 0)).

caps(:fs).
size(path) = len(read(path)).
println("chars:", size("examples/caps.brev")).
```

Full grammar and the eight disambiguation rules: **[docs/SYNTAX.md](docs/SYNTAX.md)**.
Requirements and trade-offs: **[docs/SPEC.md](docs/SPEC.md)**.
Module boundaries and limits: **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)**.

## Install and run

```bash
cargo build --release          # zero dependencies, ~704 KB binary
./target/release/brev run examples/fact.brev
./target/release/brev repl
./target/release/brev watch examples/live.brev   # edit & save: the image reloads in place
```

| Command | What it does |
|---|---|
| `brev run <file>` | execute a program (`--print` shows the last value, `--trace` prints the call tree) |
| `brev eval "<source>"` | one program from the shell; the final `.` may be omitted |
| `brev repl` | live image; a blank line submits a pasted multi-clause group |
| `brev watch <file>` | hot reload on save, image and state kept |
| `brev fmt <file> [--write\|--check]` | canonical form; idempotent, `--check` exits 3 when a file is not canonical |
| `brev dump <file> [--out img]` | the live image back to source: clauses and data bindings, sorted |
| `brev check <file> [--json] [--fix]` | static diagnostics; `--fix` adds the missing `caps(...)` declaration |
| `brev tokens <file...>` | token budget: chars, lines, lexemes, approximate subwords |
| `brev caps` | list capabilities |

Exit codes: `0` ok · `1` runtime/read error · `2` usage · `3` static problems found.

## Proofs

Every number below is from a real run on Windows 11, rustc 1.97.1, release profile.

| Claim | Evidence |
|---|---|
| 56 tests, all green | `cargo test` → `56 passed; 0 failed` |
| hot reload in one process | `brev watch examples/live.brev` → three `[reload]` lines after three saves: `frame: 0 10 …` → `0 100 …` → `0 1000 …` |
| hot reload in the REPL | `fact(5).` → `120`; redefine → `fact(5).` → `99` |
| no hangs for agents | `brev eval "spin(n) = spin(n + 1). spin(0)"` → `E-DEPTH`, `--fuel 50000` → `E-FUEL`, process exits |
| effects are gated | `read("…")` without `caps(:fs)` → `E-CAP`, and `check` reports `E-EFFECT` |
| errors before execution | `area(w h) = w * h.` then `area(2)` → `E-ARITY` at parse time |
| canonical form is idempotent | `brev fmt a.brev > b.brev` then `brev fmt b.brev > c.brev` → `diff` is empty |
| the image round-trips | `brev dump examples/pipeline.brev --out img.brev` → `brev run img.brev` prints the same line |
| one-command fix | `brev check f.brev --fix` → adds `caps(:fs).` after the header, re-checks to 0 problems, exit 0 |
| glue script end to end | `brev run examples/glue.brev` → JSON → dict → persistent counter → `exec` → `attempt`/`try`, exit 0 |
| sandbox survives `try` | `attempt(\() read("x"))` → `E-CAP` escapes the handler (denials are not catchable) |
| 200 000-element pipeline | `0.275 s` |
| 300 000 recursive calls | `0.228 s` |
| binary size | `704 000` bytes, zero crates |

## Roadmap

- [x] **M0** clauses, guards, pipes, placeholders, caps, fuel, depth, `check`, `watch`, `repl`, 44 tests
- [x] **M1** `fmt` (idempotent canonical form), image dump back to source, `check --fix`, `\(x) body` lambdas, quoted data that re-reads
- [x] **M2a** `dict` + JSON (zero deps) + `try`/`attempt` + `exec` under `:proc` + string `+`
- [ ] **M2b** types (HM, `--strict`), records, arenas, bytecode VM
- [ ] **M2c** `glob`/`ls` and path operations under `:fs` (finishes the Bash-glue set)
- [ ] **M3** hygienic macros with expansion in diagnostics, modules
- [ ] **M4** AOT via cranelift for frozen modules, Rust FFI, application runtime
- [ ] **M5** networked live image, LSP

## Install as a scripting language (M3)

```
brev install                 # ~/.local/bin/brev, chmod 755, PATH hint
#!/usr/bin/env -S brev run   # first line of the script
./script.brev                # runs directly, exit codes 0/1/2/3
```

`examples/shebang.brev` is executable in the repo — run it as `./examples/shebang.brev`.

## cond (M3)

```
grade(score) = cond score >= 90 then "A" score >= 75 then "B" score >= 60 then "C" else "F".
```

Lazy branches — only the selected one is evaluated, so `cond b = 0 then nil else a / b` is safe.
`else` is optional (no match → `nil`). `check` and `fmt` understand the form.
See [`examples/cond.brev`](examples/cond.brev).

## Everyday primitives (M3)

`min`, `max`, `abs`, `round`, `floor`, `ceil`, `sort` (numbers and strings), `contains?`,
`starts?`, `ends?`, `slice` (strings and lists), `repeat`, `index_of` — all pure, value-last,
so they compose in pipes: `files|sort()`, `text|contains?("error")`.

## Modules and format (M3)

`load("examples/lib/stats.brev")` runs another program into the current image — functions and
data become visible to the caller; loading the same path twice is a no-op, and the loaded-path
list in the VM breaks A→B→A cycles. `format("{} + {} = {}" 2 3 5)` substitutes positionally,
strings land without quotes. See [`examples/modules_demo.brev`](examples/modules_demo.brev).

## Regex (M3)

`matches?`, `find`, `find_all`, `replace` — a zero-dependency matcher with `.`, `*`, `+`, `?`,
`[a-z]`/`[^…]` classes, `\d \w \s` and their negations, and **line-aware** `^`/`$` anchors
(what grep means). Not supported, by design: alternation, capture groups, lazy quantifiers.
See [`examples/regex_report.brev`](examples/regex_report.brev).

## Filesystem (M2c)

`ls`, `glob` (`*`, `?`, `**`), `exists?`, `is_dir?`, `is_file?`, `mkdir`, `size`,
`basename`, `dirname`, `path_join`, `ext` — all under `caps(:fs)`. See
[`examples/fs_audit.brev`](examples/fs_audit.brev): a tree walk with sizes, filter and report —
the job a bash script usually does.

## What BREV deliberately is not (yet)

No macros, no static types, no modules, no dictionaries, no package ecosystem. Those are named gaps
with target milestones — see `docs/SPEC.md` §7. The claim of M0 is narrower and testable: **an agent
can write, check, reload and debug a program without ever balancing a bracket.**

Nor is it a drop-in replacement for Bash, Python or Lua today: no dictionaries or JSON, no `exec`, no
regex, no embedding ABI. Which of those gaps is worth closing first, and why the Bash niche is the
realistic one, is in `docs/SPEC.md` §11.
