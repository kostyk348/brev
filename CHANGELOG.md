# Changelog

## 0.27.0 (W11) — self-hosted подмножество расширено (variants, case, контракты, export/undef), оптимизации self-parse, релиз

- **Self-hosted парсер и принтер: W11-формы (`examples/selfhost/parser.brev`,
  `examples/selfhost/printer.brev`).** Подмножество расширено на `variant V(c(x) none).`
  (конструкторы с полями/без, запятые — шум, дубли — ошибка), конструкторные паттерны
  `ctor(p ...)` в головах клауз (включая вложенные `some([x | xs])`), `case v when <pat> then
  <body> ... [else <body>]` (ветки-данные как у Rust-парсера: `_`, литералы, имена-конструкторы,
  вложенные `ctor(...)`; без `when`-веток — ошибка), `contract f needs ... ensures ... .`
  (в любом порядке, дубли/пустой — ошибка), `export f g.`/`undef h.` (списки имён до `.`,
  дубли/пустой — ошибка) и `is` (`n is int` → `(is n :int)`, prec как у сравнения). AST-узлы:
  `(variant NAME (ctor...))`, `(pat-ctor name args...)`, `(contract NAME needs ensures)`,
  `(export ...)`/`(undef ...)`, `case`-ветки `(case v (when pat body)... (else body))`.
  Принтер печатает всё это канонически как Rust `brev fmt` (`variant V(c(x) none).`,
  `contract f needs ... ensures ... .`, `case v when some(x) then x when none then 0`,
  `x is int`, `export f g.`, `undef h.`, конструкторные паттерны); `print → reparse`
  сохраняет AST, печать идемпотентна. Честные границы: макросы/квазицитата/цитата всё ещё
  вне подмножества, комментарии и `:any` не сохраняются, `case`-паттерны не принимают
  `:key` (как Rust `case_pat`), `Foo()` (0 аргументов) печатается `Foo` как Rust `Pat::Display`.
- **Rust-эталон `brev ast` (`parse::ast_dump`, W11).** Дамп печатает новые узлы тем же
  каноническим s-expr: `(variant Opt (some(x) none))`, `(pat-ctor some(_))` в паттернах,
  `(contract f (and (>= n 0) (is n :int)) (>= result 1))` (`nil` в отсутствующей половине),
  `(export f g)`, `(undef h)`, `(case v (when (some x) x) (when none 0) (else (- 1)))`;
  `is` больше не отклоняется. Файлы `examples/variants.brev` и `examples/verify.brev` теперь
  проходят дамп и BREV-парсер: покрытие корпуса **26 из 27** (было 24/27), единственный
  пропуск — `examples/macros.brev` (`item macro`). +1 unit-тест `ast_dump` на W11-формы.
- **Тесты и диффы.** `examples/tests/selfhost_parser_test.brev` — **66** кейсов (было 42,
  +24: варианты/дубли/незакрытые, контракты needs/ensures/порядок/дубли/`is`, export/undef
  и ошибки, case с конструкторами/вложенностью/литералами/`_`/`else`/ошибками/в вызове,
  конструкторные паттерны и вложенные списки); `examples/tests/selfhost_printer_test.brev` —
  **73** кейса (было 48, +25: канонический текст W11-форм, `is`, round-trip/idempotence,
  ошибки). Новые фикстуры без комментариев `fmt_variants.brev`, `fmt_case.brev`,
  `fmt_contracts.brev` (всего **12**); `tests/selfhost_fmt_diff.py` — **12/12 фикстур, 106
  строк, 2681 байт, 0 расхождений**, VM == дерево, идемпотентность и Rust-AST; на 26 файлах
  подмножества принтер совпадает с `brev fmt` в 23/26 (3 отличаются только выброшенной
  `:any`-аннотацией).
- **Масштаб/оптимизации self-parse (честно, без снятия дефолтных лимитов).**
  (1) Токенизатор копит токены чанками по **96** вместо 32 (оптимум `O(N·C + N²/C)` при
  `N≈9k`), `mode`/`cur` читаются один раз за символ (`tk_normal_dispatch`/`tk_mode_step`),
  класс имени — один `contains?` по `tk_name_all`. (2) Парсер: горячие `p_pk`/`p_pl`/`p_ka`/
  `p_la` берут токен и поле напрямую (без `p_peek → p_at → p_kind/p_lex`). (3) Бюджет
  аллокаций больше не списывает read-only `get`/`nth`/`contains?`/`len`/сравнения/`is`
  (`charges_result` в `eval.rs`; регрессия — тест
  `read_only_lookups_do_not_spend_the_allocation_budget` в `crates/brev-core/tests/semantics.rs`).
  Итог: `parser.brev` (28.1 КБ, 9179 токенов, **201** определение, **162** клаузы с `:any`)
  проходит `check` и разбирает свой исходник при **≈55.0 МиБ** min `--max-alloc` из 64 МиБ и
  **6 504 689** (VM) / **7 617 933** (дерево) шагов fuel из 10M; `printer.brev` (60
  определений) и `tokenizer.brev` (65 определений) тоже проходят `check`. Изменяемых
  структур/GC по-прежнему нет.
- **Релиз:** версия 0.27.0 (`Cargo.toml` + `Cargo.lock`), README.md/README.ru.md обновлены
  (W11, прогресс self-hosting, пруфы), `docs/SELFHOST.md` (W11-подмножество, принтер,
  покрытие 26/27, оптимизации и честные границы), `docs/SYNTAX.md` (W9–W11), `docs/SPEC.md`
  (W11), `docs/ARCHITECTURE.md` (self-hosting W8–W11), `docs/SCRIPTS.md` (S14–S15, 423 кейса);
  тест REPL больше не считает цифру версии в баннере за результат (`brev> 7`).
- **Гейты:** `cargo fmt --all`; `cargo test` → `220 core + 12 semantics + 12 embed + 3 REPL +
  3 limits + 2 pack + 2 ast = 254 passed; 0 failed`; `brev test examples/tests/*.brev` → `423
  passed, 0 failed (13 файлов)`; `python3 tests/vm_diff.py` → `21 файлов, 0 расхождений` ×3;
  `brev check examples/*.brev` — диагностики только в `broken.brev`; `brev fmt examples/*.brev
  --check` → exit 0; `python3 tests/selfhost_diff.py` → `28 файлов, 18433 токена, 0
  расхождений`; `python3 tests/selfhost_parser_diff.py` → `26 файлов, 18187 токенов, 877
  строк AST (62827 символов), 1 пропуск (item macro), 0 расхождений, VM == дерево`;
  `python3 tests/selfhost_fmt_diff.py` → `12 фикстур, 106 строк, 2681 байт, 12 побайтово, 0
  расхождений`; `brev run engine.brev render` в obeya-studio → exit 0.

