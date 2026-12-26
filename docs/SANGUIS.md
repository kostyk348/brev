# Sanguis — pilot «Brev in Sanguinem»: differential-харнесс `pkg/vt` (Blood) против `tadd-vt` (Rust)

Дата: 2026-12-26. Ветка: `sanguis` (worktree `brev-sanguis`, от `b561313` master brev).
Окружение: Linux x86-64, `blood 0.0.23 (#304e45c1, store vintage #ce5d0f30)`, `rustc/cargo 1.99.0`.
`tadd-vt` берётся из рабочей копии `/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd` (HEAD `7d99b5c`, crate `tadd-vt 0.4.0`, 1690 строк `lib.rs` + 938 строк тестов; в рабочем дереве были локальные правки `cursor_shape`/`kitty_flags`, не влияющие на сравнение).
Ссылки на контекст: `blood-eval/BLOOD-EVAL.md` (оценка Blood), `blood-eval/proto/{vt-demo,tadd-probe}` (прототипы, из которых вырос этот пилот).

## 0. Что такое sanguis и примечание о названии

`sanguis/` — изолированный пилот внутри репозитория brev: каталог `sanguis/` + этот документ. Ядро brev (`crates/`, `Cargo.toml`, `Cargo.lock`) **не менялось**, ветка `sanguis` — только форк-пилот, не миграция.

**«Brev in Sanguinem»** — `sanguis` по-латыни «кровь»; название обыгрывает Blood (кровь) и brev: пилот проверяет, насколько Blood годится как цель для части экосистемы tadd/brev. Это эксперимент на отдельной ветке; основное ядро brev остаётся на Rust.

В `sanguis/` лежит:

