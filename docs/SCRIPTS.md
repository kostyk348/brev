# examples/scripts — 7 реальных скриптов вместо Bash-клея

Срез «реальной пользы» из `docs/RESEARCH-ecosystem.md` §3: каждый скрипт заменяет
связку `grep`/`awk`/`sed`/`sort`/`uniq`/`find` и возвращает структуру (JSON), а не
только текст. Без аргументов скрипт — тихая библиотека: `main(args())` — no-op,
поэтому его безопасно `load()`-ить из тестов и вызывать функции напрямую.

Все 7 скриптов проходят `brev check` без диагностик и `brev fmt --check` (exit 0).
Тесты: `examples/tests/scripts_test.brev` — **80 сценарных кейсов**; фикстуры —
`examples/scripts/fixtures/`.

```
brev test examples/tests/scripts_test.brev            # 80 passed
brev test examples/tests/scripts_test.brev --json     # машиночитаемый отчёт
brev test examples/tests/scripts_test.brev --filter fs_sweep
cargo build --release && ./target/release/brev test examples/tests/*.brev  # 181 passed
```

## Сводка

| Скрипт | Что делает | caps | Тестов |
|---|---|---|---|
| `todo_scan.brev` | TODO/FIXME/HACK по дереву: хиты с номерами строк, `by_tag`, `errors`, JSON-отчёт | `:fs :env` | 15 |
| `csv2json.brev` | CSV → JSON: BOM, кавычки, `--cols`, битые строки в `errors` | `:fs :env` | 14 |
| `log_triage.brev` | лог: уровни ERROR/WARN/INFO, топ-5 модулей, последний таймстамп | `:fs :env` | 9 |
| `fs_sweep.brev` | glob → план rename/delete/write, dry-run по умолчанию, `--apply` + лог | `:fs :proc :env` | 11 |
| `pkg_check.brev` | CI-аудит: LICENSE/README, `brev check` всех `.brev`, `cargo check`, exit 1 при провале | `:proc :fs :env` | 11 |
| `diff_lines.brev` | построчное сравнение двух файлов: `changed/missing/extra`, номер строки, JSON | `:fs :env` | 9 |
| `api_health.brev` | HTTP GET по списку URL: `{url code ms status}`; мост через curl до `:net` | `:proc :env` | 11 |

Общие свойства: детерминированный вывод (нет времени/случайностей; `json_print`
сохраняет порядок вставки), ошибки чтения/процессов — значения в отчёте
(`attempt`), `args()` — позиционные аргументы после `--`, `caps` — только
необходимые.

## Запуск и живые примеры

### S1. `todo_scan.brev`

```
brev run examples/scripts/todo_scan.brev -- <root|file> [exts] [out.json]
# exts по умолчанию: rs,brev,md; out.json по умолчанию todo_report.json
brev run examples/scripts/todo_scan.brev -- examples/scripts/fixtures/todo_tree rs,md /tmp/todo.json
```
```
todo_scan: root=examples/scripts/fixtures/todo_tree files=2 files_with=2
total=5 by_tag={"TODO":2,"FIXME":2,"HACK":1} errors=0
examples/scripts/fixtures/todo_tree/a.rs:1 [TODO] // TODO: handle empty input
...
report written: /tmp/todo.json
```
- Теги ищутся по словам (`[A-Za-z_][A-Za-z0-9_]*`), поэтому `TODOS` не считается.
- Нечитаемый/бинарный файл (например `fixtures/todo_tree/bad.bin`) → запись в
  `errors`, `hits` пустой, скрипт не падает.
- Два прогона дают байт-в-байт одинаковый JSON; проверяется `json_parse(json_print(...))`.

### S2. `csv2json.brev`

```
brev run examples/scripts/csv2json.brev -- <file.csv> [--cols a,b] [--out out.json]
brev run examples/scripts/csv2json.brev -- examples/scripts/fixtures/basic.csv --cols name,id
```
```json
{"header":["name","id"],"rows":[{"name":"Alice","id":"1"},{"name":null,"id":"2"},{"name":"Bob, Jr.","id":"3"}],"errors":[]}
```
- Поддержано: BOM, пробелы вокруг заголовков/полей, кавычки (`"Bob, Jr."`,
  `""` → `"`), пустые значения → `null`.
