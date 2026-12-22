# RFC: BREV как полный язык — вехи, владение, приёмка

Дата: 2026-12-22. Источники: `docs/RESEARCH-patterns.md`, `docs/typing-strict-design.md`,
`docs/RESEARCH-verification.md`, `docs/RESEARCH-holyc-rust-full-language.md`,
`docs/RESEARCH-ecosystem.md`, `docs/PERF.md`. База: 6701ff6 (118 тестов, дифтест 15/15).

## Цель

Из «языка-для-агентов» сделать **полный язык**: строгая типизация по умолчанию, паттерны
в головах клауз, верификация (тотальность/завершение/контракты/эффекты), ×5–6 на горячих
путях, стандартная библиотека, тест-фреймворк в языке. Hot reload и caps сохраняются.

## Владение файлами (один писатель на файл в рамках волны)

| Модуль | Кто в какой волне |
|---|---|
| `check.rs`, `fmt.rs` | W1-fixes → W2-patterns → W4-verification |
| `parse.rs`, `value.rs` | W2-patterns → W3-typing |
| `eval.rs`, `bytecode.rs` | W1-perf → W2-patterns(интеграция) → W5-perf |
| `types.rs`, `infer.rs`, `builtins.rs` | W3-typing → W5-stdlib |
| `test.rs` (новый), `main.rs` | W1-test |
| `examples/lib/*`, `examples/*.brev` | W6-stdlib |

## Вехи и приёмка

### W1 — починка + тест-фреймворк + perf P2 (параллельно)
1. **fixes** (дефекты из RESEARCH-ecosystem §дефекты):
   - `check` следует за `load()` — 0 ложных E-UNBOUND на `examples/modules_demo.brev`;
   - `fmt --check` признаёт канон: 14/14 примеров проходят (`--check` exit 0);
   - `attempt` симметричен: обе ветки возвращают одинаковую форму (`{ok v}`/`{err e}`);
   - целочисленное деление: семантика `1/3 → 0` документируется в SYNTAX/SPEC (или
     меняется — решение фиксировать в одном коммите, не «как получится»).
2. **brev test**: `test name() = expr.` + `test_got`/`test_eq`, подкоманда `brev test`,
   свежий VM с fuel на тест, отчёт `--json` (got/want/line), exit 0/1/3. Тесты фреймворка
   — в `tests/`. Не трогать `eval.rs`/`bytecode.rs`/`check.rs`.
3. **perf P2** (по `docs/PERF.md`): монофонический inline-cache на место вызова +
   суперинструкции горячего пути. Гейт: `cargo test` зелёный, `tests/vm_diff.py` 0
   расхождений, числа в `bench/vm_bench.py` улучшаются или не падают; честная граница
   в `docs/PERF.md`.

### W2 — паттерны в головах клауз (по RESEARCH-patterns, срезы 1–4)
`[x|rest]`, `{x y}`, литералы, `_`, альтернативы; матрица клауз → дерево решений
(Maranget) в `load()`; диагностики E-PAT, W-UNREACH, W-NOMATCH (со свидетелем),
W-GUARDFALL, W-DUPGUARD. Канон `fmt` round-trip. Дифтест VM зелёный. Семантика
диспетчера по охранам не меняется побитово (Guard-узел с fall-through).

### W3 — строгая типизация (по typing-strict-design)
Одна линза strict над существующим проходом: `Ty::Any → Ty::Dyn(DynSrc)`, E-DYN как
warning, жёсткая E-TYPE на конфликт дыр; белый список проёмов; эскейп-хатч `p :any`.
Структурные записи с row-var. Варианты `variant Opt(some(x) none).` + `case v when <pat>`.
Единая таблица сигнатур в BUILTINS (убрать дубли typecheck_local). Тест occurs-in-context.

### W4 — верификация (по RESEARCH-verification, 5 фаз)
Эффекты: фиксированная точка по графу вызовов → per-function effect set в `check --json`.
Exhaustiveness: интервальный решатель охран (~300 строк) + свидетель «какой вход не покрыт».
Termination: SCT-графы (~200 строк) → E-TERM со свидетелем. Контракты `contract f needs …
ensures … .` со статической проверкой вызовов. Флаги `--totality`, `--contracts`; чекер
по-прежнему не блокирует исполнение (правило дома).

### W5 — stdlib, сеть, реальные скрипты, мост в eikon
- `brev_eval_ctx` с vtable-хуками эффектов (блокер №1 eikon: сейчас `:fs` бьёт по хост-ФС).
- `:net` примитивы минимального набора (TCP-клиент, HTTP GET) под `caps(:net)`.
- `examples/lib`: str, list, map, math, test, fmt — модули на BREV.
- 7 скриптов-сценариев из RESEARCH-ecosystem (todo_scan, csv2json, log_triage, fs_sweep,
  pkg_check, diff_lines, api_health) — каждый с сценарием и критерием приёмки.

### W6 — полировка и релиз
REPL-диагностика (ошибка ввода не убивает образ), `export`/`undef`, LSP поверх новых
диагностик, README/README.ru/CHANGELOG/номер версии, раздел «чего нет (честно)» обновлён.
Каждая веха: `cargo fmt --all` → `cargo test` → дифтест → коммит.

## Инварианты (не нарушать ни в одной волне)

1. Ноль зависимостей, Rust std only.
2. Чекер никогда не блокирует исполнение; предупреждения не E.
3. Новая синтаксическая форма учитывает все потребители: parse/check/fmt/VM/дифтест
   (см. app-builder: «форму учат четыре места»).
4. Канонический печататель обязан печатать форму, читаемую обратно; `fmt(fmt(x)) == fmt(x)`.
5. Дифтест `BREV_NO_VM` (VM vs дерево) на всех файлах — гейт каждого изменения eval/VM.
6. Провенанс: каждое изменение сопровождается тестом, поймавшим бы баг до фикса.

## Мост в eikon (после W5)

eikon ждёт: `brev_eval_ctx` (vtable эффектов), компактный интерпретатор в host-процессе,
скрипты init/утилит на BREV. План пользовательского слоя — `eikon-audit.md` +
`eikon-userland.md` в scratch-кэше; вехи ядра — Sv39 → вытеснение гостя → Linux-ABI
(лестница T0…T6, эталон `qemu-riscv64`) → fs поверх поколений → virtio-net/SMP.
