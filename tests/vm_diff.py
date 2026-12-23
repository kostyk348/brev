#!/usr/bin/env python3
"""Дифтест: один и тот же скрипт через байткод-VM и через дерево.

Любое расхождение вывода или кода выхода — провал: VM не имеет права менять смысл.
Скрипты, читающие живые данные, получают фикстуру аргументом.

Детерминизм (W4): аргументы скрипту передаются ПОСЛЕ `--` (позиционные
аргументы `brev run` — это путь к файлу, а не `args()`); фикстура берётся из
`tests/fixtures/`, а не из живого `/proc/meminfo`.  Раньше `regex_report.brev`
читал живой `/proc/meminfo` и давал 0/1 расхождение от прогона к прогону.
"""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BREV = ROOT / "target/release/brev"
CASES = sorted((ROOT / "examples").glob("*.brev")) + sorted(
    (ROOT / "examples/lib").glob("*.brev")
)
# аргументы на случай: живой /proc/meminfo меняется между двумя прогонами,
# поэтому regex_report.brev получает фиксированный вход
EXTRA_ARGS = {
    "regex_report.brev": [str(ROOT / "tests/fixtures/meminfo.txt")],
}
# tools_audit.brev пишет отчёт `tools_audit.txt` в текущий каталог — запускаем
# его в одноразовом каталоге, чтобы дифтест не пачкал репозиторий; путь к
# репозиторию передаётся аргументом (абсолютный → одинаков в обоих прогонах)
ISOLATED_CWD = {"tools_audit.brev"}
EXTRA_ARGS["tools_audit.brev"] = [str(ROOT)]


def run(path: Path, env_extra: dict) -> tuple[int, str]:
    env = dict(os.environ)
    env.update(env_extra)
    extra = ["--", *EXTRA_ARGS[path.name]] if path.name in EXTRA_ARGS else []
    args = [str(BREV), "run", str(path), *extra]
    cwd = tempfile.mkdtemp(prefix="brev-diff-") if path.name in ISOLATED_CWD else ROOT
    done = subprocess.run(
        args, capture_output=True, text=True, timeout=120, env=env, cwd=cwd
    )
    return done.returncode, (done.stdout + done.stderr).strip()


failures = 0
for case in CASES:
    vm_rc, vm_out = run(case, {})
    tree_rc, tree_out = run(case, {"BREV_NO_VM": "1"})
    same = (vm_rc == tree_rc) and (vm_out == tree_out)
    print(f"{'OK  ' if same else 'DIFF'} {case.relative_to(ROOT)}  rc={vm_rc}/{tree_rc}")
    if not same:
        failures += 1
        print("  vm  :", vm_out[:300].replace("\n", " | "))
        print("  tree:", tree_out[:300].replace("\n", " | "))

print(f"\nсравнено {len(CASES)} файлов, расхождений: {failures}")
sys.exit(1 if failures else 0)
