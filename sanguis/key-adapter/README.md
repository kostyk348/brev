# Sanguis-5 — key-adapter pilot: winit-like input → Blood `pkg/vt encode_key`

Pilot showing that `tadterm`'s winit key layer (`crates/tadterm/src/keys.rs`,
called from `app.rs`) can be replaced by `pkg/vt`'s `vt.encode_key_into` through
a thin adapter, with no encoder logic living in the Rust UI layer.

## Layout

| Path | What |
|---|---|
| `blood-key/` | Blood package `sanguis_key_adapter` (dep `vt`). CLI binary (JSONL in → `{id,hex}` out) + `cdylib` (`sanguis_abi_version`, `sanguis_encode_key`, `sanguis_key_adapter_free`, header `sanguis_key_adapter.h`). Extended schema: `char:<cp>` keys, `text`, `shifted_key`/`base_layout_key`, `newline_mode`, `modify_other_keys`, `option_as_alt`, `super`. |
| `adapter-rust/` | Zero-external-crate Rust crate: winit-like JSONL → adapter-param JSON (`--map`), or per-vector FFI call into `libsanguiskeyadapter.so` (`--ffi`), or latency bench (`--bench N`). |
| `baseline-rust/` | Baseline: same winit-like vectors → `winit::keyboard::Key` + `text` → `tadterm::keys::encode_key_ex` exactly as `app.rs` calls it (path dep on the read-only `tadd` worktree). |
| `key_adapter_parity.py` | Deterministic 727-vector generator, runs all three paths, compares byte-for-byte, classifies diffs (`key-adapter-expected-diffs.json`), writes `out/key-adapter-summary.json`. |
| `check.sh` | Gate: builds/tests both Blood + Rust sides, runs parity + bench. |

Results and verdict: `docs/SANGUIS.md` §12 «Key-adapter pilot».

## Winit-like input vector schema (JSONL)

```json
{"id":"0001-a|none|k0|press","logical_key":"a","text":"a",
 "shift":false,"ctrl":false,"alt":false,"super":false,
 "repeat":false,"release":false,
 "kitty_flags":0,"app_cursor":false,
 "newline_mode":false,"modify_other_keys":0,"option_as_alt":"both"}
```

- `logical_key`: winit `Key::Character` string (single scalar, already shifted
  by the layout: `"A"` + shift, `"!"` + shift, `"ж"` + ctrl, `"€"`) or a named
  key: `enter tab esc backspace delete insert home end pageup pagedown
  up down left right f1..f12 space`.
- `text`: `string | null` — winit `KeyEvent.text` (`null` = None, e.g. dead key).
- `shift/ctrl/alt/super`, `repeat/release` (winit `KeyEvent.repeat` /
  `state == Released`).
- mode snapshot: `kitty_flags` (bits 0..4), `app_cursor`, optional
  `newline_mode`, `modify_other_keys` (0 off / 1 Other / 2 All),
  `option_as_alt` (`none|left|right|both`, default `both`).
- optional layout data from winit's physical key: `shifted_key`,
  `base_layout_key` (codepoint numbers).

## Adapter norms (the whole glue)

1. Single-scalar `logical_key` → `vt.Key.Char(cp)` (`char:<cp>`), codepoint
   unchanged — pkg/vt normalises ASCII uppercase to the base CSI-u code itself.
   Named keys map 1:1; `NamedKey::Space` → `Key.Char(32)`.
2. Modifiers → `vt.KeyMods{shift, alt, ctrl, super_key}` (super forwarded;
   with `ModifyOtherKeys.Other/All` super triggers xterm 27;mods;code~).
3. `text` forwarded verbatim (`None` → `""`); event → `KeyAction`.
4. Mode snapshot → `vt.KeyEncodeConfig{modes, kitty, option_as_alt}`; modes are
   set through a scratch `vt.Terminal` feed (`CSI ?1h`, `CSI 20h`, `CSI >4;m`)
   because `Modes` has private fields.
5. OptionAsAlt defaults to `.Both` (Linux Alt-as-Meta).
6. `shifted_key`/`base_layout_key` forwarded when available (physical key).

## Run

```sh
export PATH="$HOME/.local/bin:$PATH"
bash check.sh
# or step by step:
(cd blood-key && blood check && blood test && blood build -o sanguis-key-adapter && \
  blood build sanguis_key_adapter.sanguis_abi_version --emit cdylib \
    --emit-header sanguis_key_adapter.h -o libsanguiskeyadapter.so)
(cd adapter-rust && cargo test && cargo build --release)
(cd baseline-rust && cargo test && cargo build --release)
python3 key_adapter_parity.py
./adapter-rust/target/release/sanguis-key-adapter --bench 20000
./baseline-rust/target/release/sanguis-key-adapter-baseline out/adapter-vectors.jsonl --bench 20000
```