## 0.26.0 (W10) — self-hosted принтер (канонический форматтер подмножества), дифф с `brev fmt`, релиз

- **Self-hosted принтер на BREV (`examples/selfhost/printer.brev`, W10).** Чистый модуль без
  `caps`: `print_program(ast)` принимает AST из `examples/selfhost/parser.brev` (tagged lists) и
  печатает канонический исходник BREV для задокументированного подмножества; `print_expr(nd)`
  печатает одно выражение; CLI `examples/selfhost/print.brev FILE` пишет исходник в stdout
  (как `brev fmt`, без лишнего перевода строки). Канонический вид согласован с Rust `brev fmt`:
  один элемент на строку, без пустых строк, минимальные скобки, восстановление инфиксных
  операторов (`or` < `and` < сравнения < `+ -` < `* / %`, унарные `-`/`not`), `if`/`then`/`else`,
  `cond` с `then`/`else`, лямбды `\(x y) body`, pipe-идиома
  `xs|filter(p)|map(f)` для `map/filter/reduce/join/split` при subject-образном последнем
  аргументе, `p:x` → `get(:x p)`, канонические числа и строки, паттерны (`[p | tail]`, `{x y}`,
  `p | q`), `record` и клаузы с `when`. **48 тестов** в
  `examples/tests/selfhost_printer_test.brev`: канонический текст, parse→print→reparse с тем же
  AST, идемпотентность `print(print(x))`, ошибки на неизвестных узлах и round-trip/idempotence
  на всех 9 фикстурах `fmt_*.brev`. Честные границы: комментарии не сохраняются (парсер их не
  хранит), аннотация `:any` теряется (её нет в AST), макросы/варианты/контракты/цитата вне
  подмножества; принтер не добавляет новых синтаксических форм/примитивов.
- **Дифф-раннер принтера против Rust `brev fmt` (`tests/selfhost_fmt_diff.py`, W10).** Созданы
  9 фикстур без комментариев `examples/selfhost/fixtures/fmt_*.brev` (basics, patterns, pipes,
  cond, lambda, records, precedence, strings, mixed). Раннер сравнивает `brev fmt FILE` и
  `brev run examples/selfhost/print.brev -- FILE` побайтово, проверяет идемпотентность,
  неизменность Rust-AST после печати и VM == дерево (`BREV_NO_VM=1`): **9/9 фикстур, 88 строк,
  2025 байт — побайтово совпало 9, 0 расхождений**. На существующем корпусе из 24 файлов
  подмножества принтер совпадает с `brev fmt` в 21 из 24; оставшиеся 3 (`parser.brev`,
  `printer.brev`, `tokenizer.brev`) отличаются **только** выброшенной аннотацией `:any`
  (вне AST) — это названная граница, не ошибка; фикстуры `:any` не используют.
- **Релиз:** версия 0.26.0 (`Cargo.toml` + `Cargo.lock`), README.md/README.ru.md обновлены
  (W10, прогресс self-hosting: токенизатор ✅ парсер ✅ принтер ✅; чекера/full-fmt/VM на BREV
  ещё нет, комментарии не сохраняются), `docs/SELFHOST.md` (принтер, дифф, честные пределы и
  дорожная карта), `docs/SYNTAX.md` (принтер/канонический subset), `docs/SPEC.md` (W10),
  `docs/ARCHITECTURE.md` (self-hosting W8–W10), `docs/SCRIPTS.md` (S15, 374 кейса).
- **Гейты:** `cargo fmt --all`; `cargo test` → `219 core + 11 семантика + 12 embed + 3 REPL +
  3 limits + 2 pack + 2 ast = 252 passed; 0 failed`; `brev test examples/tests/*.brev` → `374
  passed (13 файлов)`; `python3 tests/vm_diff.py` → `21 файлов, 0 расхождений` ×3; `brev check
  examples/*.brev` — диагностики только в `broken.brev`; `brev fmt examples/*.brev --check` →
  exit 0; `python3 tests/selfhost_diff.py` → `28 файлов, 15183 токенов, 0 расхождений`;
  `python3 tests/selfhost_parser_diff.py` → `24 файла, 14560 токенов, 730 строк AST (51247
  символов), 3 пропуска (macro/variant/contract), 0 расхождений, VM == дерево`;
  `python3 tests/selfhost_fmt_diff.py` → `9 фикстур, 88 строк, 2025 байт, 9 побайтово, 0
  расхождений`; `brev run engine.brev render` в obeya-studio → exit 0.

## 0.25.0 (W9) — self-hosted парсер подмножества, `brev ast`, фикс отката VM, релиз

- **Self-hosted парсер на BREV (`examples/selfhost/parser.brev`, W9).** Чистый модуль без
  `caps`: `parse_tokens(toks)` принимает поток лексем `examples/selfhost/tokenizer.brev` и
  строит AST из tagged lists, `ast_program_text(ast)` печатает канонический s-expr; CLI
  `examples/selfhost/parse.brev` читает файл и печатает AST. Задокументированное подмножество:
  литералы `int`/`float`/`str`/`true`/`false`/`nil`/`:key` (числа канонизируются, строки
  `\\\" \\\\ \\n \\t \\r`), имена, `p:x` → `(get :x p)`, вызовы (опциональное
  закрытие по арности на `.`/`when`/`then`/`else`), унарные `-`/`not`, приоритеты
  `|` конвейер < `or` < `and` < сравнения (`= < <= > >=`) < `+ -` < `* / %`, группы,
  `if`/`then`/`else`, `cond`, лямбды, клаузы `f(pat...) = body [when guard]`, привязки,
  верхнеуровневые вызовы (`caps`/`load`), `record`, паттерны (имена, `_`, литералы,
  `[p ...]`, `[p ... | tail]`, `{x y}`, `p | q`, аннотация `:any` принимается и
  игнорируется). **Не разбираются**: макрос/квазицитата/цитата, `variant`/`case` и
  конструкторные паттерны, `contract`/`is`, `export`/`undef`, placeholder `_` в выражении,
  variadic-головы, стадия конвейера не-имя. **42 кейса** в
  `examples/tests/selfhost_parser_test.brev` (успешные AST + ловимые ошибки через `attempt`).
