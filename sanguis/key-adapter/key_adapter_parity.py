#!/usr/bin/env python3
"""Sanguis-5 key-adapter pilot: winit-like vectors -> adapter -> pkg/vt.

Generates a deterministic winit-like vector matrix (JSONL), runs three paths:

  1. baseline-rust   : winit-like -> winit::Key/KeyEvent -> tadterm::keys::encode_key_ex
                       (exactly what tadterm/src/app.rs calls today; no super,
                        no newline/mok/option_as_alt/layout parameters)
  2. adapter-rust --map -> blood-key CLI : winit-like -> adapter params -> pkg/vt encode_key
  3. adapter-rust --ffi : same mapping, per-vector FFI call into libsanguiskeyadapter.so

It then compares 2 vs 1 byte-for-byte, checks that 3 is byte-identical to 2
(FFI path == CLI path), classifies every mismatch, and writes
out/key-adapter-summary.json. Exit 0 only when there is no unclassified FAIL.

Usage: python3 key_adapter_parity.py [--max-show N]
"""
import json
import os
import subprocess
import sys
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "out")
VECTORS = os.path.join(OUT, "adapter-vectors.jsonl")
PARAMS = os.path.join(OUT, "adapter-params.jsonl")
BLOOD_OUT = os.path.join(OUT, "adapter-blood.jsonl")
FFI_OUT = os.path.join(OUT, "adapter-ffi.jsonl")
TADTERM_OUT = os.path.join(OUT, "adapter-tadterm.jsonl")

BLOOD_BIN = os.path.join(HERE, "blood-key", "sanguis-key-adapter")
ADAPTER_BIN = os.path.join(HERE, "adapter-rust", "target", "release", "sanguis-key-adapter")
BASELINE_BIN = os.path.join(HERE, "baseline-rust", "target", "release", "sanguis-key-adapter-baseline")

NAMED = ["enter", "tab", "esc", "backspace", "delete", "insert", "home", "end",
         "pageup", "pagedown", "up", "down", "left", "right"]
ARROWS = ["up", "down", "left", "right"]
FKEYS = [f"f{i}" for i in range(1, 13)]
PRINT_KEYS = [
    ("a", "a"), ("A", "A"), ("1", "1"), ("!", "!"), ("-", "-"), ("_", "_"),
    ("[", "["), ("]", "]"), ("ж", "ж"), ("П", "П"), ("я", "я"), ("€", "€"),
]

# Resolution category per mismatch class: what adapter/pkg/vt normative
# behaviour resolves the difference, vs what stays a product decision.
RESOLUTION = {
    "tadterm-api-no-super": "super-support",
    "legacy-fkeys-dropped": "legacy-gaps",
    "legacy-modified-nav": "legacy-gaps",
    "legacy-shift-tab": "legacy-gaps",
    "legacy-ctrl-backspace": "legacy-gaps",
    "legacy-ctrl-unmapped": "legacy-gaps",
    "legacy-repeat-dropped": "legacy-gaps",
    "kitty-uppercase-key-code": "kitty-rules",
    "kitty-mods-dropped": "kitty-rules",
    "kitty-alternate-keys": "kitty-rules",
    "kitty-report-text": "kitty-rules",
    "kitty-report-all-nav": "kitty-rules",
    "kitty-fkey-plain": "kitty-rules",
    "kitty-disambig-special": "kitty-rules",
    "kitty-events-modified-special": "kitty-rules",
    "kitty-disambig-shifted-space": "semantic-decision",
    "kitty-events-unmodified-special": "semantic-decision",
    "kitty-report-all-char": "kitty-rules",
    "tadterm-mode-api": "mode-extensions",
    "tadterm-no-layout-fields": "layout-extensions",
    "legacy-ctrl-cyrillic": "semantic-decision",
    "text-none-fallback": "semantic-decision",
    "multichar-text-bypass": "semantic-decision",
    "legacy-other": "semantic-decision",
    "kitty-other": "semantic-decision",
}


