# BREV — архитектура (M0)

Принцип: у каждого модуля есть **что он знает** и **чего он не знает**. Связи — только через
значения `Val` и `Result<Val, Error>`. Ни один модуль не разбирает текст дважды.

```text
            src .brev
               │
      ┌────────▼─────────┐   Program { items }      ┌──────────────┐
      │ parse            │─────────────────────────►│ check        │  диагностики (+JSON)
      │ лексер · арности │                          │ имена/арность│  эффекты
      │ парсер клауз     │                          └──────────────┘
      └────────┬─────────┘
               │ clauses
      ┌────────▼─────────┐   значения               ┌──────────────┐
      │ eval (Vm)        │◄────────────────────────►│ value/Env    │  образ: среда + замыкания
      │ диспетчер клауз  │                          │ Rc<RefCell>  │
      └────────┬─────────┘                          └──────────────┘
               │ вызов примитива (caps, fuel, arity)
      ┌────────▼─────────┐
      │ builtins         │  таблица: имя · арность · эффект
      └──────────────────┘
```

## Границы модулей

| Модуль | Знает | **Не знает** |
|---|---|---|
| `parse` | лексемы (в т.ч. `lex_json` для `tokens --lex`, `ast_dump` для `brev ast`), арности голов, клаузы, приоритеты, сборка модулей (`bundle`/`pack`) | про значения, эффекты, среду |
| `value` | `Val`, `Scope`, `Closure`, список клауз | про текст и грамматику |
| `builtins` | таблицу примитивов и их эффект (`Cap`) | как их вызывают и сколько осталось fuel |
| `host` (W5) | C-ABI `HostVtable` / `HostHandle`: список хуков эффектов, вызов, владение буферами, `E-CAP` при NULL-хуке | ОС, `std::net`, конкретный хост |
| `eval` | порядок вычисления, диспетчеризацию по охранам, fuel, глубину, бюджет аллокаций (`E-LIMIT`), caps, hot reload | как выглядел исходник (кроме `dbg`) |
| `fmt` | печать программы в каноническом виде и дамп образа в исходник | про вычисления: работает только с данными |
| `check` | статику по программе: имена, арность, декларации эффектов | рантайм-значения |
| `verify` (W4) | линейный решатель охран (разностная логика, DBM), полноту со свидетелем, назад-достижимость базы, статические проверки контрактов | нелинейную арифметику, `%`, SMT — opaque → `unknown` |
| `sct` (W4) | size-change графы вызовов, замыкание, идемпотентные графы, свидетель-путь | нелинейные аргументы (`flipped(e)`, `n % m`) → дуги нет |
| `effects` (W4) | фиксированную точку капов по графу вызовов, `exn`/`div`/`total`, сборку профилей и диагностик `--totality`/`--contracts` | рантайм; флаги включает CLI |
| `brev-cli` | файлы, stdin/stdout, mtime, JSON, REPL-буфер | внутреннее устройство eval |

## Раскладка значений

```rust
enum Val { Nil, Bool(bool), Int(i64), Flt(f64),
           Str(Rc<str>), Sym(Rc<str>), Key(Rc<str>),
           List(Rc<Vec<Val>>), Fn(Rc<Closure>), Builtin(usize) }   // 24 байта

struct FnClause { params: Vec<Rc<str>>, variadic: bool,
                  guard: Option<Val>, body: Val }
struct Closure  { name: Rc<str>, clauses: Vec<FnClause>, env: Env }
```

- Списки — `Rc<Vec<Val>>`: `push` **не мутирует**, возвращает новый список (persistent).
  Плата: O(n) на `push`; vector-trie — M2.
- Строки — `Rc<str>` (иммутабельные).
- Среда — цепочка `Scope { vars: HashMap<Rc<str>, Val>, parent }`, поиск O(глубина вложенности).
- Примитив = индекс в статическую таблицу (`Builtin(usize)`), а не указатель: `Val` остаётся 24 байта.

## Hot reload: протокол

1. Образ = `Env` (модульная среда) + `Vm` (fuel, caps). Живёт в процессе (`repl`, `watch`, M5 — сервис).
2. `load` выполняет программу в два прохода:
   - **сначала** все функции-группы (одно имя = один `Closure` со списком клауз), поэтому клаузы
     ссылаются друг на друга независимо от порядка в файле;
   - **затем** привязки и выражения сверху вниз (script-семантика).
3. Повторная загрузка того же файла в тот же образ **переопределяет** группы и привязки — это и есть
   hot reload. Старые замыкания видят новую версию при следующем вызове (Erlang-модель, не «версия на кадр»).
