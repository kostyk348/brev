#!/usr/bin/env bash
# sanguis/bench.sh — perf/memory benchmark of the sanguis implementations:
#   rust-dump   (tadd-vt, Rust)   — reference
#   blood-vt    (pkg/vt, Blood)   — standalone Blood binary
#   rust-caller (Rust -> libsanguisvt.so, Blood cdylib via C ABI)
#
# Measures, over the merged corpus (177 cases):
#   * N=20 full-corpus runs per binary: total, mean, median, min, max (ms)
#   * peak RSS per binary (os.wait4 ru_maxrss KiB; /usr/bin/time is not installed here)
#   * process startup: median wall time for 50 spawns on an empty corpus
#   * per-call FFI latency: `sanguis-rust-caller --bench 1000`
#   * build timings for blood check/test/build and cargo
#   * binary sizes
#
# Usage: bash sanguis/bench.sh [iterations]   (default 20)
set -uo pipefail
cd "$(dirname "$0")"
HERE="$PWD"
export PATH="$HOME/.local/bin:$PATH"
N="${1:-20}"

now_ms() { date +%s%3N; }

say() { echo "== $*"; }
run_timed_build() {
    # run_timed_build <label> <workdir> <command...>
    local label="$1" dir="$2"; shift 2
    local t0; t0=$(now_ms)
    ( cd "$dir" && "$@" >/dev/null 2>&1 )
    local rc=$?
    local dt=$(( $(now_ms) - t0 ))
    printf "build: %-34s %5d ms  rc=%d\n" "$label" "$dt" "$rc"
    return $rc
}

say "[1/6] builds (times include only this invocation; cache may be warm or cold)"
run_timed_build "blood check (ffi)" ffi-demo/blood-vt-ffi blood check
run_timed_build "blood test (ffi)" ffi-demo/blood-vt-ffi blood test
run_timed_build "blood build cdylib (ffi)" ffi-demo/blood-vt-ffi \
    blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so
run_timed_build "blood check (blood-vt)" blood-vt blood check
run_timed_build "blood test (blood-vt)" blood-vt blood test
run_timed_build "blood build (blood-vt)" blood-vt blood build -o sanguis-blood-vt
run_timed_build "cargo build --release (dump)" rust-dump cargo build --release
run_timed_build "cargo build --release (caller)" ffi-demo/rust-caller cargo build --release

say "[2/6] corpus merge"
mkdir -p out
python3 - corpus/cases.json corpus/resize-cases.json out/corpus.json <<'PY' || exit 1
import json, sys
cases = json.load(open(sys.argv[1], encoding="utf-8"))["cases"]
cases += json.load(open(sys.argv[2], encoding="utf-8"))["cases"]
json.dump({"cases": cases}, open(sys.argv[3], "w", encoding="utf-8"), ensure_ascii=False)
print(f"corpus: {len(cases)} cases -> {sys.argv[3]}")
PY
printf '{"cases":[]}\n' > out/empty.json

RUST_DUMP=rust-dump/target/release/sanguis-rust-dump
BLOOD_VT=blood-vt/sanguis-blood-vt
RUST_CALLER=ffi-demo/rust-caller/target/release/sanguis-rust-caller

say "[3/6] full-corpus runs, N=$N (wall ms per process invocation, whole feed)"
for pair in "rust-dump:$RUST_DUMP" "blood-vt:$BLOOD_VT" "rust-caller:$RUST_CALLER"; do
    label="${pair%%:*}"; bin="${pair#*:}"
    if [ ! -x "$bin" ]; then
        echo "bench: missing $bin — skip $label"
        continue
    fi
    times=""
    for _ in $(seq 1 "$N"); do
        t0=$(now_ms)
        "$bin" out/corpus.json > /dev/null || { echo "bench: $label failed"; exit 1; }
        times="$times $(( $(now_ms) - t0 ))"
    done
    python3 - "$label" "$times" <<'PY'
