<p align="center"><img src="docs/icon.svg" width="88" height="88" alt="brev icon"></p>

<p align="center"><img src="docs/banner.svg" alt="brev" width="100%"></p>

<p align="center"><img src="docs/badge-rust.svg" alt="rust 0.27.0"> <img src="docs/badge-version.svg" alt="version 0.27.0"> <img src="docs/badge-license.svg" alt="MITPA-1.3"> <img src="docs/badge-tests.svg" alt="tests 254 passing"> <img src="docs/badge-stack.svg" alt="zero deps"></p>

# BREV

**A clause-syntax language built for agents that write the code — and for the humans who have to read it later.**

`fact(n) = 1 when n <= 1.` · `fact(n) = n * fact(n - 1).` · hot reload · capability-gated effects · deterministic budgets

[![CI](https://github.com/kostyk348/brev/actions/workflows/ci.yml/badge.svg)](https://github.com/kostyk348/brev/actions/workflows/ci.yml)
[![tests](https://img.shields.io/badge/tests-254%20passing-22c55e)](#proofs)
[![Rust](https://img.shields.io/badge/rust-2021%2C%20zero%20deps-orange)](https://www.rust-lang.org)
[![License: MITPA-1.3](https://img.shields.io/badge/license-MITPA--1.3-red.svg)](LICENSE)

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
| `when` guards and `cond` instead of `if/else` ladders | each branch is one patchable line; only the taken branch is evaluated |
| `\|` pipes with a value-last rule | `xs\|filter(even?)\|map(sq)` instead of nested calls |
| `_` placeholder | `map(_ * 2)` — a closure in five tokens, no braces |
| `--fuel`, `--max-depth`, `--max-alloc`, `--stack-mb`, `caps(...)` | an agent cannot hang the process, blow up the heap or touch the disk uninvited |
| `dict`, `json_parse`, `json_print`, `try` | glue scripts: JSON in, dict out, failures as values — zero dependencies |
| `matches?`/`find`/`find_all`/`replace` | a regex engine in the language: log and `/proc` parsing without a second runtime |
| `load("lib.brev")` | modules: a library of functions shared between scripts, cycle-safe |
| `macro unless(c t) = `(if ,c nil ,t).` | your own control forms; arguments are **forms**, so unselected branches never run |
| `exec(...)` under `caps(:proc)` | run a real process and get `{code out err}`; shell access stays off unless granted |

Same meaning, measured: **60 lexemes (s-expressions) → 43 lexemes (BREV), −28 %**.

## Syntax at a glance

```brev
# factorial: two clauses, one guard, no closing parens
fact(n) = 1 when n <= 1.
fact(n) = n * fact(n - 1).
println("6! =", fact(6)).

sq(x) = x * x.
even?(x) = x % 2 = 0.
nums = range(0 10).
println("sum of squares of evens 0..9 =", nums|filter(even?)|map(sq)|reduce(add 0)).

# cond: lazy branches, no ladder
grade(score) = cond score >= 90 then "A" score >= 75 then "B" score >= 60 then "C" else "F".

# modules and formatting
caps(:fs).
load("lib/stats.brev").
println(format("mean = {}", mean(list(4 8 15 16 23 42)))).
```

Full grammar and the eight disambiguation rules: **[docs/SYNTAX.md](docs/SYNTAX.md)**.
Requirements and trade-offs: **[docs/SPEC.md](docs/SPEC.md)**.
Module boundaries and limits: **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)**.

## Macros

```brev
macro unless(c t) = `(if ,c nil ,t).
macro my_or(a b) = `(if ,a true ,b).

unless(1 > 2 "hit").            # → "hit"
unless(1 < 2 noisy("never")).   # the argument is a form: `noisy` is not called
```

A macro takes **forms**, not values: the template is copied with `,name` replaced by the
argument form, and the result is evaluated in the caller's scope. That is what makes
`unless`, `my_or`, `twice` behave like real control forms.

**Not hygienic.** A name written inside a template resolves in the caller's scope, so a
template can capture a caller variable of the same name. There is no `gensym` and no nested
quasiquote. Those are named limits, not accidents — see [Limits](#limits).
See [`examples/macros.brev`](examples/macros.brev).

## Install and run

```bash
cargo build --release --offline   # zero dependencies, ≈1.9 MB (1944592 bytes)
brev install                      # → ~/.local/bin/brev, chmod 755, PATH hint
```

`brev install` turns the language into a real scripting one:

```brev
#!/usr/bin/env -S brev run
caps(:fs).
println("logs:", len(glob("/var/log/*.log"))).
```

```bash
chmod +x report.brev && ./report.brev      # runs directly, exit codes 0/1/2/3
```

| Command | What it does |
|---|---|
| `brev run <file>` | execute a program (`--print` shows the last value, `--trace` prints the call tree) |
| `brev eval "<source>"` | one program from the shell; the final `.` may be omitted |
| `brev repl` | live image; an input error is printed and the session keeps its state; a blank line submits a pasted multi-clause group; `undef name.` drops a name |
| `brev watch <file>` | hot reload on save, image and state kept |
| `brev fmt <file> [--write\|--check]` | canonical form; idempotent, `--check` exits 3 when a file is not canonical |
| `brev dump <file> [--out img]` | definitions and data bindings back to source, sorted |
| `brev check <file> [--json] [--fix] [--types] [--relaxed] [--totality] [--contracts]` | static diagnostics + per-def effect profiles; strict types are on by default; `--fix` adds missing `caps(...)`; `--totality` emits `W-PARTIAL`/`W-TERM`; `--contracts` checks `needs`/`ensures` at call sites |
| `brev test <file.brev>... [--json] [--fuel N]` | in-language test suite: `test name() = ...`, `test_got`/`test_eq`, fresh VM per case, exit 0/1/3 |
| `brev tokens <file...> [--json] [--lex]` | token budget (chars, lines, lexemes, approximate subwords) or, with `--lex`, the lexeme stream as JSON |
| `brev ast <file.brev>` | canonical s-expr AST for the W9 self-hosted-parser subset (`E-AST: ... outside AST subset` elsewhere) |
| `brev install [--dir D]` | copy the binary to `~/.local/bin` (or `D`) for shebang scripts |
| `brev pack <ENTRY.brev> [-o OUT.brev]` | strict single-file bundle: inline every literal `load(…)` recursively, dedupe by canonical path, **error** on a cycle (with chain), a missing module or a non-literal `load` |
| `brev build <file> [-o out]` | lenient bundle (compatibility): cycles are cut silently |
| `brev lsp` | language server on stdio: diagnostics (including W4 checks and effect profiles in hover), completion, definition, formatting (see [`editors/`](editors)) |
| `brev caps` | list capabilities |

Global flags: `--fuel N` (step budget), `--max-depth N` (recursion budget),
`--max-alloc N` (allocation budget in bytes, default 64 MiB; `0` = unlimited; also
`BREV_MAX_ALLOC` and `BrevCtx::max_alloc`; exceeding it is `E-LIMIT`),
`--stack-mb N` (interpreter stack; raises the depth ceiling — see [Limits](#limits)).
Exit codes: `0` ok · `1` runtime/read error · `2` usage · `3` static problems found.

## Networked live image (`brev serve`)

```bash
brev serve --port 7878        # http://127.0.0.1:7878/ — a form, and POST /run for JSON
curl -s -X POST --data-binary 'sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(100).' \
  http://127.0.0.1:7878/run
# {"ok":true,"value":"5050"}
```

**Effects are refused in the server.** A program that declares `caps(:fs)`, `caps(:proc)`,
`caps(:env)` or `caps(:net)` is rejected before it runs — otherwise anyone who reaches the port
would get the host's files, processes or network:

```
caps(:fs). read("/etc/passwd").   → {"ok":false,"error":"в сервере эффекты запрещены: объявлено :fs"}
```

It binds `127.0.0.1` by default, serves one request per connection, and has no dependencies —
a `TcpListener` and HTTP/1.1.

## Embed BREV in another program (M4)

`crates/brev-embed` builds `libbrev.so` (and `.a`) with a plain C ABI — no dependencies:

```c
extern const char *brev_version(void);
extern char       *brev_eval(const char *source);   /* JSON: {"ok":true,"value":"5050"} */
extern char       *brev_eval_ctx(const BrevCtx *ctx, const char *source,
                                 const char *const *argv, int argc);
extern void        brev_free(char *text);
```

`brev_eval` keeps the historical native path (`:fs/:proc/:time/:rand/:env` hit the host OS,
`:net` is unavailable). `brev_eval_ctx` takes a `BrevVtable` of effect hooks (`fs_read/write/ls/stat/mkdir/canonicalize`,
`proc_exec`, `time_now`, `rand_next`, `env_get`, `net_connect/send/recv/close`), a `user` pointer
and a `caps` mask: **every** effect goes through the host, a NULL hook is `E-CAP` (not catchable by
`attempt`), and the capability gate runs before the hook. The header is
`crates/brev-embed/include/brev.h`; the full contract is in `docs/ARCHITECTURE.md`. The CLI itself
installs a `std::net` host behind the same vtable, so VM and tree walker share one hook.

Real run from C (`examples/embed.c`, compiled with `cc … -lbrev`):

```
brev version: 0.27.0
program 0: {"ok":true,"value":"5050"}
program 1: {"ok":true,"value":"7"}                       ← records work through the ABI
program 2: {"ok":false,"error":"clause is not terminated: expected `.`, found Eof","kind":"parse","line":1}
program 3: {"ok":false,"error":"recursion depth 512 exceeded (--max-depth 512)","kind":"runtime","code":"E-DEPTH"}
null source: {"ok":false,"error":"источник не читается как UTF-8 или равен NULL"}
virtual read: {"ok":true,"value":"\"virtual hello\""} (hook calls=1)
without caps: {"ok":false,"error":"`read` requires capability :fs","kind":"runtime","code":"E-CAP"} (hook calls delta=0)
no fs hook: {"ok":false,"error":"`read` is not provided by this host (missing `fs_read` hook for :fs)","kind":"runtime","code":"E-CAP"}
host mask denies: {"ok":false,"error":"capability :fs is not granted by the host context (`read`)","kind":"runtime","code":"E-CAP"}
argv: {"ok":true,"value":"(\"alpha\" \"beta\")"}
max_alloc: {"ok":false,"error":"memory budget exceeded: 4094 + 4096 byte(s) > cap 4096 bytes","kind":"runtime","code":"E-LIMIT"}
```

Errors are **values**, never surprises: the host gets JSON and decides. `println` writes to the
host's stdout by design — the library does not hijack streams. CI compiles and runs this C
example on every push.

## Records and type inference (M2b)

```brev
record Point(x y).
p = Point(3 4).
shift(point delta) = Point(point:x + delta point:y + delta).
span(r) = r:to - r:from.
```

`record Name(fields…).` declares a shape; `Name(...)` builds it; `p:field` reads a field (the
`get` with the value last, so it composes: `p:x + p:y`). Arity is checked.

`brev check --types` is now **unification-based inference** (`crates/brev-core/src/infer.rs`):
parameters get type variables, calls unify argument types with the callee's signature, `cond`
branches must share a type. It catches errors that span clauses and calls:

```
f(x) = x + 1.        → E-TYPE  аргумент `f`: число против строка
f("a").
g(n) = cond n > 0 then n else "ноль".   → E-TYPE  ветви `cond`: число против строка
```

**Zero false positives** on the shipped examples in `examples/` and on the tools `health.brev`.
Signatures are instantiated per call (let-polymorphism): `id(x) = x` works at both `1` and
`"s"`, while a body that pins the type (`x + 1`) stays monomorphic and a bad call is
reported. There are no type annotations on parameters. `len` accepts any container, so it
binds nothing.

## Bytecode VM (M2b)

Clause bodies compile to a flat instruction list and run on a stack machine; anything the
interpreter must handle (lambdas, `caps`, `try`, `quote`, macros) stays on the tree walker.
Arithmetic and builtins are **not reimplemented** — the VM calls the same functions, so
semantics cannot drift; `tests/vm_diff.py` proves it by running every example twice.

Paired measurement, 5 rounds, median (Linux, Ryzen 7 7840HS, release):

| workload | VM | tree | speed-up |
|---|---|---|---|
| `sum_to(200000)` — call-heavy recursion | 259 ms | 392 ms | **1.51×** |
| `fib(22)` — recursive calls | 17.7 ms | 22.0 ms | **1.24×** |
| 200 000-element `map`/`filter` pipeline | 65.8 ms | 66.2 ms | 1.00× (builtin-bound) |
| 20 000 string joins | 10.1 ms | 10.7 ms | 1.06× |
| micro programs (`fact(20)`) | 1.2 ms | 1.0 ms | par (process start dominates) |

`--no-vm` (or `BREV_NO_VM=1`) forces the tree walker; `tests/vm_bench.py` reproduces the table.
After W1 P2 (call-site inline cache + superinstructions) the paired bench reports **2.28×**
on the pipeline and **1.57×** on `fib(22)` against the tree walker.

## Ship one file (M4 slice, strict in W8)

```bash
brev pack examples/modules_demo.brev -o demo.brev
# packed demo.brev: 11 line(s), no load(...) left
brev run demo.brev        # identical output, no module files needed
```

`load(…)` is resolved relative to the current directory first and to the loading file second, so a
bundle behaves like the original. `brev pack` (W8) is the strict form: modules are inlined in a
stable depth-first order, repeated loads are deduped by canonical path, and a cycle is a diagnostic
with its chain (`E-PACK: cycle in load(): a.brev -> b.brev -> a.brev`). A missing module and a
top-level `load` without a string literal path (including `load()`) are errors too; the output never
contains a residual `load(`. `brev build` stays as the lenient compatibility command (cycles cut
silently). Both leave the program as BREV source; loading at runtime still needs `caps(:fs)`, but the
packed file no longer performs any load.

**This is bundling, not a package manager and not machine-code AOT** — no manifest, registry or
versioning is implied. Cranelift AOT and a Rust FFI layer stay open in M4 and would add a dependency.

## Editor integration (M5)

`brev lsp` speaks JSON-RPC over stdio: diagnostics, **completion**, **go-to-definition**
(including across `load(…)`) and **formatting on request**. Neovim:

```lua
vim.lsp.start({ name = "brev", cmd = { "brev", "lsp" }, root_dir = vim.fn.getcwd() })
```

Diagnostics include the W4 verification checks: `W-PARTIAL` (a guard coverage gap with a
witness, e.g. `f(0)`), `W-TERM` (a recursion without a decreasing arc), `E-CONTRACT` /
`W-CONTRACT-UNPROVEN` (call sites and `ensures`), plus `E-READ`/`E-UNBOUND`/`E-ARITY`/
`E-EFFECT`/`E-TYPE`/`E-DYN`. Hover on a user function shows its effect profile
(`effects`, `exn`, `total`, `div`, contract). The editor runs the checker with
`--totality`/`--contracts` always on; it never blocks execution.

A broken file produces real diagnostics, a clean one produces `"diagnostics":[]`:

```
a = upper(42).      → E-TYPE  `upper`: аргумент 1 имеет тип число, а требуется строка   (line 0)
b = "x" + 1.        → E-TYPE  `+`: требуется два числа или две строки …                 (line 1)
f(x) = x + 1        → E-READ  clause is not terminated: expected `.`
```

Completion offers the builtins, keywords, and everything the document defines (functions,
bindings, records, macros) — 106 names on the example above. Go-to-definition resolves a function
to its first clause and a record field (`p:x`) to the `record` that declares it; if the name is not
in the open document, the server follows `load("…")` into the module that declares it. Unknown
names return `null` instead of a wrong location. `textDocument/formatting` returns the canonical
`brev fmt` text as one `TextEdit`, and returns no edits for a file that does not parse.

Config snippets for Neovim and VS Code: [`editors/README.md`](editors/README.md).

## Used for real work

`scripts/health.brev` in the private `tools` repository replaces a bash
health check and runs straight from its shebang: binary artifacts, an allocator repro suite through
`exec` under `:proc`, source-tree size — a report backed by measurements.

```brev
caps(:fs).
caps(:proc).
checks = list(
  list("lalloc.so" is_file?("target/release/liblalloc.so") "allocator library"),
  list("keeper" is_file?("target/release/keeper") "supervisor daemon")
).
line(c) = println("[ OK ] " + format("{} — {}", nth(c 0), nth(c 2))) when nth(c 1).
line(c) = println("[FAIL] " + format("{} — {}", nth(c 0), nth(c 2))) when not(nth(c 1)).
checks|map(line).
```

## What's in the language

| Area | Primitives |
|---|---|
| core | clauses, `when` guards, `cond`, pipes `\|`, `_` placeholder, lambdas `\(x) body`, `if/then/else`, `and`/`or`, `try`/`attempt` |
| numbers | `+ - * / %`, `min`, `max`, `abs`, `round`, `floor`, `ceil`, `int` |
| strings | `+`, `len`, `upper`, `lower`, `trim`, `split`, `join`, `replace`, `contains?`, `starts?`, `ends?`, `slice`, `repeat`, `index_of`, `format` |
| collections | `list`, `push`, `nth`, `filter`, `map`, `reduce`, `fold`, `sort`, `range`, `len` |
| regex | `matches?`, `find`, `find_all`, `replace` — `.` `*` `+` `?` `[a-z]` `[^…]` `\d \w \s` and negations, **line-aware** `^`/`$` |
| filesystem (`:fs`) | `read`, `write`, `ls`, `glob` (`*`, `?`, `**`, absolute and `..` paths), `exists?`, `is_dir?`, `is_file?`, `mkdir`, `size`, `basename`, `dirname`, `path_join`, `ext` |
| data | `dict`, `get`, `set`, `keys`, `vals`, `has?`, `json_parse`, `json_print` |
| modules | `load("path")` under `:fs`, cycle-safe, idempotent; `export names…` (static visibility contract for `check`/LSP); `undef names…` removes names from the live image |
| macros | `macro name(params…) = `template` with `,param` substitution; arguments are forms, evaluated only when the expansion reaches them |
| patterns (W2) | literals, names, `_`, `[x \| rest]`, `[a b]`, `{x y}`, `p \| q`, repeated names = equality; `case v when pat then e … [else e]`; `E-PAT`/`W-UNREACH`/`W-NOMATCH`/`W-GUARDFALL`/`W-DUPGUARD` |
| types (W3) | strict lens on by default: `E-TYPE`, `E-DYN` (debt warning), `:any` escape; structural records with a row variable; `variant` + `case` completeness |
| verification (W4) | per-def profiles (`effects`, `exn`, `total`, `div`, `contract`) in `check --json`; `--totality` → `W-PARTIAL`/`W-TERM` with witnesses; `contract f needs … ensures … .` + `--contracts` (`E-CONTRACT`, `W-CONTRACT-UNPROVEN`) + `--assert` (`E-ASSERT`) |
| tests (W1) | `test name() = expr.`, `test_got`/`test_eq`; `brev test` runs each case in a fresh VM with its own fuel, `--json`, exit 0/1/3 |
| processes (`:proc`) | `exec(cmd args…)` → `{code out err}`; `args()` under `:env` |
| network (`:net`, W5) | `net_connect(host port [timeout_ms])`, `tcp_send(fd s)`, `tcp_recv(fd n)`, `tcp_close(fd)`, `http_get(url [timeout_ms])` → `{status headers body}` (plain HTTP, no TLS) |

Paths always use `/` as the canonical separator: `glob`, `dirname`, `basename` and `path_join`
accept `\` as well and return `/`, so one script runs unchanged on Linux and Windows.

## Since 0.20: waves W1–W11 (0.27.0)

- **W1** — `brev test` in the language; `check` follows `load()`; `fmt --check` canonical on
  all examples; perf P2 (monomorphic call-site inline cache, superinstructions): 2.28× on
  the pipeline, 1.57× on `fib` vs the tree walker.
- **W2** — patterns in clause heads (`[x|rest]`, `{x y}`, literals, `|`, `_`) dispatched by a
  Maranget decision tree; diagnostics with witnesses; `attempt` is symmetrical
  (`{ok v}` / `{err code}`).
- **W3** — strict typing by default (`Ty::Dyn` lens, `E-TYPE`, `E-DYN` debt, `:any` escape);
  structural row-polymorphic records; `variant` + `case` with completeness witness; unified
  builtin signatures; let-polymorphism by per-call instantiation.
- **W4** — verification without SMT: effect profiles by call-graph fixpoint, guard
  exhaustiveness with a DBM interval solver (`W-PARTIAL` + witness), size-change termination
  (`W-TERM` + path witness), `needs`/`ensures` contracts (`E-CONTRACT`, runtime `--assert`).
- **W5** — `brev_eval_ctx` effect vtable for embedders (all effects through host hooks, caps
  gate before the hook); `:net` TCP client + `http_get`; `examples/lib` modules and 7 real
  scripts in `examples/scripts` (`examples/tests` now has 181 cases across 9 files).
- **W6** — REPL keeps its image across parse/type/eval errors and prints diagnostics; `export`
  / `undef` top-level forms in parse/fmt/check/VM/LSP; LSP publishes `W-PARTIAL`, `W-TERM`,
  `E-CONTRACT` and shows effect profiles in hover; version 0.22.0 and these honest limits.
- **W7** — deterministic allocation budget (`--max-alloc N`, `BREV_MAX_ALLOC`, `BrevCtx.max_alloc`;
  default 64 MiB, `0` = unlimited) with `E-LIMIT` charged before/at value creation and enforced
  identically on the tree walker and the bytecode VM (not catchable by `attempt`/`try`);
  5 eikon-facing scripts on existing `brev_eval_ctx` hooks — `eikon_init.brev`, `fstab_gen.brev`,
  `generations.brev`, `proc_view.brev`, `net_conf.brev` — with fixtures and 79 new in-language
  cases (`examples/tests` is now 260 cases across 10 files), one of them run through the C ABI
  with a virtual FS; explicit single-threaded concurrency stance (host runs isolated
  `brev_eval_ctx` calls); version 0.23.0.
- **W8** — `brev pack ENTRY.brev -o OUT.brev`: strict single-file module bundler (recursive literal
  `load`, dedupe by canonical path, stable DFS order; cycle/missing/non-literal `load` diagnostics
  under `E-PACK`; round-trip VM/tree stdout verified); `brev tokens --lex FILE` exposes the Rust
  lexer stream; self-hosting experiment in `examples/selfhost/` — a BREV tokenizer written in BREV
  with 24 in-language cases and `tests/selfhost_diff.py` (24 files, 6133 tokens, 0 diffs against
  the Rust lexer; honest limits in `docs/SELFHOST.md`). Deliberately **no** package manifest,
  registry or versioning; version 0.24.0.
- **W9** — self-hosted **parser** in BREV (`examples/selfhost/parser.brev` + CLI `parse.brev`)
  for the documented subset: literals int/float/str/bool/nil/key, names, unary `-`/`not`,
  calls with optional arity closing, field access `p:x`, precedence ladder (`|` pipe,
  `or`/`and`, comparisons, `+ -`, `* / %`), groups, `if`/`cond`, lambdas, clauses with `when`
  guards, bindings, top-level calls, `record`, patterns (`_`, literals, `[p | tail]`, `{x y}`,
  `p | q`, `:any` annotation ignored); **not** parsed: macros/quasiquote/quote, variants/case,
  constructor patterns, contracts/`is`, `export`/`undef`, placeholder `_` in expressions,
  variadic heads, non-name pipe stages. Rust reference `brev ast FILE` prints the same
  canonical s-expr (cross-checked over 22 files, 12200 tokens, 609 AST items, 3 explained
  skips — macro/variant/contract — 0 diffs, VM == tree) and `tests/selfhost_parser_diff.py`
  drives it; 42 in-language cases. **Zero new syntax / no mutable buffers**: scale came from
  passing tokens+pos as function arguments (instead of `get` charging the whole token list on
  every peek) and a `reduce` driver for top-level items; parser.brev passes `check` (57 `:any`
  clauses for the heterogeneous AST) and self-parses inside the default 64 MiB budget with only
  ~0.65 MiB headroom (63.46 MiB measured). Fixed a bytecode-VM bug where runtime errors were
  retried on the tree at every nesting level (now fallback only on `E-UNBOUND` with
  `in_fallback`); version 0.25.0.
- **W10** — self-hosted **printer / canonical subset formatter** in BREV
  (`examples/selfhost/printer.brev` + CLI `print.brev`): `print_program(ast)` takes the W9
  parser AST and renders canonical BREV source aligned with Rust `brev fmt` (one item per
  line, minimal parens, infix precedence, `if`/`cond`, `\(x) body`, pipe idiom for
  `map/filter/reduce/join/split`, `p:x` → `get(:x p)`, canonical numbers/strings, patterns,
  `record`, `when` guards); `print_expr(nd)` prints one expression. **48 cases** in
  `examples/tests/selfhost_printer_test.brev` (canonical text, parse→print→reparse same AST,
  idempotent print). New diff harness `tests/selfhost_fmt_diff.py` compares the printer with
  `brev fmt` on **9 comment-free fixtures** (`examples/selfhost/fixtures/fmt_*.brev`):
  **88 lines, 2025 bytes, 9/9 byte-identical, 0 diffs**, VM == tree, idempotence and Rust AST
  preservation checked. Zero new syntax/builtins. Honest limits: comments are not preserved
  (the parser drops them), `:any` clause annotations are not in the AST (3 existing
  selfhost files differ from `brev fmt` only by that annotation; 21/24 subset files match),
  and macros/variants/contracts/quote remain outside the subset. Still **no** self-hosted
  checker/full-fmt/VM; version 0.26.0.
- **W11** — self-hosted subset extended (parser + printer): `variant` declarations,
  constructor patterns `ctor(p ...)` in clause heads, `case v when <pat> then ... [else ...]`
  (branch data as the Rust parser builds it), `contract f needs ... ensures ... .`,
  `export`/`undef` items, and the `is` predicate (`n is int` → `(is n :int)`); Rust `brev ast`
  dumps all these nodes with the same canonical s-expr. Corpus coverage grew to **26 of 27
  files** (`examples/variants.brev` and `examples/verify.brev` now match; only
  `examples/macros.brev` is skipped as `item macro`). Parser cases **66**, printer cases **73**,
  12 comment-free fixtures (variants/case/contracts added): **106 lines, 2681 bytes, 12/12
  byte-identical, 0 diffs**. W11 also keeps self-parse inside the default budgets: tokenizer
  chunks of 96 with cached `mode`/`cur` dispatch, direct parser lookups
  (`p_pk`/`p_pl`/`p_ka`/`p_la`), and an allocation-accounting fix so read-only
  `get`/`nth`/predicates are not charged as new memory (`charges_result` in `eval.rs`, new
  semantics test). `parser.brev` (201 definitions, 162 `:any` clauses) self-parses at ≈55.0 MiB
  min `--max-alloc` and 6.50M VM / 7.62M tree fuel steps; `tokenizer.brev`/`printer.brev` also
  pass `check`. Still **no** self-hosted checker/full-fmt/VM, macros/quasiquote/quote remain
  outside the subset, comments/`:any` are still not preserved; version 0.27.0.

Modules live in `examples/lib` (`str`, `list`, `map`, `math`, `test`, `fmt`) and are plain
BREV files loaded with `load("lib/stats.brev")`. Self-hosting code lives in
`examples/selfhost/` — tokenizer (W8), parser (W9–W11) and printer (W10–W11); see
`docs/SELFHOST.md`.

## Proofs

Every number below is from a real run on this machine — Linux 7.0.0, AMD Ryzen 7 7840HS,
rustc 1.99.0, release profile. CI runs the same suite on `ubuntu-latest` and `windows-latest`.

| Claim | Evidence |
|---|---|
| 254 tests, all green | `cargo test` → `220 core + 12 semantics + 12 embed + 3 REPL + 3 limits + 2 pack + 2 ast = 254 passed; 0 failed` |
| in-language test suite | `target/release/brev test examples/tests/*.brev` → `total: 423 passed, 0 failed (13 file(s))` |
| heap growth is capped with a clean error | `brev eval --max-alloc 4096 'grow(s) = grow(s + s). grow("x").'` → `E-LIMIT: memory budget exceeded: 4094 + 4096 byte(s) > cap 4096 bytes`, exit 1; `grow(xs) = grow(push(xs "x")). grow(list()).` hits `E-LIMIT` on both tree and VM; `attempt` cannot catch it; `--max-alloc 0` and `--max-alloc 1048576` override `BREV_MAX_ALLOC=4096`; `BrevCtx.max_alloc` does the same from C |
| eikon scripts run on host hooks | 5 scripts in `examples/scripts/` (`eikon_init`, `fstab_gen`, `generations`, `proc_view`, `net_conf`) + fixtures; 79 cases in `examples/tests/eikon_scripts_test.brev`; each runs identically with `BREV_NO_VM=1`; `brev_eval_ctx` with a virtual FS runs `eikon_init.brev` from Rust (and C ABI) |
| REPL survives bad input | piped session: `1 / 0.` → `E-RUNTIME`, `bad = ).` → `E-READ`, `z = upper(42).` → `[check E-TYPE:1] repl`, prior `x`/`y` still evaluate, exit 0 (3 integration tests) |
| `export`/`undef` | `check` on `export g.` with no `g` → `E-EXPORT`; module `export pub.` hides `hidden` from the importer (`E-UNBOUND`); `undef f.` makes `f(1).` → `E-UNBOUND` on tree and VM, redefinition works |
| LSP publishes W4 diagnostics | `analyse`/`didOpen`: `W-PARTIAL` (witness `f(0)`), `W-TERM` (`spin`), `E-CONTRACT` (`g`); hover on `spin` contains `div: maybe` and `effects:` |
| examples stay clean | `brev check examples/*.brev` → diagnostics only in `broken.brev` (exit 3: `E-UNBOUND` + `E-EFFECT`); `brev fmt examples/*.brev --check` → exit 0 |
| the network image runs and refuses effects | `brev serve` + `curl`: `GET /` → 200 (631 bytes), pure program → `{"ok":true,"value":"5050"}`, `caps(:fs)` → `{"ok":false,…}` |
| C can embed the language | `cc examples/embed.c -Ltarget/release -lbrev` → `{"ok":true,"value":"5050"}`, errors come back as JSON values |
| LSP follows `load(…)` | scripted session: `double` used in `main.brev` resolves to `file:///…/lib.brev` line 0 |
| LSP formats on request | `x   =   1.` + `y=2.` → one edit with `x = 1.\ny = 2.\n`; an unparsable file → no edits |
| polymorphic functions are instantiated per call | `id(x) = x.` used with `1` and `"s"` → no diagnostics, while `f(x) = x + 1. f("a").` still reports `E-TYPE` |
| LSP completion and go-to-definition | scripted session: completion → 106 names (user `fact`, record `Point`, builtin `upper`); definition at `fact` → line 1, at `p:x` → line 0 (the `record`), unknown → `null` |
| records build and read back | `brev run examples/records.brev` → `точка: 3 4`, `сдвиг: 13 14`, `длина отрезка: 7` |
| inference crosses clause boundaries | `f(x) = x + 1.` + `f("a").` → `E-TYPE аргумент \`f\`: число против строка` |
| the VM does not change meaning | `python3 tests/vm_diff.py` → 21 files, 0 differences (3 consecutive runs; records, macros, variants and scripts included) |
| the VM is faster where it counts | `python3 tests/vm_bench.py` → 1.51× on `sum_to(200000)`, 1.24× on `fib(22)`; after W1 P2: 2.28× pipeline, 1.57× `fib(22)` |
| a bundle runs without module files | `brev pack examples/modules_demo.brev -o demo.brev` → `packed demo.brev: 11 line(s), no load(...) left`; unpacked and packed stdout are byte-identical on VM and `BREV_NO_VM=1`; a multi-module round-trip also deletes every module before running the packed file (CLI test `pack`) |
| pack fails cleanly | cycle → `E-PACK: cycle in load(): …a.brev -> …b.brev -> …a.brev`, exit 1; missing → `cannot load module`, exit 1; no entry → `pack: missing <ENTRY.brev>`, exit 2; `load().` → parse `E-PACK` |
| self-hosted tokenizer matches the Rust lexer | `brev tokens --lex` (Rust) vs `brev run examples/selfhost/tokenize.brev -- FILE` (BREV): `python3 tests/selfhost_diff.py` → 28 files, 18433 tokens, 0 differences; 24 cases in `examples/tests/selfhost_tokenizer_test.brev`; honest limits in `docs/SELFHOST.md` |
| self-hosted parser matches `brev ast` | Rust `brev ast FILE` vs `brev run examples/selfhost/parse.brev -- FILE` (BREV): `python3 tests/selfhost_parser_diff.py` → 26 files, 18187 tokens, 877 AST items (62827 chars), 0 differences, VM == tree, 1 explained skip (`item macro`); 66 cases in `examples/tests/selfhost_parser_test.brev`; parser.brev passes `check` (201 definitions, 162 `:any` clauses) and self-parses (≈55.0 MiB min `--max-alloc` of 64 MiB; 6.50M VM / 7.62M tree fuel steps of 10M) |
| self-hosted printer matches `brev fmt` | Rust `brev fmt FILE` vs `brev run examples/selfhost/print.brev -- FILE` (BREV): `python3 tests/selfhost_fmt_diff.py` → 12 comment-free fixtures, 106 lines, 2681 bytes, 12/12 byte-identical, 0 differences, VM == tree, idempotence + Rust AST preserved; 73 cases in `examples/tests/selfhost_printer_test.brev`; comments and `:any` annotations are not preserved (honest limits in `docs/SELFHOST.md`) |
| LSP answers a real editor session | scripted stdio run: `initialize` → capabilities, `didOpen` broken file → 2 × `E-TYPE` on lines 0 and 1, clean file → `[]`, protocol shutdown → `null`, exit 0 |
| `check --types` catches real mistakes | a file with `"текст" + 5`, `upper(42)`, `len(3)`, `map(1 …)`, `"x" - 1`, `if 5 then …` → 6 × `E-TYPE` |
| `check` (strict types) has no false positives | `brev check examples/*.brev` → diagnostics only in `broken.brev`; `health.brev` in tools is clean |
| CI green on two platforms | `gh run list` → `success` for the linux and windows jobs |
| scripts run from a shebang | `brev install` → `which brev` → `./examples/shebang.brev` → `файлов .brev в /tmp: N` (N counted live), exit 0 |
| hot reload in one process | `brev watch examples/live.brev` + three saves → `frame: 0 10` → `frame: 0 100` → `frame: 0 1000`, three `[reload]` lines |
| `cond` evaluates only the taken branch | `cond false then undefined_fn() else 42.` → `42` |
| macros are user-defined control forms | `brev run examples/macros.brev` → `unless(1 > 2 …) → сработало`, `twice(21) → 42`, `my_or → true true` |
| macro arguments stay unevaluated | `unless(true undefined_fn())` → `nil`, no `E-UNBOUND`: the unused branch is never evaluated |
| regex on real data | `brev run examples/regex_report.brev` → 51 lines matched in `/proc/meminfo`, `MemTotal` → 14 GB |
| modules reuse code | `brev run examples/modules_demo.brev` → `sum 108 mean 18 spread 38` from `lib/stats.brev` |
| glob is portable | `len(glob("./**/*.rs"))` → 65 files in the tools repo; the same pattern written with `\` returns the same |
| errors before execution | `area(w h) = w * h.` then `area(2)` → `E-ARITY` at parse time |
| effects are gated | `read("…")` without `caps(:fs)` → `E-CAP`; `attempt(\() read("x"))` → the denial **escapes** the handler |
| no hangs, no aborts | `spin(0)` → `E-DEPTH`; a 100 000-element map with `--fuel 1000` → `E-FUEL`; both exit 1 |
| canonical form is idempotent | `brev fmt a > b` then `brev fmt b > c` → `diff` empty |
| one-command fix | `brev check f.brev --fix` → `fix: added caps(:fs).`, then `ok`, exit 0 |
| glue script end to end | `brev run examples/glue.brev` → JSON → dict → counter → `exec` → `attempt`, 0.003 s |
| 200 000-element pipeline | 0.058 s |
| 300 000 recursive calls | `--stack-mb 1024 --max-depth 400000` → `300000`, exit 0 (see [Limits](#limits)) |
| binary size | 1944592 bytes, zero crates (release, Linux) |

## Limits

Named, measured, not hidden:

- **Recursion is bound by the native stack.** With the default 32 MB stack the ceiling is
  **15 360 calls**: `--max-depth` above it is clamped with a warning and the process returns
  `E-DEPTH`, never a stack-overflow abort. The ceiling scales with `--stack-mb`; 300 000 calls
  need 1 GB and do succeed. Tail-call elimination is not implemented — use an accumulator.
- **Regex is a subset**: `.` `*` `+` `?`, character classes, `\d \w \s` (and negations),
  line-aware `^`/`$`, escaping. Not supported: alternation, capture groups, lazy quantifiers,
  backreferences.
- **`dump` writes definitions and data bindings, not side effects.** An image reloads the same
  functions and values; the original top-level `println` clauses are not replayed.
- **Macros are templates, not hygienic macros.** `,name` substitutes a form into a template that
  is then evaluated in the caller's scope; a template symbol can capture a caller variable of the
  same name. No `gensym`, no nested quasiquote, no macro-expansion trace in diagnostics.
- **Inference is HM with per-call instantiation**: a function whose parameter type is never
  constrained (`id(x) = x`) is usable at several types, while a body that fixes the type
  (`x + 1`) stays monomorphic and a bad call is reported. There are no parameter type
  annotations and no row-polymorphic *functions* yet (row variables are inferred for
  structural records); `nil` unifies with every type (no option types). The strict lens is a
  best-effort pass with named holes (`E-DYN`, `:any`) — not a soundness proof.
- **Verification is a fragment, not a prover.** `W-PARTIAL` uses a DBM interval solver over
  linear guards, `W-TERM` uses size-change graphs, `ensures` is checked only for constant and
  affine bodies. Nonlinear arithmetic (`x * x`), `%`, string/list conditions and user-defined
  predicates are **opaque**: the analysis answers "unknown" and stays silent. There is no
  SMT solver, no model checker, and all of it is opt-in (`--totality`, `--contracts`); the
  checker never blocks execution.
- **No GC, but a deterministic allocation budget caps heap growth.** Values are `Rc`-shared and
  reference cycles are never collected (the image lives until the process exits). Since W7,
  `--max-alloc N` / `BREV_MAX_ALLOC` / `BrevCtx::max_alloc` bound the cumulative bytes of values
  produced by strings, lists, dicts, records and builtins (default **64 MiB**; `0` = unlimited).
  The check runs before a known-size allocation (`+`, `repeat`, `range`, `push`) and is charged
  on every produced value; exceeding it is `E-LIMIT`, enforced identically by the tree walker
  and the bytecode VM and **not** catchable by `attempt`/`try`. Honest limits: this is an
  allocation-*traffic* budget, not a live-heap/GC measurement — it is shallow (Rc-shared parts
  are not counted twice), cumulative (repeated copies count each time) and does not reclaim
  Rc cycles; `--fuel`/`--max-depth` still bound steps and stack.
- **Single-threaded by design; concurrency belongs to the host.** There are no threads, channels,
  async tasks or actors: `brev` runs one image on one OS thread (the CLI spawns a worker only to
  get a 32 MB stack). The eikon path is the concurrency story: a host runs several isolated
  `brev_eval_ctx` calls (each with its own fresh VM, env, caps mask and budget) on its own
  threads/schedulers. There is no shared image or in-language synchronisation — `Vm` is not
  `Send`/`Sync`; one call is one program.
- **No namespaces.** The runtime image is flat. `export names…` is a static visibility
  contract for `check`/`LSP` only — `load()` still defines every name in the image, so a
  module cannot truly hide a private helper from another script. `undef` removes a name
  from the image at runtime.
- **Small standard library, no packages.** `examples/lib` (`str`, `list`, `map`, `math`,
  `test`, `fmt`) and the twelve `examples/scripts` (7 glue scripts + 5 eikon scripts) are the
  whole library story; there is no package manager, registry, versioning, manifest or
  dependency resolution (W7/W8 deliberately did not invent a package syntax). `brev pack` is a
  single-file module bundler, not a package system: it inlines literal top-level `load("…")`
  paths only — computed paths, conditional loads and dynamic `load(expr)` stay runtime-only
  and are rejected by `pack`. The self-hosting experiment now has a BREV **tokenizer (W8), a
  subset parser (W9–W11) and a printer/canonical subset formatter (W10–W11)** — not a self-hosted
  compiler: there is no checker/full-fmt/VM in BREV yet, comments and `:any` annotations are
  not preserved, the parser covers variants/case/contracts/export/undef/`is` but still no
  macros/quasiquote/quote, identifiers are ASCII-only, and there are still no mutable
  collections/strings (the parser works by passing tokens as arguments and using a `reduce`
  driver; its own source needs ≈55.0 MiB of the default 64 MiB allocation budget and ≈6.5M/7.6M
  fuel steps of 10M on VM/tree, so larger files would still hit `E-LIMIT`/`E-FUEL`). Details:
  `docs/SELFHOST.md`.
- **REPL is plain stdin**: no line editing, history or completion; a multi-clause definition
  is submitted by a blank line, and buffered input at EOF is executed once before exit.
- **The LSP has no signature help or type-aware completion**; completion is a flat name list;
  go-to-definition follows one level of `load(…)` (it does not recurse through nested
  modules); diagnostics are published on open/change only (no workspace-wide analysis).
- **`brev serve` runs only pure programs** and keeps no state between requests (no live image in
  the sense of `watch`); it is a request/response endpoint, not a REPL over the network.
- **The VM is not a full compilation tier**: it covers clause bodies, not top-level code; closures
  and lambdas still run on the tree walker, so higher-order code sees no gain (measured: 1.00× on
  a builtin-bound pipeline).
- **`pack`/`build` are bundling, not AOT**: one file out, still source. Cranelift codegen would add a large
  dependency and is deliberately not taken; the embedding ABI is a C library, not machine code.
- **The embedding ABI is one-shot**: `brev_eval` / `brev_eval_ctx` parse and run a program in a
  fresh image — there is no incremental image handle, no callback API and no way to return a value
  that is not text. `brev_eval_ctx` adds effect hooks (`BrevVtable`) and a caps mask, so a host
  without a desktop OS (eikon) can supply its own FS/time/random/TCP; the core links no networking.
- **Network is a minimal client**: plain `http://` only (no TLS/`https`, redirects, proxy,
  chunked trailers), TCP client only (no `listen/accept`, so `brev serve` is still Rust), and
  `:net` needs a host vtable — the CLI installs one, bare `brev_eval` does not.
- **Not yet**: AOT codegen, an incremental embedding image, in-language threads/channels,
  packages/manifests, hygienic macros, a GC (the allocation budget is not a collector), mutable
  collections/strings, and a self-hosted checker/full-fmt/VM (the tokenizer, a subset parser and
  a subset printer exist).
- Python is not replaced wholesale: no standard library to speak of, no ecosystem. What is
  replaced is the file/text/JSON glue where a shell script or a Python one-liner used to be.

## Roadmap

- [x] **M0** clauses, guards, pipes, placeholders, caps, fuel, depth, `check`, `watch`, `repl`
- [x] **M1** `fmt` (idempotent canonical form), image dump, `check --fix`, `\(x) body` lambdas, quoted data
- [x] **M2a** `dict` + JSON (zero deps) + `try`/`attempt` + `exec` under `:proc` + string `+`
- [~] **M2b** `check --types` with unification + let-polymorphism ✅ · records ✅ · bytecode VM ✅ (1.24–1.51×) · [ ] arenas
- [x] **M2c** `glob`/`ls` and path operations under `:fs` (the Bash-glue set), portable separators
- [x] **M3** regex, `format`, `load` modules, `cond`, 13 everyday primitives, `brev install` + shebang, template macros (non-hygienic)
- [~] **M4** single-file bundling ✅, embedding ABI (`libbrev.so`, C) ✅ · [ ] AOT via cranelift (rejected: needs a dependency), incremental image handle
- [x] **M5** LSP: diagnostics, completion, go-to-definition (incl. `load`), formatting, hover ✅ · networked live image (`brev serve`) ✅
- [x] **W1** in-language `brev test`, `check`-follows-`load` fixes, perf P2 (call-site inline cache, superinstructions)
- [x] **W2** patterns in clause heads + Maranget decision tree + pattern diagnostics
- [x] **W3** strict typing by default, structural rows, `variant`/`case`, unified signatures
- [x] **W4** effect profiles, `W-PARTIAL`/`W-TERM` with witnesses, `needs`/`ensures` contracts
- [x] **W5** `brev_eval_ctx` effect vtable, `:net` client, `examples/lib` and 7 real scripts
- [x] **W6** REPL error recovery, `export`/`undef`, LSP over W4/W5, 0.22.0 release polish
- [x] **W7** `--max-alloc` heap budget with `E-LIMIT` (tree+VM, CLI/env/`BrevCtx`), 5 eikon scripts on
  `brev_eval_ctx` hooks + 79 cases, explicit single-threaded concurrency stance, 0.23.0 release polish
- [x] **W8** `brev pack` strict single-file bundler (cycle/missing/non-literal diagnostics, round-trip
  VM/tree test), `brev tokens --lex`, self-hosting tokenizer in BREV (24 cases + diff runner
  24 files/6133 tokens/0 diffs), `docs/SELFHOST.md`, 0.24.0 release polish; still **no** package manifest
- [x] **W9** self-hosted parser in BREV for a documented subset (42 cases), Rust `brev ast` reference
  dump + `tests/selfhost_parser_diff.py` (22 files/12200 tokens/609 AST items/0 diffs, 3 explained
  skips, VM == tree), zero new syntax (no mutable buffers needed for this scale), VM runtime-error
  fallback fix, 0.25.0 release polish; still **no** self-hosted checker/fmt/VM and no package manifest
- [x] **W10** self-hosted printer/canonical subset formatter in BREV (48 cases), `brev fmt` diff
  harness on 9 comment-free fixtures (88 lines/2025 bytes/9 exact/0 diffs, VM == tree, idempotence
  + AST round-trip), docs/roadmap updated (tokenizer ✅ parser ✅ printer ✅, checker/full-fmt/VM
  not yet, comments/`:any` not preserved), 0.26.0 release polish; still **no** package manifest
- [x] **W11** self-hosted subset extended (variants, ctor patterns, case, contracts,
  export/undef, `is`), parser corpus 26/27 files, printer 12 fixtures / 73 cases, parser 66
  cases, tokenizer/parser optimizations + allocation-accounting fix (≈55 MiB self-parse),
  0.27.0 release polish; still **no** package manifest
- [ ] **W12 (proposed)** mutable buffers/strings (or arenas) for larger self-hosting inputs,
  macros/quasiquote in the subset, checker/full-fmt/VM in BREV, package manifest only with a
  written spec

## Files

[`.github/workflows/`](.github/workflows) · [`crates/`](crates) · [`docs/`](docs) ·
[`examples/`](examples) · [`CHANGELOG.md`](CHANGELOG.md) · [`LICENSE`](LICENSE)