class Gen:
    def __init__(self):
        self.rows = []
        self.seen = set()

    def add(self, logical_key, text, mods=(), kitty_flags=0, event="press",
            app_cursor=False, newline_mode=False, modify_other_keys=0,
            option_as_alt="both", shifted_key=None, base_layout_key=None, tag=""):
        mods_s = "+".join(mods) if mods else "none"
        ev = "release" if event == "release" else ("repeat" if event == "repeat" else "press")
        key = f"{logical_key}|{mods_s}|k{kitty_flags}|{ev}"
        if app_cursor:
            key += "|ac"
        if newline_mode:
            key += "|nl"
        if modify_other_keys:
            key += f"|mok{modify_other_keys}"
        if option_as_alt != "both":
            key += f"|oaa-{option_as_alt}"
        if shifted_key is not None:
            key += f"|sk{shifted_key}"
        if base_layout_key is not None:
            key += f"|bk{base_layout_key}"
        if text is None:
            key += "|tNone"
        elif text != "" and text != logical_key:
            key += "|t" + ",".join(str(ord(c)) for c in text[:3])
        if tag:
            key += "|" + tag
        if key in self.seen:
            return
        self.seen.add(key)
        idx = len(self.rows)
        row = {
            "id": f"{idx:04d}-{key}",
            "logical_key": logical_key,
            "text": text,
            "shift": "shift" in mods,
            "ctrl": "ctrl" in mods,
            "alt": "alt" in mods,
            "super": "super" in mods,
            "repeat": ev == "repeat",
            "release": ev == "release",
            "kitty_flags": kitty_flags,
            "app_cursor": app_cursor,
            "newline_mode": newline_mode,
            "modify_other_keys": modify_other_keys,
            "option_as_alt": option_as_alt,
        }
        if shifted_key is not None:
            row["shifted_key"] = shifted_key
        if base_layout_key is not None:
            row["base_layout_key"] = base_layout_key
        self.rows.append(row)


