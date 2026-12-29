#!/usr/bin/env bash
# sanguis/key-adapter/check.sh — Sanguis-5 winit→pkg/vt key-adapter pilot gate.
#
# Builds the Blood adapter package (CLI + cdylib), both Rust crates, runs the
# winit-like vector parity (727 vectors: adapter→pkg/vt vs current tadterm
# keys.rs) and the per-call FFI latency bench.
#
#   ./check.sh [--no-bench]
#
# Exit code: 0 when all builds/tests pass and every mismatch is classified in
# key-adapter-expected-diffs.json (no FAIL, no stale entry, FFI == CLI).
set -uo pipefail
cd "$(dirname "$0")"
HERE="$PWD"
export PATH="$HOME/.local/bin:$PATH"

now_ms() { date +%s%3N; }
elapsed() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.3fs", (b - a) / 1000.0 }'; }

T0=$(now_ms)

echo "== [1/6] blood check/test/build -- blood-key (pkg/vt encode_key + extended adapter schema)"
T=$(now_ms)
( cd blood-key && blood check && blood test && blood build -o sanguis-key-adapter \
    && blood build sanguis_key_adapter.sanguis_abi_version --emit cdylib \
       --emit-header sanguis_key_adapter.h -o libsanguiskeyadapter.so ) \
    || { echo "sanguis key-adapter: blood build failed"; exit 1; }
T_BLOOD=$(elapsed "$T" "$(now_ms)")

echo "== [2/6] cargo test/build --release -- adapter-rust (zero external crates, links Blood cdylib)"
T=$(now_ms)
( cd adapter-rust && cargo test && cargo build --release ) \
    || { echo "sanguis key-adapter: adapter-rust build failed"; exit 1; }
T_ADAPTER=$(elapsed "$T" "$(now_ms)")

echo "== [3/6] cargo test/build --release -- baseline-rust (current tadterm::keys::encode_key_ex)"
T=$(now_ms)
( cd baseline-rust && cargo test && cargo build --release ) \
    || { echo "sanguis key-adapter: baseline-rust build failed"; exit 1; }
T_BASE=$(elapsed "$T" "$(now_ms)")

echo "== [4/6] parity: 727 winit-like vectors -> adapter -> pkg/vt vs current tadterm"
T=$(now_ms)
python3 key_adapter_parity.py "$@"
RC=$?
T_PARITY=$(elapsed "$T" "$(now_ms)")

if [ "${1:-}" != "--no-bench" ] && [ "$RC" -eq 0 ]; then
    echo
    echo "== [5/6] per-call FFI latency bench (20000 calls) + adapter map + tadterm baseline"
    T=$(now_ms)
    ./adapter-rust/target/release/sanguis-key-adapter --bench 20000 | tee out/key-adapter-bench-ffi.json
    ./baseline-rust/target/release/sanguis-key-adapter-baseline out/adapter-vectors.jsonl --bench 20000 \
        | tee out/key-adapter-bench-tadterm.json
    T_BENCH=$(elapsed "$T" "$(now_ms)")
else
    T_BENCH="skipped"
fi

T_ALL=$(elapsed "$T0" "$(now_ms)")
echo
echo "sanguis key-adapter timings: blood=$T_BLOOD adapter_rust=$T_ADAPTER baseline_rust=$T_BASE parity=$T_PARITY bench=$T_BENCH total=$T_ALL"
echo "sanguis key-adapter binaries: blood-key=$(wc -c < blood-key/sanguis-key-adapter) bytes cdylib=$(wc -c < blood-key/libsanguiskeyadapter.so) bytes adapter=$(wc -c < adapter-rust/target/release/sanguis-key-adapter) bytes baseline=$(wc -c < baseline-rust/target/release/sanguis-key-adapter-baseline) bytes"
exit $RC
