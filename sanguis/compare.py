#!/usr/bin/env python3
"""sanguis comparer — diff the Blood (pkg/vt) dump against the Rust (tadd-vt) dump.

Usage: compare.py <corpus.json> <rust.jsonl> <blood.jsonl> [expected-diffs.json]

Both dumps are one JSON object per line: {"name","text","cursor":[r,c],"alt"}.
Statuses:
  PASS   identical
  DIFF*  differs, and the case is classified in expected-diffs.json
  FAIL   differs and is not classified (or one side is missing the case)
Exit code 0 when there is no FAIL, 1 otherwise.
"""
import json
import sys
from pathlib import Path


def load_jsonl(path):
    out = {}
    order = []
    with open(path, encoding="utf-8") as f:
        for ln, line in enumerate(f, 1):
            line = line.strip()
            if not line:
                continue
            try:
                d = json.loads(line)
            except json.JSONDecodeError as e:
                sys.exit(f"{path}:{ln}: bad JSON: {e}")
            for key in ("name", "text", "cursor", "alt"):
                if key not in d:
                    sys.exit(f"{path}:{ln}: record missing `{key}`")
            if d["name"] in out:
                sys.exit(f"{path}:{ln}: duplicate case name {d['name']!r}")
            out[d["name"]] = d
            order.append(d["name"])
    return out, order


def field_diff(r, b):
    parts = []
    for key in ("text", "cursor", "alt"):
        if r[key] != b[key]:
            parts.append(f"{key}: blood={b[key]!r} rust={r[key]!r}")
    return "; ".join(parts)


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__ or "usage: compare.py <corpus.json> <rust.jsonl> <blood.jsonl> [expected-diffs.json]")
    corpus_path, rust_path, blood_path = sys.argv[1:4]
    whitelist_path = sys.argv[4] if len(sys.argv) > 4 else None

    corpus = json.loads(Path(corpus_path).read_text(encoding="utf-8"))
    names = [c["name"] for c in corpus["cases"]]
    whitelist = {}
    if whitelist_path and Path(whitelist_path).exists():
        whitelist = json.loads(Path(whitelist_path).read_text(encoding="utf-8")).get("cases", {})

    rust, _ = load_jsonl(rust_path)
    blood, _ = load_jsonl(blood_path)

    fails = []
    missing = [n for n in names if n not in rust or n not in blood]
    extra = sorted((set(rust) | set(blood)) - set(names))
    for n in missing:
        fails.append((n, "missing from " + ("rust" if n not in rust else "blood") + (" and blood" if n not in rust and n not in blood else "") + " dump"))
    for n in extra:
        fails.append((n, "not in corpus"))

    passed = classified = 0
    stale = []
    print(f"sanguis: differential pkg/vt (Blood) vs tadd-vt (Rust) — {len(names)} cases")
    for n in names:
        if n not in rust or n not in blood:
            print(f"FAIL  {n}: missing from {'rust and blood' if n not in rust and n not in blood else ('rust' if n not in rust else 'blood')} dump")
            continue
        r, b = rust[n], blood[n]
        if r == b:
            if n in whitelist:
                stale.append(n)
            passed += 1
            print(f"PASS  {n}")
        elif n in whitelist:
            classified += 1
            w = whitelist[n]
            print(f"DIFF* {n}  [{w.get('kind', 'expected')}]")
            print(f"        {field_diff(r, b)}")
            print(f"        why: {w.get('why', '')}")
        else:
            fails.append((n, field_diff(r, b)))
            print(f"FAIL  {n}")
            print(f"        {field_diff(r, b)}")

    for n in stale:
        print(f"WARN  whitelist entry {n!r} is no longer a diff (remove it from expected-diffs.json)")
    print()
    print(f"sanguis summary: total={len(names)} pass={passed} classified_diff={classified} fail={len(fails)}")
    if fails:
        print(f"sanguis summary: {len(fails)} unclassified failure(s): {', '.join(n for n, _ in fails)}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