4. `brev watch`: поллинг mtime каждые 200 мс, ре-эмиссия файла в тот же образ. Ошибка загрузки не
   разрушает образ: «image keeps the previous definitions».
5. Ограничение M0: переопределение в середине исполняющейся функции не меняет уже взятый кадр —
   меняется следующий вызов.

Замер (эта машина): три сохранения `examples/live.brev` в одном процессе → три строки `frame:` со
значениями `0 10 …`, `0 100 …`, `0 1000 …`, затем откат. Ни одного перезапуска.

## Отладка

| Инструмент | Что даёт | Стоимость |
|---|---|---|
| `brev repl` | живой образ; клаузы и выражения между строками | O(1) на строку |
| `dbg(expr)` | печатает исходную форму и значение в stderr | +1 обход формы |
| `--trace` | дерево вызовов с отступами глубины | ×1.3 на горячем пути (только при включении) |
| `eval('form)` | гомоиконичность: построил форму — исполнил | рекурсивный вход в eval |
| `--fuel N` | бюджет шагов → детерминированная `E-FUEL` | одно вычитание на узел |

`fuel` не зависит от машины: агент получает одинаковую ошибку на любом хосте. Дефолт 10⁷ шагов;
`--fuel 0` — без лимита (только для отладки).

**Стек.** Интерпретатор рекурсивен на Rust-стеке (`eval → apply → eval`). Поток main на Windows —
1 МБ, этого не хватало: логический предел 512 кадров достигался раньше, чем кончался стек, и процесс
падал с stack overflow. Поэтому CLI запускает всю работу в потоке с **32 МБ** стека; единственный
предел, который может встретить программа, — `--max-depth` (по умолчанию 512).

## Эффекты (caps)

`caps(:fs :net)` в начале модуля. Примитивы с эффектом вызываются только при объявленной
возможности, иначе — `E-CAP` в рантайме **и** `E-EFFECT` в `check`. Гейт проверяется
**до** вызова хук-эффекта; отказ `E-CAP` не ловится `attempt`/`try`.

| Cap | Примитивы |
|---|---|
| (чистые) | арифметика, списки, строки, `prn/println/print`, `str`, `type`, `eval` |
| `:fs` | `read`, `write`, `ls`, `glob`, `exists?`, `is_dir?`, `is_file?`, `mkdir`, `size`, `load` (+ `basename/dirname/path_join/ext`) |
| `:time` | `now` |
| `:rand` | `rand` |
| `:env` | `env`, `args` |
| `:proc` | `exec` |
| `:net` | `net_connect`, `tcp_send`, `tcp_recv`, `tcp_close`, `http_get` |

stdout не под cap: он не даёт агенту доступа к системе, только канал вывода. Файлы, сеть, время — дают.

## Хост-эффекты: vtable и мост в eikon (W5)

С `Vm::host = Some(HostHandle)` (и в C-API `brev_eval_ctx`) **все** эффекты идут через
таблицу хуков; без хоста (`brev_eval`, `Vm::new()`) для `:fs :proc :time :rand :env`
работает исторический нативный путь, а `:net` отказывает `E-CAP` (ядро не тянет
`std::net`; CLI и eikon подставляют свой хост).

C-ABI (канон — `crates/brev-core/src/host.rs`, заголовок —
`crates/brev-embed/include/brev.h`, `#[repr(C)]`):

```c
typedef void (*brev_release_fn)(void *user, void *ptr, size_t len);
typedef struct BrevVtable {
    brev_release_fn release;
    int (*fs_read)(void *user, const char *path, char **out, size_t *out_len, char **err);
    int (*fs_write)(void *user, const char *path, const char *data, size_t len,
                    int64_t *written, char **err);
    int (*fs_ls)(void *user, const char *dir, char **out, size_t *out_len, char **err);
    int (*fs_stat)(void *user, const char *path, int *exists, int *is_dir,
                   int *is_file, int64_t *size, char **err);
    int (*fs_mkdir)(void *user, const char *path, char **err);
    int (*fs_canonicalize)(void *user, const char *path, char **out, size_t *len, char **err);
    int (*proc_exec)(void *user, const char *prog, const char *const *argv, size_t argc,
                     int64_t *code, char **out, size_t *out_len,
                     char **err_out, size_t *err_len, char **err);
    int (*time_now)(void *user, int64_t *secs);
    int (*rand_next)(void *user, uint64_t *state, double *value);
    int (*env_get)(void *user, const char *key, char **out, size_t *len,
                   int *found, char **err);
    int (*net_connect)(void *user, const char *host, int32_t port,
                       int32_t timeout_ms, int64_t *fd, char **err);
    int (*net_send)(void *user, int64_t fd, const char *data, size_t len,
                    int64_t *sent, char **err);
    int (*net_recv)(void *user, int64_t fd, size_t max, int *closed,
                    char **out, size_t *out_len, char **err);
    int (*net_close)(void *user, int64_t fd, char **err);
} BrevVtable;

typedef struct BrevCtx {
    const BrevVtable *vtable; void *user; uint32_t caps;
    int64_t fuel; int32_t max_depth; int64_t max_alloc;
} BrevCtx;

char *brev_eval_ctx(const BrevCtx *ctx, const char *source,
                    const char *const *argv, int argc);
```

