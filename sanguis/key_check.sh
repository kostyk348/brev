#!/usr/bin/env bash
# sanguis/key_check.sh — byte-level key-parity harness (Sanguis-4).
#
# Builds the Blood key encoder (pkg/vt encode_key_into) and the Rust encoder
# (tadterm::keys::encode_key_ex, path-dep on the tadd worktree), runs both on
# the deterministic vector matrix and reports match / classified-diff / fail.
#
#   ./key_check.sh
#
# Exit code: 0 when every mismatch is classified in key-expected-diffs.json
# (and no whitelist entry is stale), 1 otherwise.
set -uo pipefail
cd "$(dirname "$0")"
HERE="$PWD"
export PATH="$HOME/.local/bin:$PATH"
PATH="$HOME/.local/bin:$PATH"

now_ms() { date +%s%3N; }
elapsed() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.3fs", (b - a) / 1000.0 }'; }

T0=$(now_ms)

echo "== [1/4] blood check/test/build (key-encode, pkg/vt encode_key_into)"
T=$(now_ms)
( cd key-encode && blood check && blood test && blood build -o sanguis-key-encode ) \
    || { echo "sanguis key_check: blood build failed"; exit 1; }
T_BLOOD=$(elapsed "$T" "$(now_ms)")
if [ ! -x key-encode/sanguis-key-encode ]; then
    echo "sanguis key_check: expected binary key-encode/sanguis-key-encode not found"; exit 1
fi

echo "== [2/4] cargo test/build --release (key-encode-rust, tadterm::keys)"
T=$(now_ms)
( cd key-encode-rust && cargo test && cargo build --release ) \
    || { echo "sanguis key_check: cargo build failed"; exit 1; }
T_RUST=$(elapsed "$T" "$(now_ms)")

echo "== [3/4] generate vectors + run both encoders + compare"
T=$(now_ms)
python3 key_parity.py "$@"
RC=$?
T_RUN=$(elapsed "$T" "$(now_ms)")
T_ALL=$(elapsed "$T0" "$(now_ms)")

echo
echo "sanguis key_check timings: blood=$T_BLOOD rust=$T_RUST parity=$T_RUN total=$T_ALL"
echo "sanguis key_check binaries: key-encode=$(wc -c < key-encode/sanguis-key-encode) bytes key-encode-rust=$(wc -c < key-encode-rust/target/release/sanguis-key-encode-rust) bytes"
exit $RC