| Путь | Что это |
|---|---|
| `corpus/cases.json` | 65 VT-кейсов: `{name, cols, rows, input}` (JSON-строка с байтами escape-последовательностей) |
| `rust-dump/` | standalone Rust-крейт: гоняет корпус через `tadd-vt::Screen` и печатает JSONL (эталон) |
| `blood-vt/` | Blood-пакет (`blood pkg add vt`): гоняет тот же корпус через `vt.Terminal` (`pkg/vt 0.1.0`) и печатает тот же JSONL |
| `compare.py` | comparer на python3: PASS / DIFF* (классифицировано) / FAIL, коды выхода |
| `expected-diffs.json` | whitelist ожидаемых расхождений с типом и обоснованием (используется только comparer'ом) |
| `check.sh` | одну команду: собрать оба, прогнать, сравнить, напечатать тайминги/размеры бинарей |
| `tadd-probe/` | Blood-клиент к живому `tadd`-демону по Unix-сокету (`ping` + `world.get`), только `std`, без FFI |
| `docs/SANGUIS.md` | этот отчёт |

## 1. Архитектура

```
                  sanguis/corpus/cases.json  (65 кейсов: name, cols, rows, input)
                        │                              │
          ┌─────────────┘                              └──────────────┐
          ▼                                                           ▼
  rust-dump (Rust 2021, standalone crate)               blood-vt (Blood package, vt 0.1.0)
  tadd_vt::Screen::new(cols, rows)                      vt.Terminal.new(rows, cols)   ← порядок аргументов разный!
  s.feed(input.as_bytes())                              t.feed_str(input)
  s.text(), s.cursor(), s.alt_screen()                  row_text().trim_end(), t.cursor(), t.is_alt_screen()
          │                                                           │
          ▼ out/rust.jsonl                                            ▼ out/blood.jsonl
   {"name","text":rows right-trimmed,"cursor":[r,c],"alt":bool} — один JSON на строку
          └────────────────────────────┬──────────────────────────────┘
                                       ▼
                        compare.py (python3) + expected-diffs.json
                        PASS | DIFF* (классифицировано) | FAIL
                                       ▼
                        check.sh: cargo build + blood build + прогон + дифф + тайминги
                        exit 0 без FAIL, exit 1 при неклассифицированном расхождении

  UDS-история (отдельно):
  tadd daemon (Rust, repos/tadd)  ◄── JSON-RPC по Unix-сокету ──  tadd-probe (Blood, только std:
                                                                    std.sys.Unix + std.sys.Net + FdLineReader + std.json)
```

Схема вывода у обоих дамперов одна: `{"name", "text", "cursor": [row, col], "alt"}`; `text` — строки экрана через `\n`, обрезанные справа (как `tadd-vt::Screen::text()`), курсор 0-based. Сравнение идёт по распарсенному JSON (порядок полей и форматирование не важны).

## 2. Корпус и результаты (реальный прогон)

`bash sanguis/check.sh` → rc=0, сводка:

```
sanguis summary: total=65 pass=62 classified_diff=3 fail=0
```

- **62 PASS** — `text`, `cursor`, `alt` совпали байт-в-байт (после парсинга JSON).
- **3 DIFF*** — расхождения, все классифицированы в `expected-diffs.json`: `pkg/vt` полнее xterm-семантики (DEC graphics, HTS, graphemes). Три отклонения `tadd-vt`, найденные пилотом (ED 3, курсор 47/1047, ICH на широком), исправлены в `tadd-vt` — их кейсы теперь PASS (см. §3).
- **0 FAIL** — неклассифицированных расхождений нет. Ни один кейс не показал ошибки `pkg/vt`.

Полная таблица (статусы взяты из вывода `check.sh`):

| # | case | сетка | что проверяет | статус |
|---:|---|---|---|---|
| 1 | `plain_text` | 20×3 | печать ASCII; нижние строки пустые | PASS |
| 2 | `cr_lf` | 10×3 | CR/LF: три строки | PASS |
| 3 | `cursor_cup` | 10×4 | CUP (CSI H): позиционирование 1-based | PASS |
| 4 | `cursor_relative` | 10×5 | CUU/CUD/CUF/CUB и клампы к краям | PASS |
| 5 | `cup_clamp` | 8×3 | CUP за пределы экрана (99;99) | PASS |
| 6 | `cha_vpa_cnl_cpl` | 12×5 | CHA/VPA/CNL/CPL (CSI G/d/E/F) | PASS |
| 7 | `erase_ed0` | 6×3 | ED 0 (CSI 0J): от курсора до конца экрана | PASS |
| 8 | `erase_ed1` | 6×3 | ED 1 (CSI 1J): от начала до курсора | PASS |
| 9 | `erase_ed2` | 6×3 | ED 2 (CSI 2J): весь экран | PASS |
| 10 | `erase_el0` | 8×2 | EL 0 (CSI 0K): до конца строки | PASS |
| 11 | `erase_el1` | 8×1 | EL 1 (CSI 1K): до курсора (ведущие пробелы) | PASS |
| 12 | `erase_el2` | 8×1 | EL 2 (CSI 2K): вся строка | PASS |
| 13 | `ech_erase_chars` | 8×1 | ECH (CSI X): стереть N символов | PASS |
| 14 | `ich_dch` | 10×1 | ICH/DCH (CSI @/P): вставка/удаление символов | PASS |
| 15 | `il_dl` | 5×4 | IL/DL (CSI L/M): вставка/удаление строк, курсор в col 0 | PASS |
| 16 | `scroll_region_su_sd` | 4×3 | DECSTBM (CSI r) + SU/SD (CSI S/T); уход строки в scrollback | PASS |
| 17 | `stbm_lf_scroll` | 4×4 | DECSTBM: LF внизу региона скроллит регион | PASS |
| 18 | `scrollback_overflow` | 6×2 | скролл вверх, строки уходят в scrollback | PASS |
| 19 | `alt_1049_roundtrip` | 10×3 | 1049h/l: alt-экран, возврат основного экрана и курсора | PASS |
| 20 | `alt_1049_active` | 10×3 | 1049h: alt-экран остаётся активным | PASS |
| 21 | `alt_47_active` | 6×2 | 47h: alt-экран активен | PASS |
| 22 | `sgr_basic` | 20×2 | SGR 31/1/4/7 + сброс (CSI 0m) | PASS |
| 23 | `sgr_256_truecolor` | 24×1 | SGR 256 цветов (;5;n) и truecolor (;2;r;g;b) | PASS |
| 24 | `sgr_colon_form` | 10×1 | SGR с двоеточиями: 38:2::r:g:b, 38:5:n | PASS |
| 25 | `sgr_strike_underline` | 14×1 | SGR 9/4:3/24/29 (strike, curly underline) | PASS |
| 26 | `decawm_off` | 4×1 | DECAWM off (CSI ?7l): перезапись последней колонки | PASS |
| 27 | `autowrap_last_col` | 4×2 | автоперенос: символ за последней колонкой уходит на новую строку | PASS |
| 28 | `wrap_pending_exact` | 4×2 | текст ровно в ширину: pending wrap, курсор в последней колонке | PASS |
| 29 | `wide_cjk` | 6×2 | широкие CJK-символы (2 колонки) | PASS |
| 30 | `wide_wrap_last_col` | 3×2 | широкий символ не влезает в последнюю колонку → перенос | PASS |
| 31 | `wide_overwrite` | 6×1 | перезапись половины широкого символа (партнёр стирается) | PASS |
| 32 | `utf8_cyrillic` | 20×1 | UTF-8: кириллица | PASS |
| 33 | `tabs_default` | 20×1 | табы по 8 колонок, кламп у правого края | PASS |
| 34 | `osc_title_and_133` | 10×2 | OSC 0 (title) и OSC 133 A/B/C/D: экран не меняется | PASS |
| 35 | `decsc_decrc` | 10×4 | DECSC/DECRC (ESC 7/8): позиция + перо | PASS |
| 36 | `csi_save_restore` | 10×4 | CSI s/u: сохранение/восстановление курсора | PASS |
| 37 | `rep_last_char` | 10×1 | REP (CSI b): повтор последнего символа | PASS |
| 38 | `ind_nel_ri` | 6×4 | IND/NEL/RI (ESC D/E/M), RI на верху региона | PASS |
| 39 | `bs_cr_lf` | 6×2 | BS, CR, LF | PASS |
| 40 | `ris_reset` | 6×2 | RIS (ESC c): сброс экрана, режимов, scrollback | PASS |
| 41 | `dec_line_draw_charset` | 10×1 | DEC Special Graphics: ESC ( 0 … ESC ( B | DIFF* — pkg/vt полнее |
| 42 | `hts_custom_tab_stop` | 20×1 | HTS (ESC H): пользовательский таб-стоп | DIFF* — pkg/vt полнее |
| 43 | `combining_grapheme` | 6×1 | комбинирующий U+0301 (e + акут) | DIFF* — pkg/vt полнее |
| 44 | `session_80x24` | 80×24 | реалистичная сессия 80×24: alt-экран, SGR, CUP, ECH, TAIL | PASS |
| 45 | `dcs_payload_ignored` | 10×2 | DCS (ESC P … ST): payload игнорируется | PASS |
| 46 | `can_cancels_csi` | 6×3 | CAN (0x18) отменяет CSI, следующий байт печатается | PASS |
| 47 | `esc_inside_csi` | 6×3 | ESC внутри CSI начинает новую последовательность | PASS |
| 48 | `c1_csi_single_byte` | 8×2 | однобайтовый C1 CSI (0x9b) как не-UTF-8 → U+FFFD | PASS |
| 49 | `alt_1047_roundtrip` | 6×2 | 1047h/l: alt-экран и возврат | PASS (баг tadd-vt исправлен) |
| 50 | `ed3_clears_scrollback` | 6×2 | ED 3 (CSI 3J): очистка scrollback | PASS (баг tadd-vt исправлен) |
| 51 | `sgr_out_of_range_values` | 16×1 | SGR с параметрами >255 и неизвестный 38;9 — текст не теряется | PASS |
| 52 | `wide_autowrap_off_fits` | 4×1 | широкий символ при DECAWM off, влезает ровно | PASS |
| 53 | `wide_autowrap_off_last_col` | 3×1 | широкий символ при DECAWM off, не влезает в последнюю колонку | PASS |
| 54 | `stbm_invalid_ignored` | 5×3 | DECSTBM с top>=bottom игнорируется | PASS |
| 55 | `cuu_cud_clamp_region` | 6×4 | CUU/CUD клампятся к границам scroll-региона | PASS |
| 56 | `ri_at_region_top` | 4×4 | RI (ESC M) на верхней границе региона | PASS |
| 57 | `wide_erase_partner` | 6×1 | ECH стирает вторую половину широкого символа | PASS |
| 58 | `wide_ich` | 6×1 | ICH на широком символе: голова и хвост должны сдвигаться вместе | PASS (баг tadd-vt исправлен) |
| 59 | `wide_dch` | 6×1 | DCH на широком символе (голова) | PASS |
| 60 | `emoji_four_byte` | 8×2 | 4-байтовый emoji (ширина 2) | PASS |
| 61 | `ambiguous_width_arrows` | 4×2 | стрелки (ambiguous width) — ширина 1 | PASS |
| 62 | `empty_sgr_params` | 12×1 | пустые параметры SGR (CSI ;31m, CSI m) | PASS |
| 63 | `cuf_cub_after_wrap` | 4×2 | CUF/CUB после pending wrap | PASS |
| 64 | `el0_at_last_col` | 5×1 | EL 0 в последней колонке | PASS |
| 65 | `wide_dch_at_tail` | 6×1 | DCH на широком символе (курсор на WIDE_CONT) | PASS |


## 3. Разбор расхождений (3 DIFF*, 0 FAIL; 3 бага tadd-vt исправлены после пилота)

> **Upd:** после пилота все три бага `tadd-vt` исправлены в репозитории tadd (ED 3 чистит только scrollback; 47/1047 не сохраняют/восстанавливают курсор — только 1049; ICH сдвигает широкую пару целиком): кейсы `alt_1047_roundtrip`, `ed3_clears_scrollback`, `wide_ich` теперь PASS, в whitelist остались только 3 `pkg/vt`-superset.

Все 6 записей продублированы в `expected-diffs.json` (`kind` + `why`); comparer печатает обоснование рядом со статусом и предупреждает (`WARN`), если запись whitelist'а перестала быть расхождением. Неисправленные баги `tadd-vt` не исправлялись: репозиторий `tadd` в этом пилоте не редактируется.

### 3.1 `pkg/vt` полнее (не баги)

| case | pkg/vt (Blood) | tadd-vt (Rust) | разбор |
|---|---|---|---|
| `dec_line_draw_charset` | `┌─┐` | `lqk` | `pkg/vt` реализует DEC Special Graphics (`ESC ( 0` … `ESC ( B`), `tadd-vt` игнорирует designator (v0) и печатает ASCII. Поведение `pkg/vt` = xterm. |
| `hts_custom_tab_stop` | `a   b`, cursor `[0,5]` | `a       b`, cursor `[0,9]` | `pkg/vt` реализует HTS (`ESC H`) и пользовательские таб-стопы; у `tadd-vt` табы всегда по 8. = xterm. |
| `combining_grapheme` | `e\u0301x` (глиф `é` + x) | `ex` | `pkg/vt` хранит grapheme cluster и оставляет комбинирующий U+0301 в `row_text`; `tadd-vt` отбрасывает zero-width (`ignored in v0`, `put_char`, `w == 0`). Визуально одно и то же. |

### 3.2 Найденные баги/отклонения `tadd-vt` (сообщено, не исправлено — `tadd` вне области)

**1) `ed3_clears_scrollback` — `CSI 3J` стирает активный экран (отклонение от xterm).**
- Вход: `6×2`, `one\r\ntwo\r\nthree\r\nfour` + `CSI 3J`.
- Ожидает xterm (`ctlseqs`, `Ps = 3` — «Erase all lines (with the exception of the active page)», т.е. только saved lines/scrollback): экран остаётся `three\nfour`; так и делает `pkg/vt`.
- Фактически `tadd-vt`: `"\n"` — `erase_display(3)` обнуляет и сетку, и scrollback; его собственный тест `ed_3_clears_scrollback` это закрепляет (`assert_eq!(s.text(), "\n")`).
- Где чинить (в `tadd`): `crates/tadd-vt/src/lib.rs`, `erase_display`, ветка `3` — оставить только `self.scrollback.clear()` (и не трогать `wrap_pending`/сетку).

**2) `alt_1047_roundtrip` — режимы 47/1047 сохраняют/восстанавливают курсор как 1049.**
- Вход: `6×2`, `main` + `CSI ?1047h` `ALT` + `CSI ?1047l`.
- Xterm: 47 и 1047 только переключают буфер (и 1047 очищает alt при выходе); курсор сохраняют/восстанавливают только 1048 и 1049. Поэтому после записи `ALT` (курсор ушёл на `[1,1]` в alt-буфере) и выхода курсор остаётся `[1,1]` — так у `pkg/vt`.
- Фактически `tadd-vt`: `[0,4]` — `set_alt` сохраняет и восстанавливает курсор для всех трёх режимов (`47 | 1047 | 1049 => self.set_alt(on)` в `apply_dec_mode`).
- Где чинить (в `tadd`): `apply_dec_mode`, различать `47`/`1047` (без save/restore курсора) и `1048`/`1049` (с сохранением); либо в `set_alt` добавить параметр `save_cursor: bool`.

**3) `wide_ich` — `ICH` оставляет «сироту» — широкий символ без продолжения.**
- Вход: `6×1`, `中a` + `CSI 1;1H` + `CSI 1@` (вставить 1 символ в начале).
- Xterm: широкий символ сдвигается целиком (голова+хвост), вставка пустой колонки → `" 中a"`; так у `pkg/vt`.
- Фактически `tadd-vt`: `" 中 a"`. Проверено на уровне ячеек (`cargo run --example` в процессе разбора, временный файл удалён): после `ICH` в сетке `col1='中' attrs=0x0100 (WIDE, без WIDE_CONT)`, `col2=' ' attrs=0` — то есть `break_wide_at(row, col)` в `insert_chars` стирает хвост широкого символа, стоящего в позиции вставки, а затем голова сдвигается одна, без WIDE_CONT.
- Где чинить (в `tadd`): `insert_chars` в `crates/tadd-vt/src/lib.rs`: при сдвиге переносить пару WIDE+WIDE_CONT целиком либо стирать и голову, если хвост не помещается; не допускать WIDE без WIDE_CONT. (`delete_chars` использует тот же `break_wide_at`, но оба DCH-кейса корпуса — `wide_dch` и `wide_dch_at_tail` — совпали с `pkg/vt`.)