- **Rust-эталон `brev ast FILE` + дифф-раннер (`parse::ast_dump`, W9).** Новая команда
  печатает тот же канонический s-expr для подмножества; файл вне подмножества отклоняется
  `E-AST: FILE: outside AST subset: <причина>` (exit 1; нет аргумента — exit 2). Раннер
  `tests/selfhost_parser_diff.py` сравнивает `brev ast` с BREV-парсером на selfhost-исходниках,
  всех `examples/*.brev` и `examples/lib/*.brev`, плюс проверяет VM == дерево
  (`BREV_NO_VM=1`) для BREV-парсера: **22 файла, 12200 токенов, 609 строк AST (42504
  символа), 0 расхождений**, 3 пропуска с причиной (`item macro` ×1, `item variant` ×1,
  `item contract` ×1); `parser.brev` разбирает собственный исходник. +1 unit-тест `ast_dump`,
  +2 CLI-теста `crates/brev-cli/tests/ast.rs`.
- **Ноль новых синтаксических форм / без mutable-буферов (честно).** Примитивы/синтаксис не
  добавлялись: масштаб парсера достигнут передачей `toks` и целочисленной позиции явными
  параметрами вместо `get("toks" st)` (встроенный `get` списывал в бюджет аллокаций размер
  всего списка токенов на каждый peek — `E-LIMIT` на тысячах токенов) и `reduce`-драйвером
  верхнего уровня по индексам токенов (глубина рекурсии не растёт с числом клауз). Цена:
  `parser.brev` (161 определение) проходит `check` с 57 `:any`-клаузами (строгая линза пока не
  типизирует рекурсивный гетерогенный AST) и разбирает свой исходник (20.4 КБ) при дефолтном
  бюджете 64 МиБ с запасом ~0.65 МиБ (минимум `--max-alloc` 63.46 МиБ); для больших файлов
  нужны mutable-структуры/GC. Детали — `docs/SELFHOST.md`.
- **Фикс байткод-VM: экспоненциальный откат на runtime-ошибках (W9).** Откат
  байткод→дерево (задуман для макросов/имён позже) срабатывал на `ErrKind::Runtime` на каждом
  уровне вложенного вызова, поэтому настоящая `error(...)` на глубине 20 давала
  `E-FUEL`/`E-LIMIT` вместо `E-RUNTIME` (найдено на ошибках BREV-парсера). Теперь откат только
  на `ErrKind::Unbound` и под флагом `Vm.in_fallback` (вложенные вызовы во время отката идут
  деревом без повторного отката); регрессионный тест
  `nested_runtime_error_is_not_retried_exponentially`.
- **Релиз:** версия 0.25.0 (`Cargo.toml` + `Cargo.lock`), README.md/README.ru.md обновлены
  (команда `brev ast`, W9, честный статус self-hosting: токенизатор+парсер подмножества есть,
  чекера/fmt/VM нет), `docs/SELFHOST.md` переписан (подмножество, что не парсится, покрытие,
  бюджет 63.46/64 МиБ, 57 `:any`), `docs/SYNTAX.md` (`brev ast`/подмножество),
  `docs/SPEC.md` (W9), `docs/ARCHITECTURE.md` (`ast_dump`, self-hosting, фикс VM),
  `docs/SCRIPTS.md` (S14, 326 кейсов).
- **Гейты:** `cargo fmt --all`; `cargo test` → `219 core + 11 семантика + 12 embed + 3 REPL +
  3 limits + 2 pack + 2 ast = 252 passed; 0 failed`; `brev test examples/tests/*.brev` → `326
  passed (12 файлов)`; `python3 tests/vm_diff.py` → `21 файлов, 0 расхождений` ×3; `python3
  tests/selfhost_diff.py` → `24 файлов, 6133 токенов, 0 расхождений`; `python3
  tests/selfhost_parser_diff.py` → `22 файлов, 12200 токенов, 609 строк AST, 0 расхождений,
  3 пропуска (macro/variant/contract), VM == дерево`; `brev check examples/*.brev` —
  диагностики только в `broken.brev` (exit 3); `brev check examples/selfhost/parser.brev` →
  `ok (161 определение)`; `brev fmt examples/*.brev --check` → exit 0; `brev run engine.brev
  render` в obeya-studio → exit 0.

## 0.24.0 (W8) — строгий `brev pack`, self-hosting токенизатор, релиз

- **`brev pack ENTRY.brev -o OUT.brev` (W8).** Строгий бандлер модулей в один файл: рекурсивно
  встраивает верхнеуровневые литеральные `load("…")` в стабильном DFS-порядке, дедуплицирует
  повторные загрузки по каноническому пути; на выходе канонический исходник без единого `load(`,
  который исполняется так же, как исходный набор файлов. Диагностики под **`E-PACK`** (exit 1):
  цикл с цепочкой (`cycle in load(): a.brev -> b.brev -> a.brev`), отсутствующий модуль
  (`cannot load module`), верхнеуровневый `load(...)` без строкового литерала (включая `load()`)
  и отсутствие `<ENTRY.brev>` (exit 2). `brev build` оставлен как мягкая команда совместимости
  (циклы режутся молча). Это **не** менеджер пакетов: манифеста, реестра, версий и разрешения
  зависимостей нет; вычисляемые пути (`load(expr)`) остаются рантаймовыми и `pack` их отклоняет.
  Ядро — `parse::pack` (+ 4 unit-теста) и CLI `cmd_pack`; 2 интеграционных теста
  `crates/brev-cli/tests/pack.rs`: multi-module сборка (общий модуль инлайнится один раз),
  удаление всех модулей и побайтовое сравнение stdout распакованной и собранной программ на
  VM и `BREV_NO_VM=1`, плюс ошибки цикла/модуля/`load()`/без аргумента.
- **`brev tokens --lex FILE` (W8).** Новая ветка существующей команды печатает поток лексем
  Rust-лексера в JSON (`{"file":…,"tokens":[{kind,lexeme,line[,value]}]}`) — эталон для
  дифференциального теста самодельного токенизатора; `parse::lex_json` + unit-тест.
