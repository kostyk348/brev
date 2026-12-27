#!/usr/bin/env python3
"""sanguis comparer — diff the Blood (pkg/vt) dump against the Rust (tadd-vt) dump.

Usage:
  compare.py <corpus.json> <rust.jsonl> <blood.jsonl> [expected-diffs.json]
             [rust-bytewise.jsonl blood-bytewise.jsonl]

Every dump is one JSON object per line. Mandatory fields:
  {"name","text","cursor":[r,c],"alt"}
Optional extended fields (absent == empty/default):
  "styles": [[{"start","len","bold","dim","italic","underline","strike",
               "reverse","fg","bg"}]]   (per row RLE segments; underline 0..5;
                                         fg/bg 'default' | 'i:N' | 'rgb:RRGGBB')
  "responses": "hex"                 (bytes emitted in reply to DA/DSR/kitty queries)
  "scrollback": {"len": N, "tail": [rows]}  (last <=8 scrolled-off rows, text)
  "title": str, "cwd": str, "size": [cols, rows]

When the two extra bytewise dumps are given, compare.py also checks the
chunk-split property per engine: feeding every input byte-by-byte must yield
the same record as feeding it in one call.

Statuses:
  PASS   identical
  DIFF*  differs, and the case is classified in expected-diffs.json
  FAIL   differs and is not classified (or one side is missing the case)
Exit code 0 when there is no FAIL and no chunk-split violation, 1 otherwise.
"""
import json
import sys
from pathlib import Path

MANDATORY = ("name", "text", "cursor", "alt")
EXTENDED = ("styles", "responses", "scrollback", "title", "cwd", "size")
ALL_FIELDS = MANDATORY + EXTENDED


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
            for key in MANDATORY:
                if key not in d:
                    sys.exit(f"{path}:{ln}: record missing `{key}`")
            if d["name"] in out:
                sys.exit(f"{path}:{ln}: duplicate case name {d['name']!r}")
            out[d["name"]] = d
            order.append(d["name"])
    return out, order


def norm_seg(seg):
    return {
        "start": seg.get("start", 0),
        "len": seg.get("len", 0),
        "bold": bool(seg.get("bold", False)),
        "dim": bool(seg.get("dim", False)),
        "italic": bool(seg.get("italic", False)),
        "underline": seg.get("underline", 0),
        "strike": bool(seg.get("strike", False)),
        "reverse": bool(seg.get("reverse", False)),
        "fg": seg.get("fg", "default") or "default",
        "bg": seg.get("bg", "default") or "default",
    }


def norm_scrollback(sb):
    if not isinstance(sb, dict):
        return {"len": 0, "tail": []}
    return {"len": sb.get("len", 0), "tail": list(sb.get("tail", []) or [])}


def norm(d):
    styles = d.get("styles")
    if styles is None:
        styles = []
    styles = [[norm_seg(seg) for seg in row] for row in styles]
    return {
        "name": d["name"],
        "text": d["text"],
        "cursor": d["cursor"],
        "alt": d["alt"],
        "styles": styles,
        "responses": d.get("responses", "") or "",
        "scrollback": norm_scrollback(d.get("scrollback")),
        "title": d.get("title", "") or "",
        "cwd": d.get("cwd", "") or "",
        "size": d.get("size", [0, 0]) or [0, 0],
    }


def short(v, limit=420):
    s = repr(v)
    return s if len(s) <= limit else s[: limit - 3] + "..."


def field_diff(r, b):
    nr, nb = norm(r), norm(b)
    parts = []
    for key in ALL_FIELDS:
        if nr[key] != nb[key]:
            parts.append(f"{key}: blood={short(nb[key])} rust={short(nr[key])}")
    return "; ".join(parts)


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__ or "usage: compare.py <corpus.json> <rust.jsonl> <blood.jsonl> [expected-diffs.json] [rust-bw.jsonl blood-bw.jsonl]")
    corpus_path, rust_path, blood_path = sys.argv[1:4]
    whitelist_path = sys.argv[4] if len(sys.argv) > 4 else None
    bw_rust_path = sys.argv[5] if len(sys.argv) > 6 else None
    bw_blood_path = sys.argv[6] if len(sys.argv) > 6 else None

    corpus = json.loads(Path(corpus_path).read_text(encoding="utf-8"))
    names = [c["name"] for c in corpus["cases"]]
    whitelist = {}
    if whitelist_path and Path(whitelist_path).exists():
        whitelist = json.loads(Path(whitelist_path).read_text(encoding="utf-8")).get("cases", {})

    rust, _ = load_jsonl(rust_path)
    blood, _ = load_jsonl(blood_path)
    bw_rust = bw_blood = None
    if bw_rust_path and bw_blood_path:
        bw_rust, _ = load_jsonl(bw_rust_path)
        bw_blood, _ = load_jsonl(bw_blood_path)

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
        if norm(r) == norm(b):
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

    chunk_ok = chunk_fail = 0
    if bw_rust is not None and bw_blood is not None:
        print()
        print(f"sanguis: chunk-split invariance check ({len(names)} cases x 2 engines)")
        for n in names:
            ok = True
            if n not in bw_rust or n not in rust:
                ok = False
                print(f"FAIL  chunk_split/rust {n}: missing bytewise or whole record")
            elif norm(rust[n]) != norm(bw_rust[n]):
                ok = False
                print(f"FAIL  chunk_split/rust {n}: {field_diff(bw_rust[n], rust[n])}")
            if n not in bw_blood or n not in blood:
                ok = False
                print(f"FAIL  chunk_split/blood {n}: missing bytewise or whole record")
            elif norm(blood[n]) != norm(bw_blood[n]):
                ok = False
                print(f"FAIL  chunk_split/blood {n}: {field_diff(bw_blood[n], blood[n])}")
            if ok:
                chunk_ok += 1
            else:
                chunk_fail += 1
                fails.append((f"chunk_split:{n}", "bytewise feed differs from whole feed"))
        extra_bw = sorted((set(bw_rust) | set(bw_blood)) - set(names))
        for n in extra_bw:
            chunk_fail += 1
            fails.append((f"chunk_split:{n}", "bytewise dump has a case not in corpus"))

    for n in stale:
        print(f"WARN  whitelist entry {n!r} is no longer a diff (remove it from expected-diffs.json)")
    print()
    print(f"sanguis summary: total={len(names)} pass={passed} classified_diff={classified} fail={len(fails)}" +
          (f" chunk_split_ok={chunk_ok} chunk_split_fail={chunk_fail}" if bw_rust is not None and bw_blood is not None else ""))
    if fails:
        print(f"sanguis summary: {len(fails)} unclassified failure(s): {', '.join(n for n, _ in fails[:20])}" + (" ..." if len(fails) > 20 else ""))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