def generate_vectors():
    g = Gen()

    # A) winit-realistic legacy printable matrix (logical_key already shifted).
    legacy_mods = [(), ("shift",), ("ctrl",), ("alt",), ("ctrl", "shift"),
                   ("ctrl", "alt"), ("alt", "shift"), ("super",), ("super", "ctrl")]
    for lk, text in PRINT_KEYS:
        for mods in legacy_mods:
            g.add(lk, text, mods, 0)
    # text present as the control byte winit sometimes reports on Ctrl.
    for lk, mods, text in [
        ("a", ("ctrl",), "\u0001"),
        ("A", ("ctrl",), "\u0001"),
        ("1", ("ctrl",), "\u0001"),
        ("a", ("ctrl", "alt"), "\u0001"),
        ("ж", ("ctrl",), "ж"),
        ("c", ("ctrl",), "\u0003"),
    ]:
        g.add(lk, text, mods, 0, tag="ctrltext")
    # text == None (dead key / no committed text while composing).
    for lk in ["a", "A", "1", "ж", "!"]:
        for mods in [(), ("ctrl",), ("alt",)]:
            g.add(lk, None, mods, 0, tag="dead")
    # NamedKey::Space (winit has both Character(" ") and NamedKey::Space).
    for text in [" ", None]:
        for mods in [(), ("shift",), ("ctrl",), ("alt",), ("super",)]:
            g.add("space", text, mods, 0, tag="namedspace")
    for flags in [1, 2, 8]:
        for mods in [(), ("ctrl",)]:
            g.add("space", " ", mods, flags, tag="namedspace")

    # B) legacy named keys x 6 mod sets.
    for lk in NAMED:
        for mods in [(), ("shift",), ("ctrl",), ("alt",), ("ctrl", "alt"), ("super",)]:
            g.add(lk, None, mods, 0)
    # C) legacy F1..F12.
    for lk in FKEYS:
        for mods in [(), ("shift",), ("ctrl",), ("alt",), ("ctrl", "alt")]:
            g.add(lk, None, mods, 0)
    # D) legacy app-cursor arrows.
    for lk in ARROWS:
        for mods in [(), ("ctrl",), ("shift",)]:
            g.add(lk, None, mods, 0, app_cursor=True)
    # E) legacy repeat/release.
    for lk, text in [("a", "a"), ("enter", None), ("up", None), ("f1", None)]:
        for ev in ["repeat", "release"]:
            for mods in [(), ("ctrl",)]:
                g.add(lk, text, mods, 0, event=ev)

    # F) kitty flags matrix.
    kitty_keys = [("a", "a"), ("A", "A"), ("space", " "), ("enter", None),
                  ("esc", None), ("up", None), ("f1", None), ("!", "!"), ("ж", "ж")]
    kitty_mods = [(), ("shift",), ("ctrl",), ("alt",)]
    for flags in [1, 2, 3, 4, 8, 12, 16, 24]:
        for lk, text in kitty_keys:
            for mods in kitty_mods:
                g.add(lk, text, mods, flags)
    for flags in [0, 1, 8, 24]:
        for lk, text in [("a", "a"), ("enter", None), ("up", None), ("f1", None)]:
            for mods in [("super",), ("super", "ctrl")]:
                g.add(lk, text, mods, flags)
    for flags in [2, 3]:
        for lk, text in [("a", "a"), ("enter", None), ("up", None),
                         ("f1", None), ("esc", None)]:
            for mods in [(), ("ctrl",)]:
                for ev in ["repeat", "release"]:
                    g.add(lk, text, mods, flags, event=ev)

    # G) mode extensions (newline mode, modifyOtherKeys, option_as_alt side,
    # app_cursor under kitty flags).
    for mods in [(), ("shift",), ("ctrl",)]:
        g.add("enter", None, mods, 0, newline_mode=True)
    for level in [1, 2]:
        for lk, text, mods in [
            ("enter", None, ("ctrl",)),
            ("tab", None, ("ctrl",)),
            ("a", "a", ("ctrl", "shift")),
            ("a", "a", ("ctrl", "alt")),
            ("esc", None, ("alt",)),
        ]:
            g.add(lk, text, mods, 0, modify_other_keys=level)
    for oaa in ["none", "left", "right", "both"]:
        g.add("a", "a", ("alt",), 0, option_as_alt=oaa)
        g.add("up", None, ("alt",), 0, option_as_alt=oaa, app_cursor=True)
    for flags in [1, 8]:
        for lk, text in [("up", None), ("left", None), ("enter", None)]:
            for mods in [(), ("ctrl",), ("alt",)]:
                g.add(lk, text, mods, flags, app_cursor=True)

    # H) layout data (winit physical key -> kitty alternate key fields) and
    # shifted-punctuation under alternate_keys.
    g.add("A", "A", ("shift",), 12, shifted_key=65, base_layout_key=97)
    g.add("a", "a", ("shift",), 12, shifted_key=65, base_layout_key=97)
    g.add("a", "A", ("shift",), 12, shifted_key=65, base_layout_key=97)
    g.add("A", "A", ("ctrl", "shift"), 12, shifted_key=65, base_layout_key=97)
    g.add("A", "A", ("shift",), 4, shifted_key=65, base_layout_key=97)
    g.add("1", "!", ("shift",), 12, shifted_key=33, base_layout_key=49, tag="shiftpunct")
    g.add("!", "!", ("shift",), 12, tag="shiftpunct")
    g.add("!", "!", ("shift",), 8, tag="shiftpunct")
    g.add("_", "_", ("shift",), 12, tag="shiftpunct")
    g.add("ж", "Ж", ("shift",), 12, tag="shiftpunct")
    g.add("Ж", "Ж", ("shift",), 8, tag="shiftpunct")

    # I) multi-scalar / IME text and multi-scalar logical key.
    g.add("ab", "ab", (), 0, tag="multichar")
    g.add("ab", "ab", (), 8, tag="multichar")
    g.add("a", "日本", (), 0, tag="ime")
    g.add("a", "日本", (), 8, tag="ime")
    g.add("日", "日", ("ctrl",), 8, tag="ime")
    return g.rows


def run(cmd, vec_path, out_path):
    with open(out_path, "w", encoding="utf-8") as fh:
        p = subprocess.run(cmd + [vec_path], stdout=fh, stderr=subprocess.PIPE, text=True)
    if p.returncode != 0:
        raise SystemExit(f"key_adapter_parity: {' '.join(cmd)} failed rc={p.returncode}: {p.stderr.strip()}")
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
    if not h:
        return '\"\"'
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
        elif c == 0x20:
            s += " "
        else:
            s += f"\\x{c:02x}"
    return f'"{s}" (hex={h})'


def key_group(v):
    lk = v["logical_key"]
    if lk in NAMED:
        return "arrow" if lk in ARROWS else "named"
    if lk.startswith("f") and lk[1:].isdigit():
        return "fkey"
    if lk == "space":
        return "space"
    return "char"