- **Self-hosting эксперимент в `examples/selfhost/` (W8).** Токенизатор BREV, написанный на
  BREV: `tokenizer.brev` (чистый модуль без caps, 63 определения, `tokenize(src)` /
  `tokenize_json(src)`) и CLI `tokenize.brev`. Покрыто: числа (int/float), строки с
  экранированием `\n \t \r \0 \\ \"` и многострочные (строка закрывающей кавычки — как в
  Rust-лексере), ключевые слова, операторы/пунктуация, комментарии (пропускаются, счёт строк),
  записи `{x y}`, конвейер `|`, атрибуты `:fs`/`p:x`, макросы (`` ` ``/`,`), `...`, `\(`,
  ошибки-токены. **24 кейса** в `examples/tests/selfhost_tokenizer_test.brev`; фикстура
  `examples/selfhost/fixtures/syntax.brev`; раннер `tests/selfhost_diff.py` сравнивает с
  `brev tokens --lex` на 24 файлах (все `examples/*.brev`, `examples/lib/*.brev`, оба
  selfhost-файла и фикстура): **6133 токена, 0 расхождений**. Честные пределы —
  `docs/SELFHOST.md`: только лексер (не парсер/чекер/VM), ASCII-имена, нет изменяемых
  коллекций (наивный список токенов ловил `E-LIMIT` на ~2400 токенах → чанкинг по 32),
  ошибки лексера — токен `error` против `Err` у Rust, нет пакетов/манифеста. Токенизатор
  проходит `brev check` без диагностик; оба прогона (`brev run` / `BREV_NO_VM=1`) совпадают,
  `tokenizer.brev` (2518 токенов) токенизируется ~0.26 с.
- **Релиз:** версия 0.24.0 (`Cargo.toml` + `Cargo.lock`), README.md/README.ru.md обновлены
  (команды `pack`/`tokens --lex`, W8, proof-строки, честные пределы: `pack` — не пакетный
  менеджер, selfhost — только токенизатор, нет изменяемых коллекций), `docs/SELFHOST.md`
  (новый), `docs/SYNTAX.md` (строгий `pack` и его границы), `docs/SCRIPTS.md` (раздел S13,
  284 кейса), `docs/ARCHITECTURE.md` (роль `parse` в сборке/`lex_json`), `docs/SPEC.md`
  (M4 + W8).
- **Гейты:** `cargo fmt --all`; `cargo test` → `217 core + 11 семантика + 12 embed + 3 REPL +
  3 limits + 2 pack = 248 passed; 0 failed`; `brev test examples/tests/*.brev` → `284 passed
  (11 файлов)`; `python3 tests/vm_diff.py` → `21 файлов, 0 расхождений` ×3; `python3
  tests/selfhost_diff.py` → `24 файлов, 6133 токенов, 0 расхождений`; `brev check
  examples/*.brev` — диагностики только в `broken.brev` (`E-UNBOUND` + `E-EFFECT`, exit 3);
  `brev fmt examples/*.brev --check` → exit 0; `brev pack examples/modules_demo.brev` →
  `packed …: 11 line(s), no load(...) left`, stdout исходника и сборки совпадает;
  `brev run engine.brev render` в obeya-studio → exit 0.

## 0.23.0 (W7) — бюджет памяти, eikon-скрипты, позиция по конкурентности

- **Бюджет аллокаций `--max-alloc` (W7).** `--fuel` ограничивал шаги, но не кучу; теперь у
  `Vm` есть детерминированный бюджет `max_alloc`/`alloc_used` (по умолчанию **64 МиБ**;
  `0` — без лимита; источники: флаг `--max-alloc N`, env `BREV_MAX_ALLOC`, поле
  `BrevCtx.max_alloc` в `brev_eval_ctx`, а также `--max-alloc` у `brev test`). Встроенные
  функции, списки, записи и строки списывают байты значений; для известных размеров
  (`+`, `repeat`, `range`, `push`, `cons`, `concat`, `map`/`filter`, `sort`) проверка идёт
  **до** аллокации, поэтому `grow(s) = grow(s + s)` и `repeat("x" 100000000)` падают
  чисто. Превышение — новый код **`E-LIMIT`** (`memory budget exceeded: … > cap … bytes`),
  он **не** ловится `attempt`/`try`. Дерево и байткод-VM списывают одинаково (общая
  обёртка встроенных + `MakeList`/конструктор записи в байткоде); `brev test` и REPL
  сбрасывают бюджет на кейс/ввод. Честная граница: это накопительный поверхностный бюджет
  аллокационного трафика, а не живая куча и не GC — циклы `Rc` по-прежнему не собираются.
- **5 eikon-скриптов на существующих хуках `brev_eval_ctx` (W7).** `examples/scripts/`:
  `eikon_init.brev` (init.conf → проверка ключей/монтирований/сервисов и план загрузки),
  `fstab_gen.brev` (манифест → канонический fstab с pass 0/1/2, дубликаты/ошибки),
  `generations.brev` (поколения ФС: файлы/байты/current/latest через `ls`/`glob`/`size`),
  `proc_view.brev` (ps-подобный обзор `/proc`: pid/name/state/ppid/rss, топ по памяти),
  `net_conf.brev` (разбор/валидация IPv4/CIDR/маршрутов и канонический формат). Только
  `caps(:fs :env)` и существующие хуки `fs_read/fs_ls/fs_stat/fs_canonicalize` — новых
  хост-хуков нет. Фикстуры в `examples/scripts/fixtures/eikon/`, **79 кейсов** в
  `examples/tests/eikon_scripts_test.brev` (итого 260 кейсов в 10 файлах); каждый скрипт
  даёт одинаковый вывод с `BREV_NO_VM=1`; `brev_eval_ctx` с виртуальной ФС исполняет
  `eikon_init.brev` через C ABI (Rust-тест в `brev-embed` + строка `max_alloc` в
  `examples/embed.c`), `docs/SCRIPTS.md` дополнен разделами S8–S12.
- **Конкурентность — названная позиция (W7).** Язык однопоточный: потоков, каналов,
  async-задач и акторов нет, `Vm` не `Send`/`Sync`. Конкурентность даёт хост: eikon
  запускает несколько изолированных `brev_eval_ctx` (свежий VM/среда/caps/бюджеты) в своих
  потоках. Записано в README (EN/RU) и `docs/ARCHITECTURE.md`; в язык ничего не добавлено.
- **Пакеты/self-hosting — сознательно не в W7.** Манифеста и менеджера пакетов нет:
  синтаксис без спеки не выдумывался; остаётся в W8.
- **Релиз:** версия 0.23.0 (`Cargo.toml` + `Cargo.lock`), README.md/README.ru.md обновлены
  (W7, честные пределы: бюджет аллокаций вместо «нет лимита памяти», однопоточность и
  конкурентность через хост, 12 скриптов, нет пакетов), `docs/SCRIPTS.md` (12 скриптов,
  80+79 кейсов), `docs/ARCHITECTURE.md` (память/бюджет, конкурентность), `docs/SPEC.md`.
- **Гейты:** `cargo test` → `212 core + 11 семантика + 12 embed + 3 REPL + 3 limits =
  241 passed; 0 failed`; `brev test examples/tests/*.brev` → `260 passed (10 файлов)`;
  `python3 tests/vm_diff.py` → `21 файлов, 0 расхождений` ×3; `brev check examples/*.brev`
  — диагностики только в `broken.brev` (`E-UNBOUND` + `E-EFFECT`, exit 3);
  `brev fmt examples/*.brev --check` → exit 0; C-пример (`cc … -lbrev`) печатает
  `brev version: 0.23.0` и `E-LIMIT` для `max_alloc`.

## 0.22.0 (W1–W6 закрыты) — полировка и релиз

Версия догоняет волны W1–W5 (они вышли без отдельной записи в CHANGELOG) и добавляет W6:

- **REPL переживает плохой ввод (W6).** Ошибка разбора, статики, типов или исполнения
  печатается диагностикой (`E-*` + `[check …] repl — …`), образ сохраняет все прежние
  определения, бюджет fuel восстанавливается, приглашение возвращается. Ввод, накопленный
  к EOF, теперь исполняется, а не выбрасывается молча. 3 интеграционных теста гоняют
  настоящий бинарь через pipe: `1 / 0.`, `bad = ).`, `z = upper(42).`, `undef f.` — сессия
  жива.
- **`export f g.` и `undef f g.` (W6).** Новые верхнеуровневые формы: парсер, `fmt`
  (идемпотентно), `check`, VM/дерево, LSP. `export` объявляет публичный интерфейс модуля:
  чекер и LSP видят из `load()` только экспортированные имена, `check` ловит
  `E-EXPORT` для несуществующего имени; без `export` поведение прежнее. `undef` удаляет
  имя из живого образа (env, макросы, записи, варианты, контракты, сброс кешей вызовов) —
  следующий вызов снова `E-UNBOUND`, повторное определение работает. Названа граница:
  рантайм-образ плоский, поэтому `export` — статический контракт, а `load()` по-прежнему
  определяет все имена.
- **LSP поверх W4/W5 (W6).** `didOpen`/`didChange` публикуют `W-PARTIAL`, `W-TERM`,
  `E-CONTRACT`, `W-CONTRACT-UNPROVEN` (флаги `--totality`/`--contracts` в редакторе
  включены) и разрешают `load()` относительно файла документа; hover по своей функции
  показывает профиль эффектов (эффекты, `exn`, `total`, `div`, контракт).
- **W5:** `brev_eval_ctx` с vtable-хуками всех эффектов (C ABI, `NULL`-хук → `E-CAP`,
  гейт caps до хука, VM и дерево делят один хук), `:net` (TCP-клиент + `http_get`),
  `examples/lib` (str/list/map/math/test/fmt) и 7 реальных скриптов (`examples/scripts`),
  80 сценарных кейсов; `docs/SCRIPTS.md`.
- **W4:** профили эффектов в `check --json`; `W-PARTIAL` (DBM-решатель охран + свидетель),
  `W-TERM` (size-change графы), контракты `needs`/`ensures` (`E-CONTRACT`,
  `--contracts`, `--assert`), флаги `--totality`; детерминированный дифтест 21/21.
- **W3:** строгая типизация по умолчанию (`E-TYPE`, `E-DYN` как долг, `:any`-хатч),
  структурные записи с row-переменной, варианты `variant` + `case` с полнотой,
  let-полиморфизм инстанциацией на вызове.
- **W2:** паттерны в головах клауз (`[x|rest]`, `{x y}`, литералы, `|`, `_`), дерево
  решений Маранже, `E-PAT`/`W-UNREACH`/`W-NOMATCH`/`W-GUARDFALL`/`W-DUPGUARD`.
- **W1:** `brev test` (тест-фреймворк в языке, `--json`, свежий VM на кейс); фиксы
  `check`/`load`, `fmt --check`; perf P2: inline-кеш вызовов, суперинструкции,
  `2.28×` на пайплайне и `1.57×` на `fib` против дерева.
- **231 тест** (212 core + 6 семантика + 10 embed + 3 REPL), все зелёные; `brev test
  examples/tests/*.brev` → 181 passed; дифтест VM `21 файлов, 0 расхождений` ×3;
  `brev check examples/*.brev` — диагностики только в `broken.brev`; `fmt --check` →
  exit 0 на всех примерах.
- Честные границы обновлены (README/README.ru): нет GC и лимита памяти, нет потоков,
  плоское пространство имён (экспорт только статический), нет пакетов и большой
  стандартной библиотеки, верификация частичная (без SMT), сеть — минимальный клиент.

## 0.20.0 (M5 закрыт) — сетевой live-образ

- `brev serve [--port N] [--host H] [--once]`: HTTP/1.1 без зависимостей — форма на `GET /`
  и `POST /run` (сырое тело-программа или `src=…` из формы) → `{"ok":true,"value":"5050"}`.
- **Эффекты в сервере запрещены**: программа с `caps(:fs|:proc|:env)` отклоняется до исполнения
  (`{"ok":false,"error":"в сервере эффекты запрещены: объявлено :fs"}`). Это главное правило
  безопасности, и оно покрыто тестами для `:fs` и `:proc`.
- Слушает `127.0.0.1` по умолчанию, одно соединение на запрос, состояние между запросами не
  хранится (это не `watch`, а запрос-ответ) — граница названа в README.
- Проверено живым `curl`: `GET /` → 200 (631 байт), чистая программа → 5050, `caps(:fs)` → отказ,
  форма `src=…` → 42.
- 118 тестов (было 112: +6 на сервер). M5 закрыт.

## 0.19.0 (M4 + M5) — embedding ABI и hover, без внешних зависимостей

- **`crates/brev-embed` → `libbrev.so` / `libbrev.a`**: C ABI без единой зависимости —
  `brev_version()`, `brev_eval(source) -> JSON`, `brev_free(ptr)`. Ошибки (разбор, исполнение,
  NULL-источник) возвращаются значениями `{"ok":false,…}`, а не паникой.
- Проверено **из настоящего C**: `examples/embed.c` собирается `cc … -lbrev` и печатает
  `{"ok":true,"value":"5050"}`, записи через ABI (`7`), ошибку разбора и ошибку глубины.
  Этот шаг теперь гоняется в CI на Linux.
- `textDocument/hover` в LSP: сигнатура своей функции с числом клауз, объявление записи,
  арность встроенной функции; неизвестное имя — `null`.
- AOT через cranelift **сознательно не взят**: он требует крупной внешней зависимости, а проект
  держит ноль зависимостей (2 записи в `Cargo.lock` — сам крейт и CLI). Решение записано в README.
- 112 тестов (было 111: +4 ABI, +1 hover). CI: ubuntu, windows, дифтест VM, сборка и запуск
  C-примера.

## 0.18.0 (M5 + M2b) — форматирование, переходы по `load`, let-полиморфизм

- `textDocument/formatting`: канонический текст `brev fmt` одной правкой; файл, который не
  разбирается, не трогается (правок нет — честнее, чем испортить текст). `capabilities` объявляют
  `documentFormattingProvider`.
- Переход к определению идёт по `load("…")`: имя, которого нет в открытом документе, ищется в
  подключённых модулях — `double` из `main.brev` находится в `lib.brev` (проверено сессией и тестом).
- **Let-полиморфизм** в выводе типов: сигнатуры инстанцируются на каждом вызове, поэтому
  `id(x) = x` годится и для числа, и для строки, а `f(x) = x + 1. f("a").` по-прежнему даёт
  `E-TYPE`. Для этого пришлось сделать два прохода (первый — только тела клауз, без вызовов
  верхнего уровня, иначе сигнатура «загрязняется» первым же вызовом) и вычислить свободные
  переменные между ними.
- `nil` совместим с любым типом: `cond b = 0 then nil else a / b` — нормальная идиома, а не ошибка.
- 111 тестов (было 106: +2 форматирование/`load`, +3 полиморфизм и `nil`). По-прежнему 0 ложных
  срабатываний на всех 15 реальных файлах.

## 0.17.0 (M5) — автодополнение и переходы в LSP

- `textDocument/completion`: встроенные функции, ключевые слова и всё, что объявлено в
  документе — функции, привязки, записи, макросы (106 имён на примере). Сервер хранит
  открытые документы, поэтому подсказки обновляются после `didChange`.
- `textDocument/definition`: имя функции ведёт к её первой клаузе; поле `p:x` — к объявлению
  `record`, где это поле объявлено; неизвестное имя возвращает `null` (а не неверную позицию).
- `capabilities` теперь объявляют `completionProvider` (триггеры `(` и `:`) и `definitionProvider`.
- Проверено скриптовой сессией через stdio: `fact` → строка 1, `p:x` → строка 0, мусор → `null`.
- 106 тестов (было 102: +4 на автодополнение и переходы). Границы: переходы работают внутри
  открытого документа и не идут по `load(…)` в другой файл; форматирования по запросу нет.

## 0.16.0 (M2b) — записи и вывод типов

- `record Point(x y).` + конструктор `Point(3 4)` + доступ `p:x` (десугарится в `get :x p`,
  поэтому работает в выражениях). Арность конструктора проверяется.
- `check --types` переписан на **унификацию с переменными** (`infer.rs`): параметры клауз
  получают типы-переменные, вызовы унифицируют аргументы с сигнатурой, ветви `cond` и `if`
  обязаны сходиться по типу. Ловит ошибки через границы клауз:
  `f(x) = x + 1. f("a").` → `E-TYPE аргумент f: число против строка`.
- **Ноль ложных срабатываний**: прогон по всем 15 примерам и по `health.brev` — чисто
  (по дороге поймано и исправлено: `unify(Num, Num)`, порядок аргументов `map`/`filter`
  — список последним, `reduce` отдаёт элемент, а не список).
- VM выучила конструкторы записей внутри функций (это ломалось: дерево знало `Point(...)` в
  теле функции, а байткод — нет); вызовы макросов из тела не компилируются, а на пути
  исполнения есть безопасный откат на дерево. Дифтест расширен записями и макросами.
- 102 теста (было 96: +3 инференс, +2 записи, +1 дифтест-кейсы).

## 0.15.0 (M2b) — байткод-VM

- Тела клауз компилируются в плоский байткод и исполняются стековой машиной
  (`crates/brev-core/src/bytecode.rs`): константы, параметры, `if`, `cond`, `and`/`or`
  с коротким замыканием, вызовы функций и встроенных по индексу, списки.
- Всё, что требует интерпретатора (лямбды, `caps`, `try`, `quote`, макросы), остаётся на дереве:
  на клаузу решается отдельно, откат безопасен.
- Семантика не дублируется: `Builtin` вызывает ту же реализацию, что интерпретатор, поэтому
  расхождения невозможны по построению. `tests/vm_diff.py` прогоняет все 14 примеров с VM и без —
  0 расхождений; то же проверяет Rust-тест `vm_and_tree_agree_on_representative_programs`.
- Парный замер (5 раундов, медиана): `sum_to(200000)` 259 мс против 392 мс (**1.51×**),
  `fib(22)` 17.7 против 22.0 мс (**1.24×**), пайплайн 200k 1.00× (упирается во встроенные),
  микропрограммы — паритет (доминирует старт процесса).
- Флаги `--no-vm` и `BREV_NO_VM=1` для сравнения путей.
- CI на Linux гоняет дифтест VM отдельным шагом.
- 96 тестов (было 92: +3 байткод, +1 дифтест).

## 0.14.1 — версия в бинаре и в LSP

- `Cargo.toml` поднят до 0.14.1: бинарь рапортовал `0.3.1`, пока релизы шли 0.10–0.14 —
  расхождение, которое видел пользователь в `brev --help`.
- `brev lsp` отдаёт версию из манифеста (`env!("CARGO_PKG_VERSION")`), а не литералом,
  поэтому она больше не разъедется.

## 0.14.0 (M4, первый срез) — сборка в один файл

- `brev build <file> [-o out]`: все верхнеуровневые `load("…")` встраиваются в один файл.
  Путь ищется как в рантайме — сначала относительно текущего каталога, затем относительно
  файла с `load`; циклы режутся по каноническому пути.
- Эффект `:fs` для загрузки модулей исчезает вместе с ними: собранной программе `caps(:fs)`
  для `load` уже не нужен.
- Проверено: `examples/modules_demo.brev` → 11 строк, ни одного `load(`, вывод побайтово
  совпадает с исходным запуском; отдельно проверены вложенные модули, цикл A→B→A и
  отсутствующий модуль (ошибка называет путь).
- `-o` — псевдоним `--out`.
- 92 теста (было 89: +3 на сборку). Границы: это бандлинг, а не AOT — на выходе исходник BREV.

## 0.13.0 (M5, первый срез) — LSP

- `brev lsp` — language server на stdio, JSON-RPC 2.0 с рамкой `Content-Length`, без зависимостей.
  Методы: `initialize`, `initialized`, `textDocument/didOpen`, `didChange`, `didClose`,
  завершение работы по протоколу и `exit`; неизвестный метод — `-32601`, битый JSON — `-32700`.
- Диагностика в редакторе: `E-READ` (разбор), `E-UNBOUND`/`E-EFFECT`/`E-ARITY` (статика),
  `E-TYPE` (локальные типы) — со строкой и кодом.
- Проверено настоящей сессией через stdio: битый файл → 2 × `E-TYPE` на строках 0 и 1,
  чистый файл → `"diagnostics":[]`, код выхода 0.
- `editors/README.md` — готовые конфиги Neovim (0.10+) и VS Code.
- 89 тестов (было 83: +6 на LSP). Границы: только диагностика — без автодополнения,
  переходов, hover и форматирования по запросу.

## 0.12.0 (M2b, первый срез) — локальные типы

- `brev check --types`: находит очевидные несоответствия там, где тип виден по построению —
  `"текст" + 5`, `upper(42)`, `len(3)`, `map(1 …)`, `"x" - 1`, `if 5 then …` → `E-TYPE`
  с внятным сообщением («требуется строка, а выражение имеет тип число»).
- Неизвестный тип — `Any` и молчание: **ложных срабатываний нет** (проверено на всех 15
  примерах репозитория и на `health.brev` из tools). Это не HM: нет аннотаций, вывода
  между функциями и типовых переменных — граница названа в README и SPEC.
- `get(ключ словарь)` учтён по правилу конвейера (словарь последним) — первая версия
  ругалась на все `get` в реальных скриптах, поймано прогоном по examples.
- 83 теста (было 80: +3 на типы).

## 0.11.0 (M3 закрыт) — макросы

- `macro имя(параметры…) = `шаблон.` — свои управляющие формы: `unless`, `my_or`, `twice`
  в `examples/macros.brev` работают как настоящие control forms.
- Квазицитата: обратная кавычка, `,имя` — подстановка **формы** аргумента. Невыбранная
  ветка не вычисляется: `unless(true undefined_fn())` → `nil` (доказано тестом).
- Запятая вне шаблона осталась шумом (`f(a, b)` = `f(a b)`), внутри шаблона — подстановка.
- `check` знает макросы (нет ложного «unknown function»), `fmt` печатает шаблон в скобочной
  форме и читается обратно (идемпотентно).
- **Не гигиенические**: имя из шаблона разрешается в области вызова; `gensym` и вложенной
  квазицитаты нет — написано в README, SPEC (K8) и SYNTAX.
- 80 тестов (было 74: +4 парсер макросов, +3 вычисление/ленивость/арность).

## 0.10.0 — документация догнала код, релиз

- README (EN/RU) переписан по фактам: 74 теста, regex/модули/`cond`/`install`,
  настоящие замеры этой машины (Linux 7.0.0, Ryzen 7 7840HS, rustc 1.99.0),
  новый раздел **Limits/Пределы** с измеренным потолком рекурсии.
- Убраны ложные утверждения прежней версии: «нет модулей/regex/dict», «56 тестов»,
  «300 000 рекурсивных вызовов за 0.228 с» (без `--stack-mb` это stack overflow —
  теперь потолок 15 360 и чистый `E-DEPTH`, а 300 000 идут при `--stack-mb 1024`),
  «образ печатает ту же строку» (dump переносит определения и привязки, не `println`).
- `--stack-mb N` — размер стека интерпретатора; потолок глубины = 480 кадров на МБ.
- `E-DEPTH` объясняет, что именно упёрлось: `--max-depth` или стековый потолок.
- 74 теста, CI зелёный на ubuntu-latest и windows-latest.

## 0.9.1 (фикс путей под Windows)

- CI на `windows-latest` падал трижды (glob 0 файлов, `dirname` возвращал путь
  целиком, `load` с путём ломался на escape) — причина одна: BREV не нормализовал
  разделители. Теперь **канон — прямой слэш**: `glob`, `dirname`, `basename`,
  `path_join` принимают и `\`, и `/`, а возвращают `/`.
- 2 регрессионных теста именно на Windows-стиль входа (`src\\*.rs`,
  `crates\\brev-core\\src`), чтобы поломка не вернулась.
- 73 теста зелёные.

## 0.9.0 (M3, cond)

- `cond c1 then v1 c2 then v2 … else fallback` — цепочка ленивых веток:
  оценивается только выбранная, невыбранные не вычисляются вовсе
  (`cond false then undefined_fn() else 42` → `42`).
- `else` необязателен: без совпадений значение `nil`, а не ошибка.
- `check` знает `cond` как спецформу (нет ложного «define it first»),
  `fmt` печатает его обратно с `then`/`else` — канонический вид идемпотентен.
- 71 тест; `examples/cond.brev` — оценки, знак числа, безопасное деление.

## 0.8.0 (M3, повседневные примитивы)

- 13 функций, которых не хватало любому скрипту: `min`, `max`, `abs`, `round`,
  `floor`, `ceil`, `sort` (числа и строки), `contains?`, `starts?`, `ends?`,
  `slice` (строки и списки), `repeat`, `index_of`.
- Всё чистое, значение последним — годится для конвейера: `xs|sort()`,
  `text|contains?("err")`.
- 69 тестов; библиотека `examples/lib/stats.brev` теперь строится на `sort/min/max`.

## 0.7.0 (M3, скриптовый запуск)

- `brev install [--dir D]`: копирует бинарь в `~/.local/bin` (или указанный каталог),
  ставит права 755 и подсказывает PATH. После этого работает shebang:
  `#!/usr/bin/env -S brev run` и запуск `./script.brev`.
- `examples/shebang.brev` — исполняемый пример (chmod +x, запускается напрямую).
- Проверено на живой машине: `brev install` → `which brev` → `./examples/shebang.brev`
  печатает результат, код выхода 0.

## 0.6.0 (M3, модули и format)

- `load("path")` под `caps(:fs)`: другой .brev исполняется в текущем образе —
  функции и данные появляются в скрипте. Повторный `load` бесшумен, а список
  загруженных путей в `Vm` не даёт зациклиться на цикле A→B→A.
- `format("{} + {} = {}" 2 3 5)` — подстановка по порядку, строки без кавычек;
  лишние `{}` остаются как есть (не молчаливая потеря аргументов).
- `examples/lib/stats.brev` + `examples/modules_demo.brev`: библиотека функций
  подключается одним `load`, скрипт считает сумму и среднее.
- 67 тестов зелёные.

## 0.5.0 (M3, regex) — текстовый клей

- Свой regex-матчер без зависимостей (`crates/brev-core/src/rx.rs`, 5 тестов):
  `.`, `*`, `+`, `?`, классы `[a-z]`/`[^...]`, `\d \w \s` и отрицания, `^`/`$`
  в **построчном** режиме (как grep).
- Примитивы: `matches?`, `find`, `find_all`, `replace` — все чистые, шаблон первым,
  текст последним (правило конвейера).
- Ошибка шаблона — значение: `attempt(\(\) find("[" t))` ловит её как `E-RUNTIME`
  с человеческим сообщением, а не падает.
- `examples/regex_report.brev` — разбор `/proc/meminfo`: 51 строка по шаблону,
  MemTotal → ГБ, две замены, валидация формата.
- Явно не поддержано (граница в SPEC §7): альтернация, группы, ленивые квантификаторы.

## 0.4.0 (M2c) — файловая система для bash-ниши

- 11 новых примитивов под `caps(:fs)`: `ls`, `glob` (`*`, `?`, `**`), `exists?`,
  `is_dir?`, `is_file?`, `mkdir`, `size`, `basename`, `dirname`, `path_join`, `ext`.
- `glob` — свой матчер без зависимостей: сегментный обход, `**` рекурсивно,
  результат отсортирован и дедуплицирован (детерминизм сохраняется).
- `examples/fs_audit.brev` — рабочий скрипт вместо bash: обход дерева, размеры,
  фильтр, отчёт. Проверка: 60 тестов зелёные.

## 0.3.1 — 2026-12-01

- **Fixed**: `brev run app.brev | head` panicked with `failed printing to stdout` when the reader
  closed the pipe. The print builtins now ignore write errors, and the CLI turns a broken-pipe panic
  into a quiet exit 0 — the behaviour every shell tool has. Found while verifying the published 0.3.0
  asset, not in a test: the test suite never closes stdout early.

## 0.3.0 — 2026-12-01 (M2a: glue)

The slice that makes BREV usable as a script instead of only as a language demo.

### Language

- **Dictionaries**: `dict(k v ...)`, `get`, `set`, `has`, `del`, `keys`, `vals`, `len`. Values, not
  references: `set` returns a new dict. Insertion order is preserved, so iteration is deterministic.
- **JSON without dependencies**: `json_parse`, `json_print` — objects become dicts, key order kept,
  duplicate keys collapse (last wins), depth limit 128, surrogate pairs handled.
- **Failures as values**: `attempt(f)` → `{ok: v}` or `{error, code}`; `try(f handler)`. Capability
  denials (`E-CAP`) and budgets (`E-FUEL`, `E-DEPTH`) are **not** catchable — a handler cannot
  escape the sandbox.
- **Processes**: `exec(prog args...)` → `{code, out, err}` under the new `:proc` capability.
- **String `+`**: `"a" + "b"` concatenates; mixed types stay an error.

### Fixed

- Pipe stages whose result is a lambda were appended as an extra argument instead of applied;
  `xs|\(m) f(m)` now applies the lambda to the piped value.

### Proof

- 56 tests; `examples/glue.brev` runs end to end (JSON → dict → counter → `exec` → `attempt`),
  0.180 s release; 200 000-element pipeline 0.275 s; 300 000 calls 0.228 s; 704 000-byte binary.

## 0.2.0 — 2026-12-01 (M1)

Tooling that makes the image and the source interchangeable.

### Language

- **Lambdas without braces**: `\(x y) x + y` — a general N-ary lambda next to the `_` placeholder.
- **Quoted data is readable**: `'…` now reads *data* (literals, symbols, operator tokens, lists), so
  `'(a b)` and `'fact(21)` come back as lists and `eval` can run them.

### Tooling

- `brev fmt [--write|--check]`: canonical form — one clause per line, minimal parentheses, infix
  restored, pipes expanded. Idempotent and re-readable; `--check` exits 3 on a non-canonical file.
- `brev dump [--out img]`: live image back to source, bindings sorted, runtime lists printed as quoted
  data. Loading the dump reproduces the same output; closures over local scopes are reported as
  skipped instead of being dumped wrong.
- `brev check --fix`: adds the missing `caps(...)` declaration after the module header, then re-checks.

### Renamed

The project is now **BREV** (Latin *brevis* — short, Scandinavian *brev* — letter). Crates
`brev-core` / `brev-cli`, binary `brev`, extension `.brev`.

### Tests

44 unit tests, including fmt idempotency, argument parenthesisation, quote/lambda round-trips and a
dump → parse → load → dump equality check.

## 0.1.0 — 2026-12-01 (M0)

First working milestone. Not a language for production; a language whose core loop is measurable.

### Language

- **Clause syntax**: `name(params) = expr` with an optional `when` guard, terminated by `.` —
  the only required closing symbol. Indentation and line breaks are insignificant.
- **Arity-driven argument lists**: `area(2 3) + area(4 5)` needs no closing paren; `)` is optional
  and required only when the callee's arity is not statically known.
- **Greedy arguments**: `f(a + 1 b)` is two arguments, so `fact(n - 1)` needs no extra parentheses.
- **Guards instead of `if/else` ladders**: several clauses of one name are tried top-down.
- **Pipes** `|` with value-last semantics; **`_` placeholder** turns a stage argument into a 1-arg lambda.
- **Operator functions**: `add sub mul div mod eq lt gt le ge`, so `reduce(add 0 xs)` works.
- **Variadic clauses**: `sum(...) = reduce(add 0 args).`
- **Homoiconicity**: `'fact(3)` is data, `eval` runs it, printing a form yields readable data.
- **Capabilities**: `caps(:fs :time :rand :env).` gates `read/write/now/rand/env/args`.
- **Determinism**: `--fuel` step budget and `--max-depth` recursion limit; both are errors, never hangs.
- 52 primitives, zero external crates.

### Tooling

- `brev run | eval | repl | watch | check [--json] | tokens | caps`.
- `watch`: 200 ms mtime poll, re-emits the file into the same live image; a rejected reload keeps the
  previous definitions.
- `check --json`: machine-readable diagnostics `{code,line,msg,hint}` for unbound names, arity and
  undeclared effects. Exit code 3 on problems.
- `tokens`: chars/lines/lexemes/approximate subwords — the measurement behind the −28 % claim.

### Fixed during bring-up

- Primitives were not resolvable from the symbol table (all arithmetic was "unbound").
- Special forms were reported as unknown functions by the checker (`if`, `do`, `while`).
- Logical depth limit 512 was reached after the 1 MB Windows main stack; the CLI now runs on a 32 MB
  interpreter thread.
- Pipes broke arity-driven parsing; partial application is now allowed only in a pipe stage.
- `join`/`split` took their collection first, which contradicted value-last pipes.

### Known gaps

No `fmt`, no modules, no static types, no macros, no image dump, no dictionaries. `main` runs at load
(script semantics). See `docs/SPEC.md` §7 for the milestone that closes each gap.