## 4. Как запускать

```sh
cd sanguis
bash check.sh                       # сборка обоих + прогон корпуса + дифф + тайминги (rc=0 при 0 FAIL)
bash check.sh corpus/cases.json     # явный путь к корпусу

# по отдельности:
(cd rust-dump && cargo test --release && cargo build --release)
rust-dump/target/release/sanguis-rust-dump corpus/cases.json > out/rust.jsonl
(cd blood-vt && blood check && blood test && blood build -o sanguis-blood-vt)
blood-vt/sanguis-blood-vt corpus/cases.json > out/blood.jsonl
python3 compare.py corpus/cases.json out/rust.jsonl out/blood.jsonl expected-diffs.json

# новый кейс: добавить объект в corpus/cases.json; новый ожидаемый дифф — в expected-diffs.json
# (kind + why; comparer ругнётся WARN, если запись устарела).
```

Про сборку Blood: `blood build -o sanguis-blood-vt` создаёт бинарь `sanguis-blood-vt` в каталоге пакета (`ok: built sanguis_blood_vt.main -> sanguis-blood-vt`); без `-o` имя бинаря = имя пакета из `package.blood` (`sanguis_blood_vt`, entry `sanguis_blood_vt.main`). `blood pkg add vt` подтянул `vt 0.1.0` + `ui.tokens 0.1.0` с тега `v0.0.23` (commit `f3fc22cb0bea`, lock с blake3).

