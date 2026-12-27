#!/usr/bin/env python3
"""Sanguis-4 key-parity: tadterm (Rust) vs pkg/vt (Blood) encode_key.

Generates a deterministic key-vector matrix (JSONL), runs both encoders, and
compares the resulting byte strings. Mismatches are classified; classes listed
in key-expected-diffs.json are DIFF* (known/expected), anything else is FAIL.

Usage: python3 key_parity.py [--max-show N]
"""
import json
import os
import subprocess
import sys
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "out")
VECTORS = os.path.join(OUT, "key-vectors.jsonl")
BLOOD_BIN = os.path.join(HERE, "key-encode", "sanguis-key-encode")
RUST_BIN = os.path.join(HERE, "key-encode-rust", "target", "release", "sanguis-key-encode-rust")
EXPECTED = os.path.join(HERE, "key-expected-diffs.json")

PRINTABLE = ["a", "A", "1", "space", "-", "[", "]"]
NAMED = ["enter", "tab", "esc", "backspace", "delete", "insert", "home", "end",
         "pageup", "pagedown", "up", "down", "left", "right"]
FKEYS = [f"f{i}" for i in range(1, 13)]
ALL_KEYS = PRINTABLE + NAMED + FKEYS


def vec(vid, key, mods, kitty_flags, event="press", app_cursor=False):
    v = {"id": vid, "key": key, "mods": mods, "kitty_flags": kitty_flags, "event": event}
    if app_cursor:
        v["app_cursor"] = True
    return v


def generate_vectors():
    out = []
    seen = set()

    def add(key, mods, flags, event="press", app_cursor=False):
        vid = f"{key}|{mods}|k{flags}|{event}" + ("|ac1" if app_cursor else "")
        if vid in seen:
            return
        seen.add(vid)
        out.append(vec(vid, key, mods, flags, event, app_cursor))

    # 1) Legacy matrix (kitty_flags=0): every key x 4 core modifiers.
    for key in ALL_KEYS:
        for mods in ["none", "shift", "ctrl", "alt"]:
            add(key, mods, 0)
    # 2) Legacy combos on named + F keys.
    for key in NAMED + FKEYS:
        add(key, "ctrl+alt", 0)
    # 3) Legacy app-cursor arrows.
    for key in ["up", "down", "left", "right"]:
        for mods in ["none", "ctrl"]:
            add(key, mods, 0, app_cursor=True)
    # 4) Super (tadterm API has no super parameter) x legacy/kitty.
    for key in ["a", "enter", "up", "f1"]:
        for flags in [0, 8]:
            for mods in ["super", "super+ctrl"]:
                add(key, mods, flags)

    # 5) Kitty flags matrix.
    kitty_keys = ["a", "A", "space", "enter", "esc", "up", "f1"]
    for flags in [1, 2, 3, 4, 8, 12, 16, 24]:
        for key in kitty_keys:
            for mods in ["none", "shift", "ctrl"]:
                add(key, mods, flags)
    # 6) Kitty alt handling on a small subset.
    for flags in [1, 8, 24]:
        for key in ["a", "A", "enter"]:
            for mods in ["alt", "alt+shift"]:
                add(key, mods, flags)
    # 7) Kitty repeat/release events.
    for flags in [2, 3]:
        for key in ["a", "esc", "up", "f1"]:
            for mods in ["none", "ctrl"]:
                for ev in ["repeat", "release"]:
                    add(key, mods, flags, ev)
    return out