import statistics, sys
label = sys.argv[1]
xs = sorted(int(x) for x in sys.argv[2].split())
print(f"run: {label:<12} n={len(xs)} total={sum(xs)} ms mean={statistics.mean(xs):.2f} ms median={statistics.median(xs):.2f} ms min={xs[0]} ms max={xs[-1]} ms")
PY
done

say "[4/6] peak RSS + single-run wall (os.wait4 ru_maxrss) and output parity"
python3 - "$RUST_DUMP" "$BLOOD_VT" "$RUST_CALLER" <<'PY'
import os, sys, time
bins = dict(zip(["rust-dump", "blood-vt", "rust-caller"], sys.argv[1:4]))
outputs = {}
for label, binary in bins.items():
    if not os.access(binary, os.X_OK):
        print(f"rss: {label:<12} missing")
        continue
    out_path = f"out/{label}.rss.jsonl"
    t0 = time.perf_counter()
    pid = os.fork()
    if pid == 0:
        fd = os.open(out_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
        os.dup2(fd, 1)
        os.close(fd)
        os.execv(binary, [binary, "out/corpus.json"])
        os._exit(127)
    _, status, ru = os.wait4(pid, 0)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    outputs[label] = open(out_path, "rb").read()
    print(
        f"rss: {label:<12} maxrss_kib={ru.ru_maxrss} wall_ms={dt_ms:.2f} "
        f"cpu_ms={(ru.ru_utime + ru.ru_stime) * 1000:.2f} status={status}"
    )
base = outputs.get("blood-vt")
for label, data in outputs.items():
    if label == "blood-vt":
        continue
    same = data == base
    print(f"parity: {label} vs blood-vt: {'BYTE-IDENTICAL' if same else 'DIFF (see compare.py whitelist)'} ({len(data)} bytes)")
PY
# rust-caller via .so vs blood-vt standalone binary must be byte-identical;
# rust-dump vs blood-vt has the 22 classified diffs (checked by check.sh).
if [ -x "$RUST_CALLER" ] && [ -x "$BLOOD_VT" ]; then
    "$RUST_CALLER" out/corpus.json > out/ffi.jsonl
    "$BLOOD_VT" out/corpus.json > out/blood-bench.jsonl
    if cmp -s out/ffi.jsonl out/blood-bench.jsonl; then
        echo "parity: rust-caller (via .so) vs blood-vt binary: BYTE-IDENTICAL over corpus"
    else
        echo "parity: rust-caller (via .so) vs blood-vt binary: DIFF"
    fi
fi

say "[5/6] process startup (50 spawns, empty corpus, median wall ms)"
python3 - "$RUST_DUMP" "$BLOOD_VT" "$RUST_CALLER" <<'PY'
import os, statistics, subprocess, sys, time
for label, binary in zip(["rust-dump", "blood-vt", "rust-caller"], sys.argv[1:4]):
    if not os.access(binary, os.X_OK):
        print(f"startup: {label:<12} missing")
        continue
    xs = []
    for _ in range(50):
        t0 = time.perf_counter()
        subprocess.run([binary, "out/empty.json"], stdout=subprocess.DEVNULL, check=True)
        xs.append((time.perf_counter() - t0) * 1000.0)
    xs.sort()
    print(f"startup: {label:<12} spawns={len(xs)} median={statistics.median(xs):.3f} ms mean={statistics.mean(xs):.3f} ms p95={xs[int(len(xs)*0.95)-1]:.3f} ms min={xs[0]:.3f} ms")
PY

say "[6/6] FFI per-call latency (rust-caller --bench 1000)"
"$RUST_CALLER" out/corpus.json --bench 1000 || true

say "sizes"
for f in "$RUST_DUMP" "$BLOOD_VT" "$RUST_CALLER" ffi-demo/blood-vt-ffi/libsanguisvt.so ffi-demo/blood-vt-ffi/sanguis_vt.h; do
    if [ -e "$f" ]; then
        printf "size: %-58s %d bytes\n" "$f" "$(wc -c < "$f")"
    fi
done
echo "bench: done"
