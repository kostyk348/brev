#!/usr/bin/env python3
"""W9 self-hosting differential: BREV parser vs the Rust AST dump.

Runs `brev ast FILE` (crates/brev-core/src/parse.rs::ast_dump) and
`brev run examples/selfhost/parse.brev -- FILE` (parser written in BREV:
examples/selfhost/parser.brev over examples/selfhost/tokenizer.brev) on the
same sources and compares the canonical s-expression AST. For every compared
file the BREV parser is also run with BREV_NO_VM=1 (tree walker) and must
produce the same AST as the bytecode VM.

Files outside the documented subset are refused by `brev ast` with
`E-AST: FILE: outside AST subset: <reason>`; the runner counts them as
explained skips (reason histogram printed). Any mismatch / BREV failure on a
file the Rust dump accepts is a failure.

Subset and honest limits: docs/SELFHOST.md.
"""
import json
import os
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BREV = ROOT / "target/release/brev"
PARSE = ROOT / "examples/selfhost/parse.brev"

CASES = sorted((ROOT / "examples/selfhost").glob("*.brev"))
CASES += sorted((ROOT / "examples").glob("*.brev"))
CASES += sorted((ROOT / "examples/lib").glob("*.brev"))


def rust_ast(path: Path) -> tuple[int, str, str]:
    done = subprocess.run(
        [str(BREV), "ast", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    return done.returncode, done.stdout, done.stderr


def brev_ast(path: Path, no_vm: bool = False) -> tuple[int, str, str]:
    env = dict(os.environ)
    if no_vm:
        env["BREV_NO_VM"] = "1"
    done = subprocess.run(
        [str(BREV), "run", str(PARSE), "--", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
        env=env,
    )
    return done.returncode, done.stdout, done.stderr


def token_count(path: Path) -> int:
    done = subprocess.run(
        [str(BREV), "tokens", "--lex", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    if done.returncode != 0:
        return 0
    return len(json.loads(done.stdout)["tokens"])


failures = 0
skipped = Counter()
total_tokens = 0
total_items = 0
total_chars = 0
compared = 0

for path in CASES:
    rel = path.relative_to(ROOT)
    rc, rust_out, rust_err = rust_ast(path)
    if rc != 0:
        first = (rust_err.strip().splitlines() or ["E-AST: unknown"])[0]
        reason = first.split("outside AST subset: ", 1)[-1]
        skipped[reason] += 1
        print(f"SKIP {rel}  ({reason})")
        continue
    brev_rc, brev_out, brev_err = brev_ast(path)
    tree_rc, tree_out, tree_err = brev_ast(path, no_vm=True)
    rust = rust_out.rstrip("\n")
    brev = brev_out.rstrip("\n")
    tree = tree_out.rstrip("\n")
    if brev_rc != 0 or tree_rc != 0:
        failures += 1
        print(f"FAIL {rel}  brev_rc={brev_rc} tree_rc={tree_rc}")
        for label, err in (("brev", brev_err), ("tree", tree_err)):
            if err.strip():
                print(f"  {label}: {err.strip().splitlines()[0]}")
        continue
    if rust != brev or rust != tree:
        failures += 1
        print(f"DIFF {rel}  rust={len(rust)} brev={len(brev)} tree={len(tree)}")
        rust_lines = rust.splitlines()
        brev_lines = brev.splitlines()
        tree_lines = tree.splitlines()
        shown = 0
        for i in range(max(len(rust_lines), len(brev_lines), len(tree_lines))):
            a = rust_lines[i] if i < len(rust_lines) else "<missing>"
            b = brev_lines[i] if i < len(brev_lines) else "<missing>"
            c = tree_lines[i] if i < len(tree_lines) else "<missing>"
            if a != b or a != c:
                print(f"  item {i + 1}:")
                print(f"    rust: {a[:240]}")
                print(f"    brev: {b[:240]}")
                if c != b:
                    print(f"    tree: {c[:240]}")
                shown += 1
                if shown >= 5:
                    break
        continue
    compared += 1
    tokens = token_count(path)
    total_tokens += tokens
    total_items += len(rust.splitlines()) if rust else 0
    total_chars += len(rust)
    print(f"OK   {rel}  {tokens} tokens, {len(rust.splitlines())} AST item(s)")

reasons = ", ".join(f"{reason} ×{count}" for reason, count in skipped.most_common())
print(
    f"\nсравнено {compared} файлов, {total_tokens} токенов, "
    f"{total_items} строк AST ({total_chars} символов); "
    f"VM == дерево; пропущено {sum(skipped.values())}"
    + (f" ({reasons})" if reasons else "")
    + f"; расхождений: {failures}"
)
sys.exit(1 if failures else 0)