Правила контракта:

1. **Возврат хука** — `0` успех, ненулевое ошибка. Ошибка: `*err` — NUL-строка,
   освобождается `release(user, err, 0)`. Данные: `(ptr, out_len)`, освобождаются
   `release(user, ptr, out_len)`; `ptr == NULL, len == 0` — пусто. Списки (`fs_ls`) —
   NUL-разделённые имена одним буфером. `release` обязателен, если хук выделяет память.
2. **NULL-хук = `E-CAP`** («host vtable has no `fs_read` hook for :fs»), не ловится
   `attempt`/`try`: это отказ песочницы, а не ошибка данных. `ctx == NULL` в
   `brev_eval_ctx` — старый нативный путь (`brev_eval`).
3. **Двойной гейт caps**: эффективный набор = `caps(:x)` программы ∩ `ctx.caps` (маска
   `BREV_CAP_*`; `0` — ничего, `BREV_CAP_ALL = 0x3f` — все). Проверяется до вызова хука,
   поэтому «программа без `caps(:fs)`» не вызывает `fs_read` ни разу.
4. **`release`** может быть NULL, только если ни один хук не возвращает выделенных
   указателей. Буферы `err` всегда освобождаются с `len = 0`.
5. **`http_get` строится в ядре поверх `net_connect/net_send/net_recv/net_close`**:
   eikon-хосту достаточно TCP, HTTP-парсер (заголовки, chunked, Content-Length через
   `Connection: close`) не обязан повторяться в хосте. Сокет закрывается на всех путях.
6. **Один и тот же хук для VM и дерева**: и дерево, и `Instr::Builtin` зовут
   `call_builtin` → `HostHandle`; быстрый путь не переписывает семантику.
7. **CLI** ставит `Vm::host = Some(host::native_host())` в `make_vm` и `brev test`
   (реализация на `std::fs/std::process/std::net` в `crates/brev-cli/src/host.rs`);
   `xorshift64*` для `rand_next` совпадает с историческим нативным путём (детерминизм
   при том же seed). `brev serve` по-прежнему исполняет только чистое (любой `caps(...)`
   отклоняется до запуска, включая `:net`).

Честные границы: `:net` — только TCP-клиент и `http_get` (без TLS/`https`, редиректов,
прокси, `listen/accept`); вывод `print/println` по-прежнему идёт в stdout хоста (не хук);
`fs_glob` отдельного хука не имеет — `glob` в ядре обходит `fs_ls` + `fs_stat`.

## Память и бюджет аллокаций (W7)

`--fuel` ограничивает шаги, но не кучу. С W7 у `Vm` есть детерминированный бюджет
аллокаций: `max_alloc` (по умолчанию 64 МиБ; `0` — без лимита; источники: флаг
`--max-alloc N`, env `BREV_MAX_ALLOC`, поле `BrevCtx.max_alloc` для `brev_eval_ctx`) и
счётчик `alloc_used`. Каждое значение, созданное встроенной функцией, списком или
записью, списывается через `Vm::charge_value` (строки — длина, список — `len *
size_of::<Val>()`, словарь — `len * size_of::<(Val,Val)>()`); для операций с известным
размером (`+` строк, `repeat`, `range`, `push`, `cons`, `concat`, `map`/`filter`, `sort`)
перед аллокацией стоит `check_alloc`, чтобы `s = s + s` или `repeat("x" 100000000)` не
просили у аллокатора гигабайты до проверки. Превышение — `E-LIMIT`
(`memory budget exceeded: … byte(s) > cap …`), не ловится `attempt`/`try` (как `E-FUEL`/
`E-DEPTH`/`E-CAP`).

Инвариант «VM = дерево» сохранён: оба пути зовут одну обёртку встроенных
(`call_builtin_charged` в дереве, `call_builtin_public`/`call_builtin_pair` в байткоде),
а `MakeList` и конструктор записи в байткоде списывают те же байты, что и ветки `eval`.
`alloc_used` — накопительный и поверхностный: это бюджет аллокационного трафика, а не
измерение живой кучи; GC нет, циклы `Rc` не собираются. REPL/`watch` сбрасывают
`alloc_used` на каждый ввод/перезагрузку, как и `fuel`.

