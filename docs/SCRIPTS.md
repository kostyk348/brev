# examples/scripts — 12 реальных скриптов вместо Bash-клея

Срез «реальной пользы» из `docs/RESEARCH-ecosystem.md` §3: каждый скрипт заменяет
связку `grep`/`awk`/`sed`/`sort`/`uniq`/`find` и возвращает структуру (JSON), а не
только текст. Без аргументов скрипт — тихая библиотека: `main(args())` — no-op,
поэтому его безопасно `load()`-ить из тестов и вызывать функции напрямую.

Все 12 скриптов проходят `brev check` без диагностик и `brev fmt --check` (exit 0)
(тестовые файлы `examples/tests/*` намеренно не канонизируются `fmt`: раннеру нужны
запятые в `test_got("имя", got, want)`).
Тесты: `examples/tests/scripts_test.brev` — **80 сценарных кейсов** (7 клеевых
скриптов) и `examples/tests/eikon_scripts_test.brev` — **79 кейсов** (5 eikon-скриптов);
фикстуры — `examples/scripts/fixtures/` и `examples/scripts/fixtures/eikon/`.
Отдельно W8 добавляет **24 кейса** self-hosted токенизатора
(`examples/tests/selfhost_tokenizer_test.brev`, `examples/selfhost/`, `docs/SELFHOST.md`),
а W9 — **42 кейса** self-hosted парсера подмножества (`examples/tests/selfhost_parser_test.brev`,
`examples/selfhost/parser.brev`, `examples/selfhost/parse.brev`), W10 — **48 кейсов**
self-hosted принтера (`examples/tests/selfhost_printer_test.brev`,
`examples/selfhost/printer.brev`, `examples/selfhost/print.brev`, `tests/selfhost_fmt_diff.py`);
W11 расширяет подмножество парсера/принтера (variants/case/contracts/export/undef/is):
**66** кейсов парсера и **73** кейса принтера.

