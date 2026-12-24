<div align="center">

# BREV

**A clause-syntax language built for agents that write the code — and for the humans who have to read it later.**

`fact(n) = 1 when n <= 1.` · `fact(n) = n * fact(n - 1).` · hot reload · capability-gated effects · deterministic budgets

[![CI](https://github.com/kostyk348/brev/actions/workflows/ci.yml/badge.svg)](https://github.com/kostyk348/brev/actions/workflows/ci.yml)
[![tests](https://img.shields.io/badge/tests-118%20passing-22c55e)](#proofs)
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
| `--fuel`, `--max-depth`, `--stack-mb`, `caps(...)` | an agent cannot hang the process or touch the disk uninvited |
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
cargo build --release --offline   # zero dependencies, ≈950 KB (954248 bytes)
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
| `brev repl` | live image; a blank line submits a pasted multi-clause group |
| `brev watch <file>` | hot reload on save, image and state kept |
| `brev fmt <file> [--write\|--check]` | canonical form; idempotent, `--check` exits 3 when a file is not canonical |
| `brev dump <file> [--out img]` | definitions and data bindings back to source, sorted |
| `brev check <file> [--json] [--fix] [--types]` | static diagnostics; `--fix` adds the missing `caps(...)` declaration; `--types` reports obvious type mismatches |
| `brev tokens <file...>` | token budget: chars, lines, lexemes, approximate subwords |
| `brev install [--dir D]` | copy the binary to `~/.local/bin` (or `D`) for shebang scripts |
| `brev build <file> [-o out]` | inline every `load(…)` into one self-contained program |
| `brev lsp` | language server on stdio: diagnostics for editors (see [`editors/`](editors)) |
| `brev caps` | list capabilities |

Global flags: `--fuel N` (step budget), `--max-depth N` (recursion budget),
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
brev version: 0.20.0
program 0: {"ok":true,"value":"5050"}
program 1: {"ok":true,"value":"7"}                       ← records work through the ABI
program 2: {"ok":false,"error":"clause is not terminated","kind":"parse","line":1}
program 3: {"ok":false,"error":"recursion depth 512 exceeded","kind":"runtime","code":"E-DEPTH"}
null source: {"ok":false,"error":"источник не читается как UTF-8 или равен NULL"}
virtual read: {"ok":true,"value":"\"virtual hello\""} (hook calls=1)
without caps: {"ok":false,"error":"`read` requires capability :fs","kind":"runtime","code":"E-CAP"} (hook calls delta=0)
no fs hook: {"ok":false,"error":"`read` is not provided by this host (missing `fs_read` hook for :fs)","kind":"runtime","code":"E-CAP"}
host mask denies: {"ok":false,"error":"capability :fs is not granted by the host context (`read`)","kind":"runtime","code":"E-CAP"}
argv: {"ok":true,"value":"(\"alpha\" \"beta\")"}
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

**Zero false positives** on all 15 shipped examples and on the tools `health.brev`. No
let-polymorphism: a function that is used with two different types in the same program is
reported rather than generalised. `len` accepts any container, so it binds nothing.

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

## Ship one file (M4 slice)

```bash
brev build examples/modules_demo.brev -o demo.brev
# built demo.brev: 11 line(s), no load(...) left
brev run demo.brev        # identical output, no module files needed
```

`load(…)` is resolved relative to the current directory first and to the loading file second, so a
bundle behaves like the original. Cycles are cut by canonical path, and the bundled program no
longer needs `caps(:fs)` for loading: the filesystem effect disappears with the modules.

**This is bundling, not machine-code AOT** — the output is still BREV source. Cranelift AOT and a
Rust FFI layer stay open in M4 and would add a dependency.

## Editor integration (M5)

`brev lsp` speaks JSON-RPC over stdio: diagnostics, **completion**, **go-to-definition**
(including across `load(…)`) and **formatting on request**. Neovim:

```lua
vim.lsp.start({ name = "brev", cmd = { "brev", "lsp" }, root_dir = vim.fn.getcwd() })
```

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
| modules | `load("path")` under `:fs`, cycle-safe, idempotent |
| macros | `macro name(params…) = `template` with `,param` substitution; arguments are forms, evaluated only when the expansion reaches them |
| processes (`:proc`) | `exec(cmd args…)` → `{code out err}`; `args()` under `:env` |
| network (`:net`, W5) | `net_connect(host port [timeout_ms])`, `tcp_send(fd s)`, `tcp_recv(fd n)`, `tcp_close(fd)`, `http_get(url [timeout_ms])` → `{status headers body}` (plain HTTP, no TLS) |

Paths always use `/` as the canonical separator: `glob`, `dirname`, `basename` and `path_join`
accept `\` as well and return `/`, so one script runs unchanged on Linux and Windows.

## Proofs

Every number below is from a real run on this machine — Linux 7.0.0, AMD Ryzen 7 7840HS,
rustc 1.99.0, release profile. CI runs the same suite on `ubuntu-latest` and `windows-latest`.

| Claim | Evidence |
|---|---|
| 118 tests, all green | `cargo test` → `118 passed; 0 failed` |
| the network image runs and refuses effects | `brev serve` + `curl`: `GET /` → 200 (631 bytes), pure program → `{"ok":true,"value":"5050"}`, `caps(:fs)` → `{"ok":false,…}` |
| C can embed the language | `cc examples/embed.c -Ltarget/release -lbrev` → `{"ok":true,"value":"5050"}`, errors come back as JSON values |
| LSP follows `load(…)` | scripted session: `double` used in `main.brev` resolves to `file:///…/lib.brev` line 0 |
| LSP formats on request | `x   =   1.` + `y=2.` → one edit with `x = 1.\ny = 2.\n`; an unparsable file → no edits |
| polymorphic functions are instantiated per call | `id(x) = x.` used with `1` and `"s"` → no diagnostics, while `f(x) = x + 1. f("a").` still reports `E-TYPE` |
| LSP completion and go-to-definition | scripted session: completion → 106 names (user `fact`, record `Point`, builtin `upper`); definition at `fact` → line 1, at `p:x` → line 0 (the `record`), unknown → `null` |
| records build and read back | `brev run examples/records.brev` → `точка: 3 4`, `сдвиг: 13 14`, `длина отрезка: 7` |
| inference crosses clause boundaries | `f(x) = x + 1.` + `f("a").` → `E-TYPE аргумент \`f\`: число против строка` |
| the VM does not change meaning | `python3 tests/vm_diff.py` → 15 examples, 0 differences (records and macros included) |
| the VM is faster where it counts | `python3 tests/vm_bench.py` → 1.51× on `sum_to(200000)`, 1.24× on `fib(22)` |
| a bundle runs without module files | `brev build examples/modules_demo.brev -o demo.brev` → 11 lines, zero `load(` left; `brev run demo.brev` prints the same three lines as the original |
| LSP answers a real editor session | scripted stdio run: `initialize` → capabilities, `didOpen` broken file → 2 × `E-TYPE` on lines 0 and 1, clean file → `[]`, protocol shutdown → `null`, exit 0 |
| `check --types` catches real mistakes | a file with `"текст" + 5`, `upper(42)`, `len(3)`, `map(1 …)`, `"x" - 1`, `if 5 then …` → 6 × `E-TYPE` |
| `check --types` has no false positives | all 15 shipped examples plus the tools `health.brev` → 0 `E-TYPE` |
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
| binary size | 954248 bytes, zero crates |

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
  (`x + 1`) stays monomorphic and a bad call is reported. There are no type annotations, no
  record subtyping and no row polymorphism, and `nil` unifies with every type (no option types).
- **The LSP has no signature help**; completion is a flat name list without type information;
  go-to-definition follows one level of `load(…)` (it does not recurse through nested modules).
- **`brev serve` runs only pure programs** and keeps no state between requests (no live image in
  the sense of `watch`); it is a request/response endpoint, not a REPL over the network.
- **The VM is not a full compilation tier**: it covers clause bodies, not top-level code; closures
  and lambdas still run on the tree walker, so higher-order code sees no gain (measured: 1.00× on
  a builtin-bound pipeline).
- **`build` is bundling, not AOT**: one file out, still source. Cranelift codegen would add a large
  dependency and is deliberately not taken; the embedding ABI is a C library, not machine code.
- **The embedding ABI is one-shot**: `brev_eval` / `brev_eval_ctx` parse and run a program in a
  fresh image — there is no incremental image handle, no callback API and no way to return a value
  that is not text. `brev_eval_ctx` adds effect hooks (`BrevVtable`) and a caps mask, so a host
  without a desktop OS (eikon) can supply its own FS/time/random/TCP; the core links no networking.
- **Network is a minimal client**: plain `http://` only (no TLS/`https`, redirects, proxy,
  chunked trailers), TCP client only (no `listen/accept`, so `brev serve` is still Rust), and
  `:net` needs a host vtable — the CLI installs one, bare `brev_eval` does not.
- **Not yet**: full type inference (`--strict`), records, a bytecode VM, a package ecosystem.
- Python is not replaced wholesale: no standard library, no ecosystem. What is replaced is the
  file/text/JSON glue where a shell script or a Python one-liner used to be.

## Roadmap

- [x] **M0** clauses, guards, pipes, placeholders, caps, fuel, depth, `check`, `watch`, `repl`
- [x] **M1** `fmt` (idempotent canonical form), image dump, `check --fix`, `\(x) body` lambdas, quoted data
- [x] **M2a** `dict` + JSON (zero deps) + `try`/`attempt` + `exec` under `:proc` + string `+`
- [~] **M2b** `check --types` with unification + let-polymorphism ✅ · records ✅ · bytecode VM ✅ (1.24–1.51×) · [ ] arenas
- [x] **M2c** `glob`/`ls` and path operations under `:fs` (the Bash-glue set), portable separators
- [x] **M3** regex, `format`, `load` modules, `cond`, 13 everyday primitives, `brev install` + shebang, template macros (non-hygienic)
- [~] **M4** single-file bundling ✅, embedding ABI (`libbrev.so`, C) ✅ · [ ] AOT via cranelift (rejected: needs a dependency), incremental image handle
- [x] **M5** LSP: diagnostics, completion, go-to-definition (incl. `load`), formatting, hover ✅ · networked live image (`brev serve`) ✅

## Files

[`.github/workflows/`](.github/workflows) · [`crates/`](crates) · [`docs/`](docs) ·
[`examples/`](examples) · [`CHANGELOG.md`](CHANGELOG.md) · [`LICENSE`](LICENSE)
