#!/usr/bin/env python3
"""Парный замер политика-против-политики: байткод-VM против дерева (BREV_NO_VM).

Методика (см. bench/README.md):
* прогоны вперемешку A,B,A,B,… — дрейф машины не выдаёт себя за разницу;
* первые 2 раунда каждой стороны — прогрев, в медиану не идут (холодный
  кеш страниц и файлов стоит сотни миллисекунд и портит маленькие случаи);
* медиана + минимум + межквартильный размах; при IQR > 5 % от медианы
  случай помечается «шумно» — доверять ему нельзя;
* для конвейеров печатается время на элемент (нс), потому что при 200k
  элементов абсолютное время грубее, чем наносекунды на элемент.
"""
import os
import statistics
import subprocess
import sys
import time

BREV = os.environ.get("BREV_BIN", "target/release/brev")

CASES = {
    "fib(22) рекурсия": "fib(n) = n when n < 2. fib(n) = fib(n - 1) + fib(n - 2). fib(22).",
    "fact(20)": "fact(n) = 1 when n <= 1. fact(n) = n * fact(n - 1). fact(20).",
    "сумма цикла 200k": "sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(200000).",
    "пайплайн 200k": "nums = range(0 200000). len(nums|filter(\\(x) x % 2 = 0)|map(\\(x) x * 2)).",
    "строки 20k": 'range(0 20000)|map(\\(x) str(x))|join(" ").',
    "dict get 100k": 'd = range(0 1000)|reduce(\\(acc x) set(str(x) x acc) dict("k" 0)). len(d).',
}

WARMUP = 2
ROUNDS = 9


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


def iqr(samples):
    q = statistics.quantiles(samples, n=4)
    return q[2] - q[0]


def main() -> int:
    print(f"{'случай':<20}{'VM, мс':>10}{'дерево, мс':>12}{'VM быстрее':>12}{'на элемент':>12}")
    noisy = False
    for name, source in CASES.items():
        vm, tree = [], []
        for _ in range(ROUNDS):
            vm.append(one(source, no_vm=False))
            tree.append(one(source, no_vm=True))
        vm, tree = vm[WARMUP:], tree[WARMUP:]
        mv, mt = statistics.median(vm) * 1000, statistics.median(tree) * 1000
        ratio = mt / mv if mv else 0.0
        flag = ""
        if iqr(vm) / statistics.median(vm) > 0.05 or iqr(tree) / statistics.median(tree) > 0.05:
            flag = " (шумно)"
            noisy = True
        # «пайплайн 200k» и «сумма цикла 200k»: делить на число элементов/вызовов
        per_el = f"{mv * 1e6 / 200000:.0f} нс" if "200k" in name else "-"
        print(f"{name:<20}{mv:>10.1f}{mt:>12.1f}{ratio:>11.2f}×{per_el:>12}{flag}")
    return 1 if noisy else 0


if __name__ == "__main__":
    sys.exit(main())