## 5. Замеры (эта машина, кэш Blood и cargo тёплый, если не указано иное)

| Операция | Результат | Время |
|---|---|---|
| `blood check` (blood-vt) | `ok: check` | 0.21 s (первый прогон после `pkg add vt` — 2.38 s) |
| `blood lint` (blood-vt) | `ok: 0 lint findings` | — |
| `blood test` (blood-vt) | `listed=0 picked=6 executed=6 passed=6 failed=0 refused=0` | 0.94 s (первый — 1.75 s) |
| `blood build` (blood-vt, после правки кода) | `ok: built sanguis_blood_vt.main -> sanguis-blood-vt` | 3.25 s; в `check.sh` без изменений — 0.056 s |
| `cargo test --release` (rust-dump) | 5 passed; 0 failed | 0.27 s |
| `cargo build --release` (rust-dump) | `Finished release` | 0.014 s (тёплый); первый — 1.61 s (сборка `tadd-vt` + `unicode-width` + `unicode-segmentation`) |
| `check.sh` целиком | PASS 62 / DIFF* 3 / FAIL 0 | 0.13 s (тёплый); первый прогон — 1.03 s |
| прогон `rust-dump` на 65 кейсов | 65 JSONL-строк | 0.003 s |
| прогон `blood-vt` на 65 кейсов | 65 JSONL-строк | 0.004 s |
| `compare.py` | дифф 65 кейсов | 0.027 s |
| бинарь `rust-dump` | 530,088 B (release, зависимости: `tadd-vt`, `unicode-width`, `unicode-segmentation`) | — |
| бинарь `blood-vt` | 1,227,320 B (`pkg/vt` + `ui.tokens`, линкуется только с `libc.so.6`) | — |
| бинарь `tadd-probe` | 538,624 B (только `std`, `libc.so.6`) | — |
| `blood check`/`test`/`build` (tadd-probe, кэш) | `ok: check`; 8 passed; built | 0.005 / 0.012 / 0.029 s |
| корпус | 65 кейсов, 8,585 B | — |
| строки харнесса | 1,493 (rust-dump 443, blood-vt 104+61, tadd-probe 219+85, compare 106, check 59, expected-diffs 28) | — |

