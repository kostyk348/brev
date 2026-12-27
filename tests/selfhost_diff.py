#!/usr/bin/env python3
"""W8 self-hosting differential: BREV tokenizer vs the Rust lexer.

Runs `brev tokens --lex FILE` (Rust lexer in crates/brev-core/src/parse.rs)
and `brev run examples/selfhost/tokenize.brev -- FILE` (tokenizer written in
BREV, examples/selfhost/tokenizer.brev) on the same sources and compares the
token streams: kind, line, and lexeme (numeric values for int/float, decoded
value for strings). Comments are skipped by both. Any mismatch is a failure.

Covered subset and honest limits: docs/SELFHOST.md.
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BREV = ROOT / "target/release/brev"
SELFHOST = ROOT / "examples/selfhost/tokenize.brev"

CASES = [ROOT / "examples/selfhost/fixtures/syntax.brev"]
CASES += sorted((ROOT / "examples").glob("*.brev"))
CASES += sorted((ROOT / "examples/lib").glob("*.brev"))
CASES += sorted((ROOT / "examples/selfhost").glob("*.brev"))


def rust_tokens(path: Path) -> list[dict]:
    done = subprocess.run(
        [str(BREV), "tokens", "--lex", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    if done.returncode != 0:
        raise RuntimeError(f"rust lex failed rc={done.returncode}: {done.stderr.strip()}")
    return json.loads(done.stdout)["tokens"]


def brev_tokens(path: Path) -> list[dict]:
    done = subprocess.run(
        [str(BREV), "run", str(SELFHOST), "--", str(path.relative_to(ROOT))],
        capture_output=True,
        text=True,
        timeout=120,
        cwd=ROOT,
    )
    if done.returncode != 0:
        raise RuntimeError(f"brev tokenizer failed rc={done.returncode}: {done.stderr.strip()}")
    return json.loads(done.stdout)


def norm(tok: dict) -> tuple:
    kind = tok["kind"]
    if kind == "str":
        value = tok.get("value")
        return (kind, tok["line"], value)
    if kind in ("int", "float"):
        text = tok["lexeme"]
        try:
            num = float(text) if kind == "float" else int(text)
        except ValueError:
            num = text
        return (kind, tok["line"], num)
    return (kind, tok["line"], tok["lexeme"])


failures = 0
total_tokens = 0
for path in CASES:
    try:
        rust = [norm(t) for t in rust_tokens(path)]
        brev = [norm(t) for t in brev_tokens(path)]
    except Exception as exc:  # noqa: BLE001 - report and continue
        failures += 1
        print(f"FAIL {path.relative_to(ROOT)}: {exc}")
        continue
    total_tokens += len(rust)
    if rust == brev:
        print(f"OK   {path.relative_to(ROOT)}  {len(rust)} tokens")
        continue
    failures += 1
    print(f"DIFF {path.relative_to(ROOT)}  rust={len(rust)} brev={len(brev)}")
    shown = 0
    for i, (a, b) in enumerate(zip(rust, brev)):
        if a != b:
            print(f"  token {i}: rust={a} brev={b}")
            shown += 1
            if shown >= 5:
                break
    if len(rust) != len(brev) and shown == 0:
        extra = rust[len(brev):] or brev[len(rust):]
        print(f"  length differs, first extra={extra[0]}")

print(f"\nсравнено {len(CASES)} файлов, {total_tokens} токенов, расхождений: {failures}")
sys.exit(1 if failures else 0)
