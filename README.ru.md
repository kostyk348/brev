<div align="center">

# BREV

**Язык с синтаксисом клауз — для агентов, которые пишут код, и для людей, которым его читать.**

`fact(n) = 1 when n <= 1.` · `fact(n) = n * fact(n - 1).` · hot reload · эффекты под capabilities · детерминированные бюджеты

[![CI](https://github.com/kostyk348/brev/actions/workflows/ci.yml/badge.svg)](https://github.com/kostyk348/brev/actions/workflows/ci.yml)
[![tests](https://img.shields.io/badge/tests-74%20passing-22c55e)](#пруфы)
[![Rust](https://img.shields.io/badge/rust-2021%2C%20zero%20deps-orange)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

[English](README.md) · Русский

</div>

---

## Зачем ещё один язык

LLM надёжно пишет `f(a, b)` и `a + b * c`. Ломается он на трёх вещах: **закрывающие скобки**,
**`end`** и **отступы** в длинных блоках. BREV построена вокруг этой асимметрии:

| Решение | Что даёт |
|---|---|
| клауза — один оператор, кончается `.` | единственный закрывающий символ в языке; переносы и отступы не значат ничего |
| список аргументов закрывается **арностью** | `area(2 3) + area(4 5)` — ни одной `)` |
| `when` и `cond` вместо лестницы `if/else` | каждая ветка — отдельная правимая строка; считается только выбранная |
| конвейер `\|` (значение последним аргументом) | `xs\|filter(even?)\|map(sq)` вместо вложенных вызовов |
| заготовка `_` | `map(_ * 2)` — замыкание в пяти токенах, без `{}` |
| `--fuel`, `--max-depth`, `--stack-mb`, `caps(...)` | агент не может подвесить процесс или молча полезть на диск |
| `dict`, `json_parse`, `json_print`, `try` | клей-скрипты: JSON на входе, словарь на выходе, ошибки как значения |
| `matches?`/`find`/`find_all`/`replace` | regex внутри языка: разбор логов и `/proc` без второго рантайма |
| `load("lib.brev")` | модули: библиотека функций на несколько скриптов, с защитой от циклов |
| `exec(...)` под `caps(:proc)` | запуск реального процесса и `{code out err}`; шелл закрыт, пока не выдан |

Один и тот же смысл, замер: **60 лексем (s-expr) → 43 лексемы (BREV), −28 %**.

## Синтаксис в двух экранах

```brev
# факториал: две клаузы, одна охрана, ни одной закрывающей скобки
fact(n) = 1 when n <= 1.
fact(n) = n * fact(n - 1).
println("6! =", fact(6)).

sq(x) = x * x.
even?(x) = x % 2 = 0.
nums = range(0 10).
println("сумма квадратов чётных 0..9 =", nums|filter(even?)|map(sq)|reduce(add 0)).

# cond: ленивые ветки, без лестницы
grade(score) = cond score >= 90 then "A" score >= 75 then "B" score >= 60 then "C" else "F".

# модули и форматирование
caps(:fs).
load("lib/stats.brev").
println(format("среднее = {}", mean(list(4 8 15 16 23 42)))).
```

Полная грамматика и восемь правил однозначности — **[docs/SYNTAX.md](docs/SYNTAX.md)**.
Требования и конфликты — **[docs/SPEC.md](docs/SPEC.md)**.
Границы модулей и пределы — **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)**.

## Сборка и запуск

```bash
cargo build --release --offline   # ноль зависимостей, ≈950 КБ (954248 байт)
brev install                      # → ~/.local/bin/brev, chmod 755, подсказка про PATH
```

`brev install` превращает язык в настоящий скриптовый:

```brev
#!/usr/bin/env -S brev run
caps(:fs).
println("логов:", len(glob("/var/log/*.log"))).
```

```bash
chmod +x report.brev && ./report.brev      # запускается напрямую, коды 0/1/2/3
```

| Команда | Что делает |
|---|---|
| `brev run <file>` | исполнить программу (`--print` печатает последнее значение, `--trace` — дерево вызовов) |
| `brev eval "<source>"` | программа из одной строки; финальную `.` можно не писать |
| `brev repl` | живой образ; пустая строка отправляет вставленную группу клауз |
| `brev watch <file>` | hot reload по сохранению, образ и состояние сохраняются |
| `brev fmt <file> [--write\|--check]` | канонический вид; идемпотентен, `--check` возвращает 3, если файл не канонический |
| `brev dump <file> [--out img]` | определения и привязки данных обратно в исходник, по алфавиту |
| `brev check <file> [--json] [--fix]` | статика; `--fix` дописывает недостающий `caps(...)` |
| `brev tokens <file...>` | бюджет токенов: символы, строки, лексемы, прокси подслов |
| `brev install [--dir D]` | скопировать бинарь в `~/.local/bin` (или `D`) для скриптов с shebang |
| `brev caps` | список возможностей |

Глобальные флаги: `--fuel N` (бюджет шагов), `--max-depth N` (бюджет рекурсии),
`--stack-mb N` (стек интерпретатора — поднимает потолок глубины, см. [Пределы](#пределы)).
Коды выхода: `0` ок · `1` ошибка исполнения/чтения · `2` использование · `3` найдены статические проблемы.

## Используется по-настоящему

`scripts/health.brev` в репозитории [tools](https://github.com/kostyk348/tools) заменяет bash-проверку
и запускается прямо из shebang: бинарные артефакты, репро-набор аллокатора через `exec` под `:proc`,
размер дерева исходников — отчёт, подтверждённый замерами.

```brev
caps(:fs).
caps(:proc).
checks = list(
  list("lalloc.so" is_file?("target/release/liblalloc.so") "библиотека аллокатора"),
  list("keeper" is_file?("target/release/keeper") "демон-супервайзор")
).
line(c) = println("[ OK ] " + format("{} — {}", nth(c 0), nth(c 2))) when nth(c 1).
line(c) = println("[FAIL] " + format("{} — {}", nth(c 0), nth(c 2))) when not(nth(c 1)).
checks|map(line).
```

## Что есть в языке

| Область | Примитивы |
|---|---|
| ядро | клаузы, охраны `when`, `cond`, конвейер `\|`, заготовка `_`, лямбды `\(x) body`, `if/then/else`, `and`/`or`, `try`/`attempt` |
| числа | `+ - * / %`, `min`, `max`, `abs`, `round`, `floor`, `ceil`, `int` |
| строки | `+`, `len`, `upper`, `lower`, `trim`, `split`, `join`, `replace`, `contains?`, `starts?`, `ends?`, `slice`, `repeat`, `index_of`, `format` |
| коллекции | `list`, `push`, `nth`, `filter`, `map`, `reduce`, `fold`, `sort`, `range`, `len` |
| regex | `matches?`, `find`, `find_all`, `replace` — `.` `*` `+` `?` `[a-z]` `[^…]` `\d \w \s` и отрицания, **построчные** `^`/`$` |
| файлы (`:fs`) | `read`, `write`, `ls`, `glob` (`*`, `?`, `**`, абсолютные пути и `..`), `exists?`, `is_dir?`, `is_file?`, `mkdir`, `size`, `basename`, `dirname`, `path_join`, `ext` |
| данные | `dict`, `get`, `set`, `keys`, `vals`, `has?`, `json_parse`, `json_print` |
| модули | `load("path")` под `:fs`, без циклов, идемпотентно |
| процессы (`:proc`) | `exec(cmd args…)` → `{code out err}`; `args()` под `:env` |

Канонический разделитель пути — `/`: `glob`, `dirname`, `basename` и `path_join` принимают и `\`,
но возвращают `/`, поэтому один скрипт работает и на Linux, и на Windows.

## Пруфы

Все числа ниже — с реального прогона на этой машине: Linux 7.0.0, AMD Ryzen 7 7840HS,
rustc 1.99.0, release. CI гоняет тот же набор на `ubuntu-latest` и `windows-latest`.

| Утверждение | Доказательство |
|---|---|
| 74 теста зелёные | `cargo test` → `74 passed; 0 failed` |
| CI зелёный на двух платформах | `gh run list` → `success` и для linux-, и для windows-job |
| скрипт запускается из shebang | `brev install` → `which brev` → `./examples/shebang.brev` → `файлов .brev в /tmp: N` (считается на месте), exit 0 |
| hot reload в одном процессе | `brev watch examples/live.brev` + три сохранения → `frame: 0 10` → `frame: 0 100` → `frame: 0 1000`, три строки `[reload]` |
| `cond` считает только выбранную ветку | `cond false then undefined_fn() else 42.` → `42` |
| regex на реальных данных | `brev run examples/regex_report.brev` → 51 строка из `/proc/meminfo`, `MemTotal` → 14 ГБ |
| модули переиспользуют код | `brev run examples/modules_demo.brev` → `сумма 108 среднее 18 разброс 38` из `lib/stats.brev` |
| glob переносим | `len(glob("./**/*.rs"))` → 65 файлов в репозитории tools; тот же шаблон с `\` даёт столько же |
| ошибка до исполнения | `area(w h) = w * h.`, затем `area(2)` → `E-ARITY` уже на разборе |
| эффекты закрыты | `read("…")` без `caps(:fs)` → `E-CAP`; `attempt(\() read("x"))` → отказ **выходит** из обработчика |
| не подвешивает и не абортит | `spin(0)` → `E-DEPTH`; map на 100 000 с `--fuel 1000` → `E-FUEL`; оба exit 1 |
| канонический вид идемпотентен | `brev fmt a > b`, затем `brev fmt b > c` → `diff` пуст |
| автофикс одной командой | `brev check f.brev --fix` → `fix: added caps(:fs).`, затем `ok`, exit 0 |
| клей-скрипт целиком | `brev run examples/glue.brev` → JSON → словарь → счётчик → `exec` → `attempt`, 0.003 с |
| конвейер на 200 000 элементов | 0.058 с |
| 300 000 рекурсивных вызовов | `--stack-mb 1024 --max-depth 400000` → `300000`, exit 0 (см. [Пределы](#пределы)) |
| размер бинарника | 954248 байт, ноль крейтов |

## Пределы

Названы, измерены, не спрятаны:

- **Рекурсия ограничена нативным стеком.** При стеке по умолчанию (32 МБ) потолок —
  **15 360 вызовов**: `--max-depth` выше него обрезается с предупреждением, процесс отдаёт
  `E-DEPTH` и никогда не падает по stack overflow. Потолок растёт с `--stack-mb`; 300 000 вызовов
  требуют 1 ГБ и действительно проходят. Устранения хвостовой рекурсии нет — пишите через аккумулятор.
- **Regex — подмножество**: `.` `*` `+` `?`, классы символов, `\d \w \s` (и отрицания),
  построчные `^`/`$`, экранирование. Не поддержано: альтернация, группы захвата, ленивые
  квантификаторы, обратные ссылки.
- **`dump` пишет определения и привязки данных, не побочные эффекты.** Образ поднимает те же
  функции и значения; исходные `println` верхнего уровня не проигрываются.
- **Пока нет**: пользовательских макросов (нужно квазицитирование в ридере), статических типов,
  экосистемы пакетов, ABI для встраивания, FFI, LSP.
- Python не заменяется целиком: нет стандартной библиотеки и экосистемы. Заменяется клей для
  файлов, текста и JSON — то, где раньше был shell-скрипт или однострочник на Python.

## Дорожная карта

- [x] **M0** клаузы, охраны, конвейер, `_`, caps, fuel, глубина, `check`, `watch`, `repl`
- [x] **M1** `fmt` (идемпотентный канонический вид), дамп образа, `check --fix`, лямбды `\(x) body`, цитируемые данные
- [x] **M2a** `dict` + JSON (без зависимостей) + `try`/`attempt` + `exec` под `:proc` + строковый `+`
- [ ] **M2b** типы (HM, `--strict`), records, арены, байткод-VM
- [x] **M2c** `glob`/`ls` и операции над путями под `:fs` (Bash-клей), переносимые разделители
- [x] **M3** regex, `format`, модули `load`, `cond`, 13 повседневных примитивов, `brev install` + shebang · [ ] пользовательские макросы
- [ ] **M4** AOT через cranelift для «замороженных» модулей, FFI к Rust, рантайм приложений
- [ ] **M5** сетевой живой образ, LSP

## Файлы

[`.github/workflows/`](.github/workflows) · [`crates/`](crates) · [`docs/`](docs) ·
[`examples/`](examples) · [`CHANGELOG.md`](CHANGELOG.md) · [`LICENSE`](LICENSE)