- Строка с лишними/недостающими полями или незакрытой кавычкой не валит файл:
  `{"row": N, "error": "expected 3 fields, got 2"}` в `errors`. `row` — номер
  непустой строки данных с 1.
- Ошибка чтения файла — тоже JSON-отчёт (`{"error": ...}`), а не трейсбек.
- `--cols` задаёт проекцию и порядок ключей; отсутствующий ключ → `null`.

### S3. `log_triage.brev`

```
brev run examples/scripts/log_triage.brev -- <file.log> [out.json]
```
```
log_triage: lines=13 ERROR=5 WARN=3 INFO=4 other=1
last_ts=2026-12-20 10:00:12 top_modules=db.pool=4, net.http=3, app.boot=2, auth.tok=2, api.gw=1
report written: /tmp/log.json
```
- Формат строки: `YYYY-MM-DD HH:MM:SS LEVEL [module] message`; уровень —
  первое слово-уровень (`WARNING` нормализуется в `WARN`), мусор без уровня
  считается в `other` и не падает.
- Топ-5 модулей: по count desc, при равенстве — по имени asc; последний
  таймстамп — из последней строки с ним (иначе `null`).
- Проверено на 10 000 строк: 0.10 с, `ERROR` в отчёте == `grep -c ERROR`, отчёт
  детерминирован.

### S4. `fs_sweep.brev`

```
brev run examples/scripts/fs_sweep.brev -- <root> <pattern> <rename|delete|write> [--apply] [--log path]
brev run examples/scripts/fs_sweep.brev -- examples/scripts/fixtures/sweep "**/*.tmp" rename
```
```
fs_sweep: mode=dry-run total=2
status: planned=1 skip=1 ok=0 failed=0
examples/scripts/fixtures/sweep/a.tmp -> examples/scripts/fixtures/sweep/a [rename:skip] (target exists)
examples/scripts/fixtures/sweep/sub/b.tmp -> examples/scripts/fixtures/sweep/sub/b [rename:planned]
```
- `rename` убирает последнее расширение (`a.tmp → a`, без расширения → `.renamed`);
  `delete` → `rm -f`; `write` нормализует CRLF → LF.
- Без `--apply` ничего не меняется на диске и лог не пишется; с `--apply` пишется
  лог операций (по умолчанию `fs_sweep.log`), список строк лога совпадает с планом.
- Коллизия цели (`a` уже есть) → `skip (target exists)`, файл не перезаписывается.
- Встроенных `rename`/`delete` в языке нет, поэтому применённые операции идут
  через `exec("mv")`/`exec("rm")` под `:proc`; чтение/запись — `read`/`write` под `:fs`.
- Тесты применяют действия на `/tmp/brev_scripts_sweep_test` (setup сбрасывает
  состояние каждый прогон), фикстуры в репозитории не мутируются.

### S5. `pkg_check.brev`

```
brev run examples/scripts/pkg_check.brev -- <root> [--json] [--no-cargo] [--timeout S] [--brev PATH]
brev run examples/scripts/pkg_check.brev -- examples/scripts/fixtures/pkg_bad --no-cargo; echo $?  # 1
```
```
pkg_check: total=4 failed=3
FAIL file:LICENSE (code 1)
FAIL file:README (code 1)
FAIL brev:examples/scripts/fixtures/pkg_bad/broken.brev (code 3)
ok   brev:examples/scripts/fixtures/pkg_bad/good.brev (code 0)
E-RUNTIME: pkg_check: 3 check(s) failed
```
- Проверки: `LICENSE`, `README(.md)`, `brev check` по всем `*.brev` дерева,
  `cargo check --quiet` при наличии `Cargo.toml` (отключается `--no-cargo`).
- `ok` — только `code == 0`; stdout команд не парсится (ложный «ok» исключён).
- Лимит времени — через `timeout(1)`; код 124 помечается `"timed_out": true`.
  Ошибка запуска/exec — значение с `code: -1`.
- `--json` печатает только JSON-отчёт (`{ok,total,failed,checks[]}`) — удобно для CI;
  при провале после отчёта вызывается `error(...)` → exit 1.

### S6. `diff_lines.brev`

