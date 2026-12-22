#!/usr/bin/env python3
"""Парный замер ДО/ПОСЛЕ патча P2: два бинарника вперемешку, медиана + IQR.

Методика (см. bench/README.md и docs/PERF.md §8): раунды вперемешку A,B,A,B,
первые 2 раунда каждой стороны — прогрев; «разница < удвоенного IQR — не
разница». BREV_BEFORE/BREV_AFTER — пути к бинарникам.
"""
import os
import statistics
import subprocess
import sys
import time

BEFORE = os.environ.get("BREV_BEFORE", "/tmp/brev-before")
AFTER = os.environ.get("BREV_AFTER", "target/release/brev")

CASES = {
    "fib(22) рекурсия": "fib(n) = n when n < 2. fib(n) = fib(n - 1) + fib(n - 2). fib(22).",
    "fact(20)": "fact(n) = 1 when n <= 1. fact(n) = n * fact(n - 1). fact(20).",
    "сумма цикла 200k": "sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(200000).",
    "пайплайн 200k": "nums = range(0 200000). len(nums|filter(\\(x) x % 2 = 0)|map(\\(x) x * 2)).",
    "строки 20k": 'range(0 20000)|map(\\(x) str(x))|join(" ").',
    "dict get 100k": 'd = range(0 1000)|reduce(\\(acc x) set(str(x) x acc) dict("k" 0)). len(d).',
}

WARMUP = 2
ROUNDS = 11

ARGS = ["eval"]


def one(binary: str, source: str) -> float:
    start = time.perf_counter()
    done = subprocess.run(
        [binary, "eval", source, "--max-depth", "400000", "--stack-mb", "512"],
        capture_output=True,
        text=True,
        timeout=300,
    )
    elapsed = time.perf_counter() - start
    if done.returncode != 0:
        raise SystemExit(f"ошибка прогона {binary}: {done.stderr[-300:]}")
    return elapsed


def iqr(samples):
    q = statistics.quantiles(samples, n=4)
    return q[2] - q[0]


def main() -> int:
    print(f"{'случай':<20}{'до, мс':>10}{'после, мс':>11}{'ускорение':>10}{'на элемент':>12}")
    shaky = False
    for name, source in CASES.items():
        a, b = [], []
        for _ in range(ROUNDS):
            a.append(one(BEFORE, source))
            b.append(one(AFTER, source))
        a, b = a[WARMUP:], b[WARMUP:]
        ma, mb = statistics.median(a) * 1000, statistics.median(b) * 1000
        speedup = ma / mb if mb else 0.0
        flag = ""
        if iqr(a) / ma > 0.05 or iqr(b) / mb > 0.05:
            flag = " (шумно)"
            shaky = True
        per_el = f"{mb * 1e6 / 200000:.0f} нс" if "200k" in name else "-"
        print(f"{name:<20}{ma:>10.1f}{mb:>11.1f}{speedup:>9.2f}×{per_el:>12}{flag}")
    return 1 if shaky else 0


if __name__ == "__main__":
    sys.exit(main())