Для сравнения: `target/debug/tadd` — 3,708,680 B, `taddctl` — 4,301,480 B (debug-сборка Rust).

## 6. UDS-проба: Blood-клиент к живому `tadd`

`sanguis/tadd-probe` — копия `proto/tadd-probe`, расширенная вторым RPC: `ping` (проверка связи и версии протокола) + `world.get`. Только `std`, без FFI: `std.sys.Unix.connect` → `std.sys.Net.send` → `std.io.FdLineReader.next_line` → `std.json.Cursor`/`@derive(std.Json)`. Каждый RPC идёт по отдельному соединению (одноразовый `round_trip`). 8 unit-тестов (world, ping, `ok:false`, битый JSON). `blood check` — ok, `blood lint` — 0 findings, `blood test` — 8 passed.

Живой прогон (демон собран из `/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd`: `cargo build -p tadd -p taddctl`; запуск как в BLOOD-EVAL):

```sh
S=/home/lain/.hermes/profiles/forgessa/cache/scratch/sanguis-tadd
T=/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd
"$T/target/debug/tadd" --socket "$S/tadd.sock" --shell /bin/sh --cols 90 --rows 24 \
    --state "$S/world.json" --no-restore
TADD_SOCK="$S/tadd.sock" "$T/target/debug/taddctl" split --dir right
TADD_SOCK="$S/tadd.sock" "$T/target/debug/taddctl" send-line --pane 1 'echo sanguis-probe'
./tadd-probe "$S/tadd.sock"
```