```
brev test examples/tests/scripts_test.brev            # 80 passed
brev test examples/tests/eikon_scripts_test.brev      # 79 passed
brev test examples/tests/selfhost_tokenizer_test.brev # 24 passed
brev test examples/tests/selfhost_parser_test.brev    # 66 passed
brev test examples/tests/selfhost_printer_test.brev   # 73 passed
brev test examples/tests/scripts_test.brev --json     # машиночитаемый отчёт
brev test examples/tests/scripts_test.brev --filter fs_sweep
cargo build --release && ./target/release/brev test examples/tests/*.brev  # 423 passed (13 файлов)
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
| `eikon_init.brev` | boot/init-конфиг eikon → проверка ключей, монтирования, сервисы, план загрузки | `:fs :env` | 16 |
| `fstab_gen.brev` | манифест монтирований → канонические строки fstab (pass 0/1/2), дубликаты/ошибки | `:fs :env` | 16 |
| `generations.brev` | ФС по поколениям через хук-ФС: id, файлы, байты, current/latest, итог | `:fs :env` | 13 |
| `proc_view.brev` | ps-подобный обзор `/proc` через хуки: pid, name, state, ppid, rss, топ по памяти | `:fs :env` | 12 |
| `net_conf.brev` | разбор/валидация/канонический формат сетевой конфигурации (iface/route) | `:fs :env` | 22 |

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

## Eikon-скрипты (W7): только существующие хуки `brev_eval_ctx`

Пять скриптов ниже — сценарии для eikon (загрузка, таблица монтирования, поколения ФС,
`/proc`, сеть). Они используют **только** `caps(:fs :env)` и существующие хуки
`fs_read/fs_ls/fs_stat/fs_canonicalize` из `BrevVtable`: новых хост-хуков не добавлено,
поэтому те же скрипты работают и в CLI, и под `brev_eval_ctx` с виртуальной ФС
(тест `ctx_runs_an_eikon_script_through_virtual_fs_hooks` в `crates/brev-embed` гоняет
`eikon_init.brev` из Rust/C ABI). Каждый скрипт даёт одинаковый вывод с `BREV_NO_VM=1`
(дерево = VM), проходит `brev check` и `brev fmt --check`.

### S8. `eikon_init.brev`

```
brev run examples/scripts/eikon_init.brev -- examples/scripts/fixtures/eikon/init.conf
```
```
eikon_init: hostname=eikon mounts=2 services=2 ok=true
{"ok":true,"hostname":"eikon","root":"/dev/vda2","mounts":[...],"services":[...],"missing":[],"errors":[],"steps":["mount /boot vfat /dev/vda1","mount / btrfs /dev/vda2","hostname eikon","start sshd","start netd"]}
```
- Конфиг: `key=value`, `mount <device> <path> <fstype> [opts]`, `service <name> [after=<svc>]`.
- Обязательные ключи `hostname`, `root`; отсутствие → `missing` и `ok=false`. Битые строки —
  в `errors` (`unrecognised line`, `mount needs device path fstype`, …), разбор не падает.
- `steps` детерминирован: монтирования в порядке файла, `hostname`, затем сервисы в порядке файла.

### S9. `fstab_gen.brev`

```
brev run examples/scripts/fstab_gen.brev -- examples/scripts/fixtures/eikon/mounts.tsv
```
```
fstab_gen: entries=3 duplicates=0 errors=0 ok=true
{..., "lines":["/dev/vda1 / btrfs defaults,compress 0 1","/dev/vda2 /home ext4 defaults,noatime 0 2","/dev/vda3 none swap sw 0 0"], "fstab":"# generated ...\n..."}
```
- Вход: `<device> <mount> <fstype> [options]`; options по умолчанию `defaults`.
- `pass`: 1 для `/`, 0 для `swap`/`none`, 2 для остальных; `dump` всегда 0.
- Дубликаты точек монтирования → `duplicates` и `ok=false`; относительный путь (не `/` и не
  `none`) и короткая строка → `errors`. Пустой вход → пустой `fstab`.

### S10. `generations.brev`

```
brev run examples/scripts/generations.brev -- examples/scripts/fixtures/eikon/gen
```
```
generations: root=examples/scripts/fixtures/eikon/gen current=2 latest=2 total_bytes=47
gen 1 files=2 bytes=22 current=false
gen 2 files=2 bytes=25 current=true
```
- `<root>/<N>/...` — поколения (только числовые имена, сортировка по числу, не по строке);
  `<root>/current` (если есть) — номер текущего поколения; нечисловые записи игнорируются.
- Обход файлов через `glob`/`is_file?`/`size`/`ls` — под `brev_eval_ctx` это хуки
  `fs_ls`/`fs_stat`. Отсутствующий корень → `errors` с сообщением, не падение.

### S11. `proc_view.brev`

```
brev run examples/scripts/proc_view.brev -- examples/scripts/fixtures/eikon/proc
```
```
proc_view: root=examples/scripts/fixtures/eikon/proc count=3 total_rss_kb=3584 errors=0
pid=1 name=init state=S ppid=0 rss_kb=1024
pid=42 name=sh state=R ppid=1 rss_kb=512
pid=128 name=netd state=S ppid=1 rss_kb=2048
```
- `<root>/<pid>/status` в формате `/proc` (`Key: value`); нужны `Name`, `State`, `Pid`,
  `PPid`, `VmRSS` (значение `1024 kB` → `rss_kb=1024`). Нечисловые записи (`uptime`) пропускаются.
- `pv_sorted`/`pv_top` — порядок по `rss_kb` desc, при равенстве `pid` asc; отсутствующий
  `status` попадает в `errors`, остальные процессы остаются.

### S12. `net_conf.brev`

```
brev run examples/scripts/net_conf.brev -- examples/scripts/fixtures/eikon/net.conf
```
```
net_conf: interfaces=2 routes=1 errors=0 ok=true
# generated by net_conf.brev
[eth0]
mode = dhcp
[eth1]
mode = static
address = 10.0.0.2/24
gateway = 10.0.0.1
dns = 1.1.1.1,8.8.8.8
[route]
default via 10.0.0.1 dev eth1
```
- Формат: `iface <name> dhcp` | `iface <name> static <addr>/<prefix> [gw <ip>] [dns <ip>...]`,
  `route <dest> via <gw> dev <iface>`.
- IPv4 проверяется по октетам 0..255 (split/числа), CIDR — префикс 0..32; битый адрес/шлюз/
  строка маршрута и неизвестный режим → `errors` (`ok=false`), дубликаты имён → `duplicates`.

### S13. Сборка одного файла и self-hosting (W8)

```
# строгий бандлер: все литеральные load(...) встраиваются, load( не остаётся
brev pack examples/modules_demo.brev -o /tmp/demo.brev
# packed /tmp/demo.brev: 11 line(s), no load(...) left
brev run /tmp/demo.brev          # тот же stdout, что у исходника
BREV_NO_VM=1 brev run /tmp/demo.brev   # и на дереве без байткода — то же самое

# ошибки pack: цикл/нет модуля/нелитеральный load → E-PACK, exit 1; нет входа → exit 2
brev pack missing.brev        # pack: missing <ENTRY.brev>