## Конкурентность (W7, позиция)

Brev **однопоточный**: нитей, каналов, async-задач и акторов в языке нет и в W7 не
добавлено. Один образ живёт в одном потоке ОС (CLI поднимает рабочий поток только ради
32 МБ стека); `Vm` не `Send`/`Sync`. Конкурентность — забота хоста: eikon запускает
несколько **изолированных** вызовов `brev_eval_ctx` (у каждого свой свежий `Vm`, среда,
маска caps, `fuel`/`max_depth`/`max_alloc`) в своих потоках или планировщике; общего
образа и внутриязыковой синхронизации нет. Это сохраняет детерминизм (`eval` при
одинаковых входах/бюджетах даёт одинаковый результат) и нулевые зависимости.

## Сложности (горячие операции)

| Операция | M0 (tree-walk) | Потолок | На 10× данных |
|---|---|---|---|
| вызов функции | O(1) + поиск в среде O(глубина) | 512 кадра | линейно по глубине, не по размеру кода |
| диспетчеризация клауз | O(число клауз имени) | обычно 1–5 | линейно по числу охраняемых веток |
| `push` | O(n) (копия) | память ×2 | vector-trie в M2 → O(log₃₂ n) |
| `map`/`filter` | O(n) вызовов | fuel 10⁷ | 200 000 элементов: 0.353 с (release) |
| рекурсия | O(1)/кадр + fuel | max-depth | 300 000 вызовов: 0.178 с (release) |
| `check` | O(узлов) | — | 10⁶ узлов ≈ 0.2 с |
| `watch` | O(mtime) на тик | 200 мс | не растёт с размером проекта |

## Инварианты

1. Ни один примитив не паникует на данных пользователя: деление на ноль, выход за границы, переполнение,
   глубокая рекурсия → `Error`, не `panic`.
2. `check` не блокирует запуск: он возвращает диагностики, решение — за вызывающим.
3. `eval` детерминирован при одинаковых fuel/caps/аргументах.
4. Порядок обхода фиксирован (индекс, не хеш): одинаковый ввод → одинаковый вывод.

## Self-hosting (W8–W11)

`examples/selfhost/tokenizer.brev` (W8/W11) повторяет Rust-лексер (`tokenize(src)` — поток
`{kind lexeme line}`, `tokenize_json`), `examples/selfhost/parser.brev` (W9–W11) разбирает
подмножество синтаксиса в tagged-list AST, `ast_program_text` печатает его как s-expr,
`examples/selfhost/printer.brev` (W10–W11) печатает тот же AST обратно в канонический исходник
(`print_program(ast)`, `print_expr(nd)`), согласованный с Rust `brev fmt`;
эталон в Rust — `parse::ast_dump` (`brev ast FILE`) и `fmt::format_program` (`brev fmt`),
дифф-раннеры — `tests/selfhost_diff.py`, `tests/selfhost_parser_diff.py` и
`tests/selfhost_fmt_diff.py`. Подмножество и пределы — `docs/SELFHOST.md`. W9 не
меняла синтаксис/значения ради парсера: токены передаются аргументами, верхний уровень —
`reduce`-драйвер; изменяемых структур/GC по-прежнему нет. В W9 также исправлен откат
байткод→дерево: только `ErrKind::Unbound` и под `Vm.in_fallback`, иначе настоящая `error(...)`
на глубине d откатывалась на каждом уровне (2^d шагов → `E-FUEL` вместо `E-RUNTIME`).
W10 не добавляла синтаксических форм/примитивов и не сохраняет комментарии/`:any` (их нет
в AST). W11 расширила подмножество на `variant`, конструкторные паттерны, `case`,
`contract needs/ensures`, `export`/`undef`, `is`; оптимизировала токенизатор (чанки 96,
кэш `mode`/`cur`) и горячие lookup-функции парсера, а также исправила списание бюджета
аллокаций за read-only `get`/`nth`/предикаты (`charges_result` в `eval.rs`). Полного `fmt`,
чекера и VM на BREV по-прежнему нет.

## Известные пробелы M0–M1 (честно)

- нет модулей, типов, макросов и коллекции-словаря;
- дамп образа — в **исходник** (клаузы + привязки данных), а не бинарный снимок памяти: замыкания над
  локальной средой пропускаются с сообщением, а не сериализуются неправильно;
- `main` исполняется при загрузке (script-семантика), рантайм приложений — M4;
- `fmt` печатает конвейер в раскрытом виде (`map(sq filter(even? xs))`): семантика та же, читаемость
  исходной пайпы не сохраняется;
- сборки проверены на Windows 11; CI покрывает Windows + Ubuntu.