Реальный вывод:

```
$ ./tadd-probe "$S/tadd.sock"
tadd proto=4 pong=true
session=main panes=2 focus=1 camera=(0.0,0.0)@1.0x
  #0 90x24 at (0,0) alive cpu=0.0% shell=/bin/sh title=/bin/sh cwd=/home/lain
  #1 90x24 at (91,0) alive cpu=0.0% shell=/bin/sh title=/bin/sh cwd=-
rc=0
```

Для сверки, Rust-клиент (`taddctl world`) на том же демоне:

```
pane 0	x=0	y=0	90x24	alive	attention=0	cpu=0.0%	/bin/sh
pane 1	x=91	y=0	90x24	alive	attention=0	cpu=0.0%	/bin/sh
camera	x=0	y=0	zoom=1	focus=1
```

`taddctl snapshot --pane 1` (тот же демон, tadd-vt на стороне демона) после `send-line`:

```
lain-brnhxx:[lain]:~/.hermes/profiles/libraressa/workspace/repos/brev$ echo sanguis-probe
sanguis-probe
```

Обработка ошибок (реальные выводы):

```
$ ./tadd-probe /tmp/definitely-no-such.sock
tadd_probe: /tmp/definitely-no-such.sock: i/o failed
rc=1
$ TADD_SESSION=nope ./tadd-probe "$S/tadd.sock"
tadd proto=4 pong=true
tadd_probe: rpc error: no such session: nope
rc=1
```