def run(cmd, vec_path, out_path):
    with open(out_path, "w", encoding="utf-8") as fh:
        p = subprocess.run(cmd + [vec_path], stdout=fh, stderr=subprocess.PIPE, text=True)
    if p.returncode != 0:
        raise SystemExit(f"key_parity: {' '.join(cmd)} failed rc={p.returncode}: {p.stderr.strip()}")
    rows = {}
    order = []
    with open(out_path, encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            o = json.loads(line)
            rows[o["id"]] = o["hex"]
            order.append(o["id"])
    return rows, order


def hex_view(h):
    """Human-readable escaped rendering of a hex byte string."""
    if not h:
        return '""'
    try:
        b = bytes.fromhex(h)
    except ValueError:
        return f"<bad hex {h}>"
    s = ""
    for c in b:
        if c == 0x1b:
            s += "\\x1b"
        elif 0x20 <= c < 0x7f:
            s += chr(c)
        else:
            s += f"\\x{c:02x}"
    return f'"{s}" (hex={h})'


def key_group(key):
    if key in PRINTABLE:
        return "char"
    if key.startswith("f") and key[1:].isdigit():
        return "fkey"
    if key in ["up", "down", "left", "right"]:
        return "arrow"
    return "named"


def classify(v, rust_hex, blood_hex):
    """Return (class_id, kind) for a mismatch, based on vector fields + outputs.

    Any class id not present in key-expected-diffs.json counts as FAIL.
    """
    keys = v["key"]
    mods = set(v["mods"].split("+")) if v["mods"] not in ("", "none") else set()
    flags = v["kitty_flags"]
    ev = v["event"]
    grp = key_group(keys)
    blood_is_hex = bytes.fromhex(blood_hex) if blood_hex else b""

    # tadterm encode_key_ex has no super parameter at all.
    if "super" in mods:
        return "tadterm-api-no-super", "API gap: tadterm encode_key_ex has no super modifier"

    if flags == 0:
        if ev in ("repeat", "release"):
            return "legacy-nonpress-dropped", "legacy mode encodes press only (release/repeat dropped)"
        if grp == "fkey":
            return "legacy-fkeys-dropped", "tadterm bug: encode_key returns None for F1..F12 in legacy mode"
        if keys == "tab" and "shift" in mods:
            return "legacy-shift-tab", "legacy Shift+Tab: pkg/vt sends CSI Z (backtab); tadterm sends TAB"
        if keys == "backspace" and "ctrl" in mods and "alt" not in mods:
            return "legacy-ctrl-backspace", "legacy Ctrl+Backspace: pkg/vt sends 0x08; tadterm sends DEL"
        if grp in ("arrow", "named") and mods:
            return "legacy-modified-nav", "legacy modified arrows/nav: pkg/vt adds CSI modifier params; tadterm ignores modifiers (Alt only prefixes ESC)"
        if grp == "char" and "ctrl" in mods:
            return "legacy-ctrl-unmapped", "legacy Ctrl+unmapped punctuation/char: pkg/vt falls back to text; tadterm returns None"
        return "legacy-other", "legacy other difference"

    # --- kitty path ---
    if flags & 8:  # REPORT_ALL
        if grp in ("arrow", "fkey") or (grp == "named" and keys in ("home", "end", "pageup", "pagedown", "insert", "delete")):
            return "kitty-report-all-nav", "kitty REPORT_ALL: tadterm emits Kitty PUA CSI-u codes for arrows/nav/F-keys; pkg/vt keeps legacy CSI forms"
        if keys == "A" and b";;" not in blood_is_hex and b":" not in blood_is_hex:
            return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt lowercases uppercase ASCII 'A' to 97; tadterm sends 65"
        if flags & 16 and grp in ("char", "named"):
            return "kitty-report-text", "kitty REPORT_TEXT (bit 4): pkg/vt appends `;text` codepoints; tadterm has no REPORT_TEXT support"
        if flags & 4 and grp == "char":
            return "kitty-alternate-keys", "kitty ALTERNATE_KEYS (bit 2): pkg/vt adds shifted-key field (`97:65`); tadterm omits or gates it differently"
        if keys == "A":
            return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt lowercases uppercase ASCII 'A' to 97; tadterm sends 65"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"
        if grp == "char" or keys == "space":
            return "kitty-report-all-char", "kitty REPORT_ALL printable difference"
        return "kitty-other", "kitty other difference"

    if flags & 4 and not (flags & 8):  # ALTERNATE_KEYS alone
        if "ctrl" in mods and (grp == "char" or keys == "space"):
            return "kitty-ctrl-dropped", "kitty without disambiguate/report_all: tadterm drops Ctrl on the legacy fallback; pkg/vt preserves it"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"
        if grp == "char":
            return "kitty-alternate-keys", "kitty ALTERNATE_KEYS (bit 2) alone: tadterm forces CSI-u on Shift/Alt; pkg/vt stays legacy unless CSI-u is already triggered"
        return "kitty-other", "kitty other difference"

    if flags & 16 and not (flags & 8):  # REPORT_TEXT alone
        if "ctrl" in mods and (grp == "char" or keys == "space"):
            return "kitty-ctrl-dropped", "kitty without disambiguate/report_all: tadterm drops Ctrl on the legacy fallback; pkg/vt preserves it"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"
        return "kitty-other", "kitty other difference"

    if flags & 1:  # DISAMBIGUATE present (1,3,5,9,...)
        if keys == "A" and ("ctrl" in mods or "alt" in mods):
            return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt lowercases uppercase ASCII 'A' to 97; tadterm sends 65"
        if keys in ("enter", "tab", "backspace") and not mods and ev == "press":
            return "kitty-disambig-special", "kitty DISAMBIGUATE unmodified Enter/Tab/Backspace: pkg/vt keeps legacy bytes unless REPORT_ALL; tadterm emits CSI u"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"
        if keys == "A":
            return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt lowercases uppercase ASCII 'A' to 97; tadterm sends 65"
        return "kitty-other", "kitty other difference"

    if flags & 2:  # EVENT_TYPES only (2)
        if "ctrl" in mods and (grp == "char" or keys == "space"):
            return "kitty-ctrl-dropped", "kitty without disambiguate/report_all: tadterm drops Ctrl on the legacy fallback; pkg/vt preserves it"
        if keys in ("enter", "tab", "backspace") and mods:
            return "kitty-events-modified-special", "kitty EVENT_TYPES without DISAMBIGUATE: pkg/vt encodes modified Enter/Tab/Backspace as CSI-u; tadterm leaves legacy"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"
        return "kitty-other", "kitty other difference"

    if flags & 1 == 0:
        if "ctrl" in mods and (grp == "char" or keys == "space"):
            return "kitty-ctrl-dropped", "kitty without disambiguate/report_all: tadterm drops Ctrl on the legacy fallback; pkg/vt preserves it"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P/Q/R/S; tadterm emits legacy SS3 OP/OQ/OR/OS"

    if keys == "A":
        return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt lowercases uppercase ASCII 'A' to 97; tadterm sends 65"
    if ev != "press":
        return "kitty-event-encoding", "kitty repeat/release event encoding difference"
    return "kitty-other", "kitty other difference"


def main():
    max_show = 20
    if "--max-show" in sys.argv:
        max_show = int(sys.argv[sys.argv.index("--max-show") + 1])

    os.makedirs(OUT, exist_ok=True)
    vectors = generate_vectors()
    with open(VECTORS, "w", encoding="utf-8") as fh:
        for v in vectors:
            fh.write(json.dumps(v, separators=(",", ":")) + "\n")

    blood, blood_order = run([BLOOD_BIN], VECTORS, os.path.join(OUT, "key-blood.jsonl"))
    rust, rust_order = run([RUST_BIN], VECTORS, os.path.join(OUT, "key-rust.jsonl"))
    if blood_order != rust_order or [v["id"] for v in vectors] != blood_order:
        raise SystemExit("key_parity: output id order mismatch")

    expected = {}
    if os.path.exists(EXPECTED):
        expected = json.load(open(EXPECTED, encoding="utf-8")).get("classes", {})

    total = len(vectors)
    match = 0
    classes = Counter()
    class_examples = defaultdict(list)
    fails = []
    used_classes = Counter()
    match_by_group = Counter()
    total_by_group = Counter()

    for v in vectors:
        vid = v["id"]
        r, b = rust[vid], blood[vid]
        g = ("legacy" if v["kitty_flags"] == 0 else "kitty") + "/" + key_group(v["key"])
        total_by_group[g] += 1
        if r == b:
            match += 1
            match_by_group[g] += 1
            continue
        cls, kind = classify(v, r, b)
        if cls in expected:
            used_classes[cls] += 1
            classes[cls] += 1
            if len(class_examples[cls]) < max_show:
                class_examples[cls].append((vid, r, b))
        else:
            fails.append((vid, cls, kind, r, b))

    diff_star = sum(classes.values())
    print(f"vectors: {total}  match: {match}  diff_classified: {diff_star}  fail: {len(fails)}")
    print("by mode/key group: " + "; ".join(
        f"{g}={match_by_group[g]}/{total_by_group[g]}"
        for g in sorted(total_by_group)))
    print("\nclassified mismatch classes (whitelist key-expected-diffs.json):")
    for cls, n in sorted(classes.items(), key=lambda kv: (-kv[1], kv[0])):
        info = expected[cls]
        print(f"  {n:3d}  {cls}  [{info.get('kind', '?')}]")
    if fails:
        present = {c[1] for c in fails}
        print("\nUNCLASSIFIED mismatches (FAIL):")
        for cls in sorted(present):
            n = sum(1 for f in fails if f[1] == cls)
            print(f"  {n:3d}  {cls}")
        for vid, cls, kind, r, b in fails[:max_show]:
            print(f"  FAIL {vid}: rust={hex_view(r)} blood={hex_view(b)}  ({cls}: {kind})")
    stale = sorted(set(expected) - set(used_classes))
    if stale:
        print("\nWARN stale whitelist entries (no longer observed): " + ", ".join(stale))
    print("\nfirst mismatch examples per class:")
    for cls in sorted(class_examples):
        print(f"  [{cls}] used={used_classes[cls]}")
        for vid, r, b in class_examples[cls][:4]:
            print(f"    {vid}: rust={hex_view(r)} blood={hex_view(b)}")

    summary = {
        "total": total,
        "match": match,
        "diff_classified": diff_star,
        "fail": len(fails),
        "classes": dict(sorted(classes.items())),
        "by_group": {g: [match_by_group[g], total_by_group[g]] for g in sorted(total_by_group)},
    }
    with open(os.path.join(OUT, "key-summary.json"), "w", encoding="utf-8") as fh:
        json.dump(summary, fh, indent=2, sort_keys=True)
    print("\nkey summary: " + json.dumps(
        {k: summary[k] for k in ("total", "match", "diff_classified", "fail")}))
    sys.exit(0 if not fails and not stale else 1)


if __name__ == "__main__":
    main()