```
brev run examples/scripts/diff_lines.brev -- <a> <b> [max]
brev run examples/scripts/diff_lines.brev -- examples/scripts/fixtures/diff_a.txt examples/scripts/fixtures/diff_b.txt
```
```
diff_lines: same=2 changed=1 missing=1 extra=0 identical=false
line 2 changed: beta | BETA
line 4 missing: delta | -
{"lines_a":4,"lines_b":3,"same":2,"changed":1,"missing":1,"extra":0,"identical":false,"diffs":[...]}
```
- `changed` — строка есть в обоих, но различается; `missing` — строка есть в `a`,
  хвост `b` кончился; `extra` — наоборот. `diffs` обрезается до `max` (20), счётчики
  остаются полными.
- Идентичные файлы → `{"changed":0, "identical":true}`; пустые файлы — тоже.
- Реализация — `reduce` по индексам, O(n), без копирования файлов и списков на шаг.
- Ошибка чтения любого файла → JSON `{"error": ...}`, exit 0 (ошибка как значение).

### S7. `api_health.brev` — мост через curl до появления `:net`

```
brev run examples/scripts/api_health.brev -- <url> [url...] [--timeout S]
brev serve --port 7892 &
brev run examples/scripts/api_health.brev -- http://127.0.0.1:7892/ http://127.0.0.1:7892/nope --timeout 2
```
```
api_health: total=2 ok=1 fail=1 timeout=0 error=0
ok http://127.0.0.1:7892/ code=200 ms=0
fail http://127.0.0.1:7892/nope code=404 ms=0
{"total":2,"ok":1,"fail":1,"timeout":0,"error":0,"targets":[...]}
```
- **Нативного `:net` в языке пока нет** (см. `docs/RESEARCH-ecosystem.md` §1).
  Это осознанный мост: `exec("curl" "-sS" "-o" "/dev/null" "-w" "%{http_code} %{time_total}"
  "--max-time" timeout url)` под `caps(:proc)`. Когда `:net` появится — заменяется
  тело `ah_probe()` и `:proc` убирается из `caps`.
- `status`: `ok` (HTTP 200) | `fail` (иной код) | `timeout` (curl exit 28) |
  `error` (иное: сеть/exec). Одна упавшая цель не валит остальные.
- `--timeout` → `--max-time curl`, по умолчанию 5 с; `ms` — из `%{time_total}`.
- Проверено живьём на локальном `brev serve`: `GET /` → 200 ok, `/nope` → 404 fail,
  недоступный порт → error с текстом curl.

## Фикстуры

`examples/scripts/fixtures/`:
- `todo_tree/` — `a.rs` (3 тега), `b.md` (2), `c.txt` (не в дефолтных ext),
  `bad.bin` (невалидный UTF-8 → `errors`);
- `basic.csv` (BOM, пустая ячейка, `"Bob, Jr."`), `messy.csv` (3 битые строки);
- `sample.log` (13 строк, 5 ERROR), `quiet.log` (ноль ERROR);
- `sweep/` — `a.tmp` с существующей целью `a`, `sub/b.tmp`, `keep.txt`;
- `pkg_ok/` (LICENSE + README.md + good.brev), `pkg_bad/` (без LICENSE/README +
  broken.brev);
- `diff_a.txt` / `diff_b.txt` (известное отличие на строке 2 и missing на 4),
  `diff_same_*`, `diff_empty_*`.

## Границы и честные замечания

- **stdin не читается**: язык не умеет `cat file | brev script` — все входы
  передаются аргументами/файлами (`args()`, `read()`). Это ограничение ядра, не скриптов.
- `check` и `fmt` на новых файлах чистые; `:any` стоит только на клаузах, где
  вывод типов упирается в guard/возврат (`sw_rename_to`, `ts_strip_slash`,
  `pc_exec_timeout`), чтобы не плодить `E-DYN`.
- `fs_sweep` и `pkg_check` зависят от Unix-утилит `timeout`/`sh`/`mv`/`rm`;
  `api_health` — от `curl`. Всё это спрятано за функциями с комментарием, что при
  появлении примитивов (`:net`, rename/delete) заменяется.
- Тестовый кейс `fs_sweep` с `--apply` пишет в `/tmp/brev_scripts_sweep_test` и
  сбрасывает его в setup, поэтому повторный прогон `brev test` идемпотентен.