def classify(v, rust_hex, blood_hex):
    mods = set()
    if v.get("shift"):
        mods.add("shift")
    if v.get("ctrl"):
        mods.add("ctrl")
    if v.get("alt"):
        mods.add("alt")
    if v.get("super"):
        mods.add("super")
    flags = v["kitty_flags"]
    ev = "release" if v.get("release") else ("repeat" if v.get("repeat") else "press")
    lk = v["logical_key"]
    text = v.get("text")
    grp = key_group(v)
    blood_bytes = bytes.fromhex(blood_hex) if blood_hex else b""

    if "super" in mods:
        return "tadterm-api-no-super", "tadterm encode_key_ex has no super modifier"
    if v.get("newline_mode") or v.get("modify_other_keys", 0) != 0 or v.get("option_as_alt", "both") != "both":
        return "tadterm-mode-api", "tadterm encode_key_ex has no modes/newline/option_as_alt parameter"
    if v.get("shifted_key") is not None or v.get("base_layout_key") is not None:
        return "tadterm-no-layout-fields", "tadterm API has no shifted_key/base_layout_key parameters"

    if flags == 0:
        if ev in ("repeat", "release"):
            return "legacy-repeat-dropped", "legacy mode: pkg/vt encodes repeat as press and drops release; tadterm drops both"
        if grp == "fkey":
            return "legacy-fkeys-dropped", "tadterm bug: encode_key returns None for F1..F12 in legacy mode"
        if lk == "tab" and "shift" in mods:
            return "legacy-shift-tab", "legacy Shift+Tab: pkg/vt backtab CSI Z; tadterm TAB"
        if lk == "backspace" and "ctrl" in mods and "alt" not in mods:
            return "legacy-ctrl-backspace", "legacy Ctrl+Backspace: pkg/vt 0x08; tadterm DEL"
        if grp in ("arrow", "named") and mods:
            return "legacy-modified-nav", "legacy modified arrows/nav: pkg/vt adds CSI modifier params; tadterm ignores them"
        if grp == "char" and text is None:
            return "text-none-fallback", "text None on Char: pkg/vt falls back to the codepoint; tadterm returns None"
        if grp == "char" and "ctrl" in mods:
            ch = lk[0] if lk else "\0"
            if ord(ch) > 127:
                return "legacy-ctrl-cyrillic", "legacy Ctrl+non-ASCII char: pkg/vt has no control mapping and falls back to text; tadterm maps Cyrillic alphabet index to a control byte"
            return "legacy-ctrl-unmapped", "legacy Ctrl+unmapped char: pkg/vt falls back to text; tadterm returns None"
        if lk == "space" and "ctrl" in mods:
            return "legacy-ctrl-unmapped", "space + ctrl: pkg/vt control byte vs tadterm space"
        return "legacy-other", "legacy other difference"

    # ---- kitty path ----
    if flags & 8:  # REPORT_ALL
        if grp in ("arrow", "fkey") or (grp == "named" and lk in ("home", "end", "pageup", "pagedown", "insert", "delete")):
            return "kitty-report-all-nav", "kitty REPORT_ALL arrows/nav/F-keys: pkg/vt keeps legacy CSI forms; tadterm emits Kitty PUA codes"
        if lk in ("ab", "a") and (text is None or len(text) > 1 or len(lk) > 1):
            return "multichar-text-bypass", "multi-scalar logical key/text (IME commit): tadterm forwards text bytes; pkg/vt emits CSI-u for the first scalar"
        if grp == "char" and lk[:1].isupper() and lk.isascii():
            return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt normalises ASCII uppercase to lowercase base; tadterm sends the uppercase codepoint"
        if flags & 16 and grp in ("char", "named", "space"):
            return "kitty-report-text", "kitty REPORT_TEXT: pkg/vt appends the text codepoints; tadterm ignores bit 4"
        if flags & 4 and grp == "char":
            return "kitty-alternate-keys", "kitty ALTERNATE_KEYS: pkg/vt adds the shifted-key field; tadterm omits it"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt emits CSI P..; tadterm emits SS3 OP.."
        if grp in ("char", "space"):
            return "kitty-report-all-char", "kitty REPORT_ALL printable difference"
        if grp == "char" and text is None:
            return "text-none-fallback", "kitty text None Char: pkg/vt falls back to the codepoint"
        return "kitty-other", "kitty other difference"

    if not (flags & 1):  # no DISAMBIGUATE: legacy fallback paths
        if not (flags & 8) and (mods & {"ctrl", "alt"}) and grp in ("char", "space", "named"):
            return "kitty-mods-dropped", "kitty without DISAMBIGUATE/REPORT_ALL: tadterm legacy fallback drops Ctrl/Alt; pkg/vt preserves them"
        if grp == "fkey":
            return "kitty-fkey-plain", "kitty plain F-key: pkg/vt CSI P..; tadterm SS3 OP.."
        if flags & 2 and lk in ("enter", "tab", "backspace") and ev in ("repeat", "release"):
            return "kitty-events-unmodified-special", "kitty EVENT_TYPES alone: tadterm reports unmodified Enter repeat/release as CSI-u; pkg/vt keeps legacy CR and drops release"
        if flags & 2 and lk in ("enter", "tab", "backspace") and mods:
            return "kitty-events-modified-special", "kitty EVENT_TYPES without DISAMBIGUATE: pkg/vt CSI-u for modified specials; tadterm stays legacy"
        if flags & 4 and grp == "char" and mods & {"shift", "alt"} and not (mods & {"ctrl"}):
            return "kitty-alternate-keys", "kitty ALTERNATE_KEYS alone: tadterm forces CSI-u on Shift/Alt; pkg/vt stays legacy"
        if grp == "char" and text is None:
            return "text-none-fallback", "kitty text None Char: pkg/vt falls back to the codepoint"
        return "kitty-other", "kitty other difference"

    # DISAMBIGUATE present
    if grp == "char" and lk[:1].isupper() and lk.isascii():
        return "kitty-uppercase-key-code", "kitty CSI-u code: pkg/vt normalises uppercase to lowercase base; tadterm sends uppercase"
    if lk == "space" and "shift" in mods and ev == "press":
        return "kitty-disambig-shifted-space", "kitty DISAMBIGUATE + Shift+Space: tadterm emits CSI 32;2u; pkg/vt keeps legacy space text"
    if lk in ("enter", "tab", "backspace") and not mods and ev == "press":
        return "kitty-disambig-special", "kitty DISAMBIGUATE unmodified Enter/Tab/Backspace: pkg/vt keeps legacy bytes unless REPORT_ALL; tadterm emits CSI-u"
    if flags & 2 and lk in ("enter", "tab", "backspace") and ev in ("repeat", "release") and not mods:
        return "kitty-events-unmodified-special", "kitty EVENT_TYPES+unmodified Enter repeat/release: tadterm CSI-u; pkg/vt legacy CR / drop"
    if grp == "fkey":
        return "kitty-fkey-plain", "kitty plain F-key: pkg/vt CSI P..; tadterm SS3 OP.."
    if grp == "char" and text is None:
        return "text-none-fallback", "kitty text None Char: pkg/vt falls back to the codepoint"
    return "kitty-other", "kitty other difference"