Демон после прогонов убит (`kill <pid>`, `pgrep` пуст); сокет и state лежат в scratch-каталоге вне репозитория.

## 7. Честный вердикт

**Можно ли ставить `pkg/vt` на место `tadd-vt`?** По этому харнессу — да, это правдоподобная замена для ядра экрана, но доказательство пока узкое.

- **Что доказано:** на 65 кейсах (текст/курсор/alt-экран, сетки 3×1…80×24) `pkg/vt` совпал с `tadd-vt` в 62 случаях; 3 оставшихся расхождения — в пользу `pkg/vt` (DEC graphics, HTS, graphemes); ещё 3 отклонения `tadd-vt` (`CSI 3J`, курсор 47/1047, `ICH` на широком символе) пилот нашёл и они исправлены в `tadd-vt`. `pkg/vt` — pure Blood, `caps: []`, ноль FFI, бинарь 1.2 MB, линкуется только с libc; собирается и проверяется без единой правки кода. `pkg/vt` покрывает заметно больше заявленного (DEC graphics, HTS, graphemes, margins, reflow, prompt marks, Kitty, tmux -CC, HTML-экспорт, zstd-сжатие scrollback).
- **Что НЕ доказано (границы эксперимента):** схема сравнивает только `text`/`cursor`/`alt`. Не сравнивались: стили (`fg/bg/attrs/underline` — в `tadd-vt` это `Cell::{fg,bg,attrs}`, в `pkg/vt` — `style_at`/`cell`), содержимое scrollback, `resize`/reflow, байты ответов (`DA1/DA2/DSR/DECRQM` — `take_responses` vs `encode_*`/события), метаданные (`title`, `cwd` из OSC 7, `osc133` — у `tadd-vt` `last_osc133`/`take_osc133`, у `pkg/vt` `prompt_marks`), mouse/key-кодирование, Kitty graphics, tmux -CC, лимиты (OSC 16 KiB; scrollback 5000 у `tadd-vt` vs 10000/1 GiB у `pkg/vt`), инвариантность к разбиению потока (корпус подаётся одной строкой; у обоих есть свои chunk-split тесты), производительность и память на больших потоках, fuzz. Это следующий шаг, а не «зелёно навсегда».
- **Цена замены в tadd:** `tadd-vt` — 1690 строк + 938 тестов; демон и `tadd-proto`/`tadterm` завязаны на `Screen` (feed, row_text, text, take_responses, take_osc133, scrollback, restore_lines, resize, alt/title/cwd, synchronized_output, kitty_*). У `pkg/vt` есть аналоги почти для всего (`feed`, `row_text`, `scrollback_row_text`, `prompt_marks`, `format_vt/format_plain`, `resize`, `encode_*`), но потребуется адаптер (cold-restore `restore_lines` ↔ `format_vt`/повторный `feed`; `take_responses` ↔ события/replies; `cursor_shape`/`kitty_flags` в `tadd-vt` появились в рабочем дереве, у `pkg/vt` — `modes()`/`kitty_flags()`). Ловушка API уже видна: `vt.Terminal.new(rows, cols)` против `tadd_vt::Screen::new(cols, rows)` (перепутанные порядки), и `row_text` у `pkg/vt` сам не обрезает хвост (в дампере добавлен `trim_end`).
- **`taddctl` на Blood:** прототип `tadd-probe` (2 RPC, 219 строк + 85 тестов) работает с живым демоном без FFI. Полный `taddctl` — ~1.4k строк Rust, ~40 CLI-команд и ~20 RPC-методов (`session.list/new/kill`, `world.get`, `pane.*`, `blocks.list/block.get`, `recipe.apply`, `bookmark.*`, `broadcast.set`, `camera.set`, …). На Blood это механическая работа: `std.sys.Unix` + `std.json` (`@derive` для типов из `tadd-proto`, `Cursor` там, где гетерогенный payload), плюс ручной разбор CLI-аргументов; реалистичная оценка для `taddctl`-лайт (snapshot/send-line/split/focus/world/panes/blocks) — 1–1.5k строк, 1–2 недели, без принципиальных блокеров. Ограничение: нет `dyn Trait`-объектов, но для CLI-клиента это не нужно.
- **`tadd-mcp` на Blood:** ~1.5k строк Rust, 13 tools, 943 строки тестов; `pkg/mcp` + `pkg/mcp/stdio` есть, но в `pkg/README.md` помечен **early**. Работа = те же RPC-обёртки + описания tools + conformance по фикстурам `crates/tadd-mcp/tests/mcp_stdio.rs`; главный риск — зрелость/API-churn `pkg/mcp`, а не протокол. Оценка пилота — 1–2 недели после VT-пилота.
- **Чего НЕ делать:** переносить `tadterm` (нужен `pkg/ui` → Vulkan + `wgpu-native` v29 + dev-пакеты; CPU-рендера нет) и ядро brev (язык-мишень сам pre-alpha). Ядро brev остаётся Rust.

**Итог:** `pkg/vt` — достойная база для пилота замены `tadd-vt` (62/65 PASS, 3 классифицированных DIFF* в пользу `pkg/vt`, 0 FAIL; 3 бага `tadd-vt` найдены и исправлены). Следующие шаги перед решением: (1) расширить схему сравнения на стили, ответы, scrollback, `resize`/reflow и метаданные; (2) прогнать ≥100 кейсов, включая записанные PTY-потоки и разбиение на чанки; (3) пилот-адаптер `tadd-vt` → `pkg/vt` на ветке `tadd` и живой демон с `cargo test` tadd; (4) затем `taddctl`-лайт на Blood и, опционально, `tadd-mcp`.

## 8. Воспроизведение

```sh
export PATH="$HOME/.local/bin:$PATH"   # blood 0.0.23
cd /home/lain/.hermes/profiles/libraressa/workspace/repos/brev-sanguis/sanguis
bash check.sh
# ожидаемо: sanguis summary: total=65 pass=62 classified_diff=3 fail=0
#           exit code 0
```
