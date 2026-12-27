#!/usr/bin/env python3
"""W10 self-hosting differential: BREV printer vs Rust `brev fmt`.

Runs `brev fmt FILE` (crates/brev-core/src/fmt.rs) and
`brev run examples/selfhost/print.brev -- FILE` (printer written in BREV:
examples/selfhost/printer.brev over parser.brev over tokenizer.brev) on the
same comment-free subset fixtures and compares the canonical source
byte-for-byte.

For every fixture the harness also checks the two printer properties:
  * parse(print(parse(src))) == parse(src)  (the Rust `brev ast` dump matches)
  * print(print(parse(src))) == print(parse(src))  (idempotent)
and runs the BREV printer with BREV_NO_VM=1 (tree walker); VM == tree.

Honest scope: fixtures live in examples/selfhost/fixtures/fmt_*.brev and are
comment-free because the W9/W10 parser does not retain comments. Rust
`brev fmt` also drops comments, but the fixtures keep the comparison free of
comment-normalization assumptions. `:any` clause annotations are not in the
parser AST (documented limit): fixtures avoid them; existing subset files
that use `:any` are not part of this exact-match gate (they differ only by the
dropped annotation — see docs/SELFHOST.md).

Any mismatch or BREV failure is a failure (exit 1).
"""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BREV = ROOT / "target/release/brev"
PRINT = ROOT / "examples/selfhost/print.brev"

CASES = sorted((ROOT / "examples/selfhost/fixtures").glob("fmt_*.brev"))


def run_printer(path: Path, no_vm: bool = False) -> tuple[int, str, str]:
    env = dict(os.environ)
    if no_vm:
        env["BREV_NO_VM"] = "1"
    done = subprocess.run(
        [str(BREV), "run", str(PRINT), "--", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
        env=env,
    )
    return done.returncode, done.stdout, done.stderr


def rust_fmt(path: Path) -> tuple[int, str, str]:
    done = subprocess.run(
        [str(BREV), "fmt", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    return done.returncode, done.stdout, done.stderr


def rust_ast(path: Path) -> str:
    done = subprocess.run(
        [str(BREV), "ast", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    return done.stdout if done.returncode == 0 else ""


failures = 0
total_lines = 0
total_bytes = 0
exact = 0

for path in CASES:
    rel = path.relative_to(ROOT)
    pr_rc, pr_out, pr_err = run_printer(path)
    tree_rc, tree_out, tree_err = run_printer(path, no_vm=True)
    fmt_rc, fmt_out, fmt_err = rust_fmt(path)
    if fmt_rc != 0:
        failures += 1
        print(f"SKIP {rel}: rust fmt failed: {fmt_err.strip().splitlines()[0] if fmt_err.strip() else '?'}")
        continue
    if pr_rc != 0 or tree_rc != 0:
        failures += 1
        print(f"FAIL {rel}  brev_rc={pr_rc} tree_rc={tree_rc}")
        for label, err in (("brev", pr_err), ("tree", tree_err)):
            if err.strip():
                print(f"  {label}: {err.strip().splitlines()[0]}")
        continue
    if pr_out != tree_out:
        failures += 1
        print(f"DIFF {rel}  VM != tree")
        continue
    # Idempotence and reparse via the CLI on a temp file in the repo cache dir.
    lines = len(fmt_out.splitlines())
    total_lines += lines
    total_bytes += len(fmt_out.encode())
    if pr_out != fmt_out:
        failures += 1
        print(f"DIFF {rel}  printer={len(pr_out)} fmt={len(fmt_out)}")
        a = pr_out.splitlines()
        b = fmt_out.splitlines()
        shown = 0
        for i in range(max(len(a), len(b))):
            x = a[i] if i < len(a) else "<missing>"
            y = b[i] if i < len(b) else "<missing>"
            if x != y:
                print(f"  line {i + 1}:")
                print(f"    printer: {x[:240]}")
                print(f"    fmt    : {y[:240]}")
                shown += 1
                if shown >= 5:
                    break
        continue
    # Browser-free property checks: re-run the printer on its own output and
    # confirm the Rust AST dump of the printed source equals the original.
    tmp = ROOT / "examples/selfhost/fixtures" / ".fmt_tmp.brev"
    tmp.write_text(pr_out)
    try:
        rc2, pr2_out, pr2_err = run_printer(tmp)
        if rc2 != 0 or pr2_out != pr_out:
            failures += 1
            print(f"FAIL {rel}  not idempotent: rc={rc2} {pr2_err.strip()[:120]}")
            continue
        ast_src = rust_ast(path)
        ast_printed = rust_ast(tmp)
        if ast_src != ast_printed:
            failures += 1
            print(f"FAIL {rel}  rust AST changed after print")
            continue
    finally:
        tmp.unlink(missing_ok=True)
    exact += 1
    print(f"OK   {rel}  {lines} lines, {len(fmt_out.encode())} bytes, exact match")

print(
    f"\nсравнено {len(CASES)} фикстур, {total_lines} строк, {total_bytes} байт; "
    f"побайтово совпало {exact}; VM == дерево; расхождений: {failures}"
)
sys.exit(1 if failures else 0)