def main():
    max_show = 8
    if "--max-show" in sys.argv:
        max_show = int(sys.argv[sys.argv.index("--max-show") + 1])
    os.makedirs(OUT, exist_ok=True)

    vectors = generate_vectors()
    with open(VECTORS, "w", encoding="utf-8") as fh:
        for v in vectors:
            fh.write(json.dumps(v, ensure_ascii=False, separators=(",", ":")) + "\n")

    tadterm, t_order = run([BASELINE_BIN], VECTORS, TADTERM_OUT)
    # adapter mapping -> params -> Blood CLI encoder
    p = subprocess.run([ADAPTER_BIN, "--map", VECTORS], stdout=subprocess.PIPE,
                       stderr=subprocess.PIPE, text=True)
    if p.returncode != 0:
        raise SystemExit(f"key_adapter_parity: adapter --map failed: {p.stderr.strip()}")
    with open(PARAMS, "w", encoding="utf-8") as fh:
        fh.write(p.stdout)
    blood, b_order = run([BLOOD_BIN], PARAMS, BLOOD_OUT)
    # adapter mapping -> per-vector FFI call into libsanguiskeyadapter.so
    ffi, f_order = run([ADAPTER_BIN, "--ffi"], VECTORS, FFI_OUT)

    ids = [v["id"] for v in vectors]
    if t_order != ids or b_order != ids or f_order != ids:
        raise SystemExit("key_adapter_parity: output id order mismatch")

    expected_path = os.path.join(HERE, "key-adapter-expected-diffs.json")
    expected = {}
    if os.path.exists(expected_path):
        expected = json.load(open(expected_path, encoding="utf-8")).get("classes", {})

    ffi_mismatch = [i for i in ids if ffi[i] != blood[i]]

    total = len(vectors)
    match = 0
    classes = Counter()
    examples = defaultdict(list)
    fails = []
    used = Counter()
    by_mode = Counter()
    by_mode_total = Counter()
    by_grp = Counter()
    by_grp_total = Counter()

    for v in vectors:
        vid = v["id"]
        r, b = tadterm[vid], blood[vid]
        mode = "legacy" if v["kitty_flags"] == 0 else "kitty"
        grp = mode + "/" + key_group(v)
        by_grp_total[grp] += 1
        by_mode_total[mode] += 1
        if r == b:
            match += 1
            by_mode[mode] += 1
            by_grp[grp] += 1
            continue
        cls, _kind = classify(v, r, b)
        if cls not in expected:
            fails.append((vid, cls, r, b))
            continue
        used[cls] += 1
        classes[cls] += 1
        if len(examples[cls]) < max_show:
            examples[cls].append((vid, r, b))

    declared = set(expected)
    diff_star = sum(n for c, n in classes.items() if c in declared)
    stale = sorted(set(expected) - set(used))

    resolution_rows = []
    by_resolution = Counter()
    for cls, n in sorted(classes.items(), key=lambda kv: (-kv[1], kv[0])):
        cat = RESOLUTION.get(cls, "unclassified")
        if cls in declared:
            by_resolution[cat] += n
        resolution_rows.append((cls, n, cat))

    print(f"adapter vectors: {total}  match: {match}  diff_classified: {diff_star}  fail: {len(fails)}")
    print("by engine mode: " + "; ".join(
        f"{m}={by_mode[m]}/{by_mode_total[m]}" for m in sorted(by_mode_total)))
    print("by mode/key group: " + "; ".join(
        f"{g}={by_grp[g]}/{by_grp_total[g]}" for g in sorted(by_grp_total)))
    print(f"FFI vs Blood CLI byte-identical: {total - len(ffi_mismatch)}/{total}"
          + ("" if not ffi_mismatch else f"  MISMATCHES: {ffi_mismatch[:5]}"))
    print("\nclassified mismatch classes (adapter->pkg/vt vs current tadterm):")
    for cls, n, cat in resolution_rows:
        mark = "" if cls in declared else "  (UNDECLARED)"
        print(f"  {n:3d}  {cls}  [{cat}]{mark}")
    print("resolved by adapter/pkg/vt norms: " + ", ".join(
        f"{k}={v}" for k, v in sorted(by_resolution.items())))
    if fails:
        print("\nUNCLASSIFIED mismatches (FAIL):")
        for vid, cls, r, b in fails[:max_show]:
            print(f"  FAIL {vid}: tadterm={hex_view(r)} blood={hex_view(b)} ({cls})")
    if stale:
        print("\nWARN stale whitelist entries: " + ", ".join(stale))
    print("\nfirst mismatch examples per class:")
    for cls in sorted(examples):
        print(f"  [{cls}] used={used[cls]}")
        for vid, r, b in examples[cls][:3]:
            print(f"    {vid}\n       tadterm={hex_view(r)}  adapter={hex_view(b)}")

    summary = {
        "total": total,
        "match": match,
        "diff_classified": diff_star,
        "fail": len(fails),
        "ffi_byte_identical": total - len(ffi_mismatch),
        "ffi_mismatches": len(ffi_mismatch),
        "classes": dict(sorted(classes.items())),
        "by_resolution": dict(sorted(by_resolution.items())),
        "by_mode": {m: [by_mode[m], by_mode_total[m]] for m in sorted(by_mode_total)},
        "by_group": {g: [by_grp[g], by_grp_total[g]] for g in sorted(by_grp_total)},
    }
    with open(os.path.join(OUT, "key-adapter-summary.json"), "w", encoding="utf-8") as fh:
        json.dump(summary, fh, indent=2, sort_keys=True)
    print("\nkey-adapter summary: " + json.dumps(
        {k: summary[k] for k in ("total", "match", "diff_classified", "fail", "ffi_byte_identical")}))
    sys.exit(0 if not fails and not stale and not ffi_mismatch else 1)


if __name__ == "__main__":
    main()
