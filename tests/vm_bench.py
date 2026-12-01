#!/usr/bin/env python3
"""Парный замер: байткод-VM против дерева, один и тот же скрипт.

Каждая пара запускается вперемешку (A,B,A,B,…), чтобы дрейф машины не выдавался
за разницу политик; печатается медиана и отношение.
"""
import os
import statistics
import subprocess
import sys
import time

BREV = "target/release/brev"

CASES = {
    "fib(22) рекурсия": "fib(n) = n when n < 2. fib(n) = fib(n - 1) + fib(n - 2). fib(22).",
    "fact(20)": "fact(n) = 1 when n <= 1. fact(n) = n * fact(n - 1). fact(20).",
    "сумма цикла 200k": "sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(200000).",
    "пайплайн 200k": "nums = range(0 200000). len(nums|filter(\\(x) x % 2 = 0)|map(\\(x) x * 2)).",
    "строки 20k": "range(0 20000)|map(\\(x) str(x))|join(\" \").",
}


def one(source: str, no_vm: bool) -> float:
    env = dict(os.environ)
    if no_vm:
        env["BREV_NO_VM"] = "1"
    start = time.perf_counter()
    done = subprocess.run(
        [BREV, "eval", source, "--max-depth", "400000", "--stack-mb", "512"],
        capture_output=True,
        text=True,
        timeout=300,
        env=env,
    )
    elapsed = time.perf_counter() - start
    if done.returncode != 0:
        raise SystemExit(f"ошибка прогона: {done.stderr[-300:]}")
    return elapsed


def main() -> int:
    rounds = 5
    print(f"{'случай':<22}{'VM, мс':>10}{'дерево, мс':>12}{'быстрее':>10}")
    for name, source in CASES.items():
        vm, tree = [], []
        for _ in range(rounds):
            vm.append(one(source, no_vm=False))
            tree.append(one(source, no_vm=True))
        mv, mt = statistics.median(vm) * 1000, statistics.median(tree) * 1000
        ratio = mt / mv if mv else 0.0
        print(f"{name:<22}{mv:>10.1f}{mt:>12.1f}{ratio:>9.2f}×")
    return 0


if __name__ == "__main__":
    sys.exit(main())
