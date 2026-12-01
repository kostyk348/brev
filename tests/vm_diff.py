#!/usr/bin/env python3
"""Дифтест: один и тот же скрипт через байткод-VM и через дерево.

Любое расхождение вывода или кода выхода — провал: VM не имеет права менять смысл.
Скрипты, читающие живые данные, получают фикстуру аргументом.
"""
import os
import subprocess
import sys
from pathlib import Path

BREV = Path("target/release/brev")
CASES = sorted(Path("examples").glob("*.brev")) + sorted(Path("examples/lib").glob("*.brev"))
# аргументы на случай: живой /proc/meminfo меняется между двумя прогонами
EXTRA_ARGS = {"regex_report.brev": ["tests/fixtures/meminfo.txt"]}


def run(path: Path, env_extra: dict) -> tuple[int, str]:
    env = dict(os.environ)
    env.update(env_extra)
    args = [str(BREV), "run", str(path), *EXTRA_ARGS.get(path.name, [])]
    done = subprocess.run(args, capture_output=True, text=True, timeout=120, env=env)
    return done.returncode, (done.stdout + done.stderr).strip()


failures = 0
for case in CASES:
    vm_rc, vm_out = run(case, {})
    tree_rc, tree_out = run(case, {"BREV_NO_VM": "1"})
    same = (vm_rc == tree_rc) and (vm_out == tree_out)
    print(f"{'OK  ' if same else 'DIFF'} {case}  rc={vm_rc}/{tree_rc}")
    if not same:
        failures += 1
        print("  vm  :", vm_out[:300].replace("\n", " | "))
        print("  tree:", tree_out[:300].replace("\n", " | "))

print(f"\nсравнено {len(CASES)} файлов, расхождений: {failures}")
sys.exit(1 if failures else 0)