# self-hosting токенизатор на BREV: JSON-поток токенов файла
brev run examples/selfhost/tokenize.brev -- examples/selfhost/fixtures/syntax.brev
brev tokens --lex examples/selfhost/fixtures/syntax.brev  # эталон на Rust-лексере
python3 tests/selfhost_diff.py                            # 24 файла, 6133 токена, 0 расхождений
```
- `brev pack` — **не** менеджер пакетов: манифеста/реестра/версий нет; поддерживаются только
  литеральные верхнеуровневые `load("…")`; вычисляемые пути — ошибка (остаются рантайму).
  `brev build` — прежняя мягкая версия (циклы режутся молча).
- Токенизатор (`examples/selfhost/tokenizer.brev`) — чистые функции без caps; покрытое
  подмножество и честные пределы (ASCII-имена, отсутствие изменяемых коллекций → чанкинг
  токенов, только лексер) — в `docs/SELFHOST.md`.
- Тесты: `examples/tests/selfhost_tokenizer_test.brev` — 24 кейса; CLI-тесты `pack` —
  `crates/brev-cli/tests/pack.rs` (2 теста, включая удаление всех модулей перед запуском).

### S14. Self-hosted парсер подмножества (W9)

```
# Rust-эталон AST (канонический s-expr, по элементу на строку)
brev ast examples/fact.brev
# (clause fact (n) (<= n 1) 1)
# (clause fact (n) nil (* n (fact (- n 1))))
# (expr (println "6! =" (fact 6)))

# тот же AST из парсера на BREV (лексер W8 + парсер W9)
brev run examples/selfhost/parse.brev -- examples/fact.brev

# 66 кейсов в языке и дифференциальный раннер (26 файлов, 18187 токенов, 0 расхождений,
# 1 пропуск с причиной: macro; VM == дерево)
brev test examples/tests/selfhost_parser_test.brev
python3 tests/selfhost_parser_diff.py

# файл вне подмножества — явный отказ Rust-дампа (exit 1)
brev ast examples/macros.brev   # E-AST: ... outside AST subset: item `macro`

# W11: варианты/case/контракты/export/undef тоже дампируются
brev ast examples/variants.brev
```
- Подмножество, границы и цифры покрытия — `docs/SELFHOST.md`; новые синтаксические формы
  и примитивы в W9–W11 не добавлялись. `parser.brev` проходит `check` (162 клаузы с `:any`)
  и разбирает свой исходник в дефолтном бюджете 64 МиБ (минимум ≈55.0 МиБ) и 10M шагов
  (6.50M VM / 7.62M дерево) — запас есть, но изменяемые буферы/GC всё ещё в списке следующих волн.
- CLI-тесты `ast` — `crates/brev-cli/tests/ast.rs` (2 теста: s-expr и отказ/exit 2).

### S15. Self-hosted принтер подмножества (W10–W11)

```bash
# печать канонического исходника из AST (как `brev fmt` на подмножестве)
brev run examples/selfhost/print.brev -- examples/fact.brev
# 73 кейса: точный текст, parse→print→reparse с тем же AST, идемпотентность
brev test examples/tests/selfhost_printer_test.brev
# дифф с Rust `brev fmt`: 12 фикстур без комментариев, 106 строк, 2681 байт,
# 12/12 побайтово, 0 расхождений; VM == дерево; идемпотентность + Rust-AST
python3 tests/selfhost_fmt_diff.py
```
- Фикстуры: `examples/selfhost/fixtures/fmt_*.brev` (basics, patterns, pipes, cond, lambda,
  records, precedence, strings, mixed + W11: variants, case, contracts) — без комментариев,
  потому что парсер W9–W11 их не хранит.
- Честные границы: комментарии и аннотации `:any` не сохраняются (на корпусе 26 файлов
  подмножества принтер совпадает с `brev fmt` в 23/26, остальные 3 — только из-за `:any`);
  канонический вид намеренно не сохраняет разбиение строк и нормализует префиксный конвейер
  в pipe-идиому; макросы/квазицитата/цитата вне подмножества; полного `fmt`/чекера/VM на BREV
  по-прежнему нет.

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
  `diff_same_*`, `diff_empty_*`;
- `eikon/init.conf` (hostname/root, 2 mount, 2 service), `eikon/mounts.tsv` (корень, /home, swap),
  `eikon/net.conf` (dhcp + static с dns, 1 route);
- `eikon/gen/` — поколения `1` (2 файла, 22 байта), `2` (2 файла, 25 байт), `current`=`2`,
  `notes.txt` (не поколение); `eikon/proc/` — `1/status`, `42/status`, `128/status`, `uptime`.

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
- Eikon-скрипты (W7) — это **не** новые хост-хуки: только `:fs`/`:env` и существующий
  vtable (`fs_read/fs_ls/fs_stat/fs_canonicalize`). Всё остальное — чистые функции над
  строками/списками; `load()` в тесте через `brev_eval_ctx` тоже идёт через хук `fs_read`.
- Для eikon-скриптов вход/выход — обычный текст (`status`, `fstab`, `net.conf`), а не
  бинарный формат: так их можно проверить фикстурами и глазами; тяжёлые данные
  (списки файлов, процессы) остаются структурами в JSON-отчёте.
