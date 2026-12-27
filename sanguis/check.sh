#!/usr/bin/env bash
# sanguis/check.sh — build both dumpers, run them on the shared ANSI corpus and
# diff per case: Blood pkg/vt vs Rust tadd-vt.
#
#   ./check.sh [corpus.json]
#
# Builds:
#   rust-dump/  cargo build --release  -> rust-dump/target/release/sanguis-rust-dump
#   blood-vt/   blood build -o sanguis-blood-vt -> blood-vt/sanguis-blood-vt
# Outputs (gitignored): out/corpus.json (cases + resize_cases merged),
#   out/{rust,blood}.jsonl and out/{rust,blood}-bytewise.jsonl
# Exit code: 0 when there is no unclassified FAIL and no chunk-split violation.
set -uo pipefail
cd "$(dirname "$0")"
HERE="$PWD"
export PATH="$HOME/.local/bin:$PATH"
PATH="$HOME/.local/bin:$PATH"
CORPUS="${1:-$HERE/corpus/cases.json}"
RESIZE_CORPUS="$HERE/corpus/resize-cases.json"

now_ms() { date +%s%3N; }
elapsed() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.3fs", (b - a) / 1000.0 }'; }

T0=$(now_ms)

echo "== [1/5] cargo build --release (rust-dump, tadd-vt reference)"
T=$(now_ms)
( cd rust-dump && cargo build --release ) || { echo "sanguis: cargo build failed"; exit 1; }
T_RUST_BUILD=$(elapsed "$T" "$(now_ms)")

echo "== [2/5] blood build (blood-vt, pkg/vt) — binary is named via -o"
T=$(now_ms)
( cd blood-vt && blood build -o sanguis-blood-vt ) || { echo "sanguis: blood build failed"; exit 1; }
T_BLOOD_BUILD=$(elapsed "$T" "$(now_ms)")
if [ ! -x blood-vt/sanguis-blood-vt ]; then
    echo "sanguis: expected binary blood-vt/sanguis-blood-vt not found"; exit 1
fi

mkdir -p out

# Merge the resize/reflow list (separate corpus file) into one corpus for the
# dumpers. Both files keep the plain {"cases":[...]} shape; optional per-case
# steps are {"input": "..."} feeds and {"cols": N, "rows": M} resizes.
python3 - "$CORPUS" "$RESIZE_CORPUS" out/corpus.json <<'PY' || { echo "sanguis: corpus merge failed"; exit 1; }
import json, sys
cases = json.load(open(sys.argv[1], encoding="utf-8"))["cases"]
resize = sys.argv[2]
try:
    cases += json.load(open(resize, encoding="utf-8"))["cases"]
except FileNotFoundError:
    pass
names = [c["name"] for c in cases]
if len(names) != len(set(names)):
    raise SystemExit("duplicate case names across corpus files")
json.dump({"cases": cases}, open(sys.argv[3], "w", encoding="utf-8"), ensure_ascii=False)
PY
RUN_CORPUS="$HERE/out/corpus.json"
N_CASES=$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["cases"]))' "$RUN_CORPUS")

echo "== [3/5] run rust-dump on $RUN_CORPUS ($N_CASES cases, whole + bytewise)"
T=$(now_ms)
rust-dump/target/release/sanguis-rust-dump "$RUN_CORPUS" > out/rust.jsonl || { echo "sanguis: rust-dump failed"; exit 1; }
T_RUST_RUN=$(elapsed "$T" "$(now_ms)")
T=$(now_ms)
rust-dump/target/release/sanguis-rust-dump "$RUN_CORPUS" --bytewise > out/rust-bytewise.jsonl || { echo "sanguis: rust-dump --bytewise failed"; exit 1; }
T_RUST_BW=$(elapsed "$T" "$(now_ms)")

echo "== [4/5] run blood-vt on $RUN_CORPUS ($N_CASES cases, whole + bytewise)"
T=$(now_ms)
blood-vt/sanguis-blood-vt "$RUN_CORPUS" > out/blood.jsonl || { echo "sanguis: blood-vt failed"; exit 1; }
T_BLOOD_RUN=$(elapsed "$T" "$(now_ms)")
T=$(now_ms)
blood-vt/sanguis-blood-vt "$RUN_CORPUS" --bytewise > out/blood-bytewise.jsonl || { echo "sanguis: blood-vt --bytewise failed"; exit 1; }
T_BLOOD_BW=$(elapsed "$T" "$(now_ms)")

echo "== [5/5] compare (python3)"
T=$(now_ms)
python3 compare.py "$RUN_CORPUS" out/rust.jsonl out/blood.jsonl expected-diffs.json \
    out/rust-bytewise.jsonl out/blood-bytewise.jsonl
RC=$?
T_CMP=$(elapsed "$T" "$(now_ms)")
T_ALL=$(elapsed "$T0" "$(now_ms)")

echo
echo "sanguis timings: rust_build=$T_RUST_BUILD blood_build=$T_BLOOD_BUILD rust_run=$T_RUST_RUN rust_bw=$T_RUST_BW blood_run=$T_BLOOD_RUN blood_bw=$T_BLOOD_BW compare=$T_CMP total=$T_ALL"
echo "sanguis binaries: rust-dump=$(wc -c < rust-dump/target/release/sanguis-rust-dump) bytes blood-vt=$(wc -c < blood-vt/sanguis-blood-vt) bytes"
exit $RC
