# Sanguis — pilot «Brev in Sanguinem»: differential-харнесс `pkg/vt` (Blood) против `tadd-vt` (Rust)

Дата: 2026-12-27. Ветка: `sanguis` (worktree `brev-sanguis`, от `b561313` master brev). Sanguis-2 — расширение пилота; Sanguis-3 — FFI-мост (cdylib) Blood→Rust, perf/memory, mouse/key; Sanguis-4 — побайтовый key-parity `tadterm` (Rust) против `pkg/vt encode_key` (Blood) + реклассификация корпуса после S7-A.
Окружение: Linux x86-64, `blood 0.0.23 (#304e45c1, store vintage #ce5d0f30)`, `rustc/cargo 1.99.0`.
`tadd-vt` берётся path-зависимостью из рабочей копии `/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd` — на момент прогона Sanguis-4 её HEAD `381362f` (S7-A: VT-паритет раунд 3 — RIS-метаданные, хвостовой пустой SGR, DECAWM wrap, REP clamp, DA1/DA2, `mouse_mode`; `tadd-vt 0.7.0`), плюс незакоммиченный S7-B в `tadterm` (`mouse.rs` + kitty bit2 в `keys.rs`; срез рабочего дерева, ключевой энкодер сверяется с ним). Во время Sanguis-3 в `tadd` влит S6 (reflow при resize, `tadd-vt 0.7.0`): после него `check.sh` давал **160 PASS / 17 DIFF***; после S7-A (`381362f`) — **167 PASS / 10 DIFF* / 0 FAIL**, whitelist сокращён 17 → 10; см. раздел 2, раздел 10 и новый раздел 11 «Key-parity».
Ссылки на контекст: `blood-eval/BLOOD-EVAL.md` (оценка Blood), `blood-eval/proto/{vt-demo,tadd-probe}` (прототипы, из которых вырос этот пилот).

## 0. Что такое sanguis и примечание о названии

`sanguis/` — изолированный пилот внутри репозитория brev: каталог `sanguis/` + этот документ. Ядро brev (`crates/`, `Cargo.toml`, `Cargo.lock`) **не менялось**, ветка `sanguis` — только форк-пилот, не миграция.

**«Brev in Sanguinem»** — `sanguis` по-латыни «кровь»; название обыгрывает Blood (кровь) и brev: пилот проверяет, насколько Blood годится как цель для части экосистемы tadd/brev. Это эксперимент на отдельной ветке; основное ядро brev остаётся на Rust.

В `sanguis/` лежит:

| Путь | Что это |
|---|---|
| `corpus/cases.json` | 168 VT-кейсов: `{name, cols, rows, input[, steps]}` (JSON-строка с байтами escape-последовательностей) |
| `corpus/resize-cases.json` | отдельный список из 9 resize/reflow-кейсов (тот же формат + `steps`: `{"input": ...}` / `{"cols": N, "rows": M}`) |
| `rust-dump/` | standalone Rust-крейт: гоняет корпус через `tadd-vt::Screen` и печатает JSONL (эталон) |
| `blood-vt/` | Blood-пакет (`blood pkg add vt`): гоняет тот же корпус через `vt.Terminal` (`pkg/vt 0.1.0`) и печатает тот же JSONL |
| `compare.py` | comparer на python3: PASS / DIFF* (классифицировано) / FAIL + chunk-split проверка, коды выхода |
| `expected-diffs.json` | whitelist 10 оставшихся ожидаемых расхождений (было 17 после S6, 22 после S5, 43 в Sanguis-2) |
| `check.sh` | одну команду: собрать оба, слить корпуса, прогнать whole+bytewise, сравнить, напечатать тайминги/размеры бинарей |
| `key-encode/` | Blood-пакет `sanguis_key_encode` (`blood pkg add vt`): читает key-векторы JSONL (argv или stdin), зовёт `vt.encode_key_into` (pkg/vt 0.1.0) и печатает `{id, hex}` |
| `key-encode-rust/` | standalone Rust-крейт (path-dep `tadterm` из worktree `tadd`, + `winit 0.30`): тот же вход, зовёт `tadterm::keys::encode_key_ex`, печатает `{id, hex}` |
| `key_parity.py` | генератор матрицы из 400 векторов + прогон обоих энкодеров + классификация расхождений по `key-expected-diffs.json` (сводка, примеры, FAIL) |
| `key-expected-diffs.json` | whitelist 14 классов key-расхождений (`kind` + `why`) |
| `key_check.sh` | Blood check/test/build + cargo test/build + `key_parity.py`; exit 0 при 0 FAIL и без stale-записей |
| `tadd-probe/` | Blood-клиент к живому `tadd`-демону по Unix-сокету (`ping` + `world.get`), только `std`, без FFI |
| `ffi-demo/blood-vt-ffi/` | Blood-пакет `blood_vt_ffi`: C ABI над `pkg/vt` (`@export`: `sanguis_abi_version`, `sanguis_eval`, `sanguis_free`), `--emit cdylib --emit-header sanguis_vt.h` → `libsanguisvt.so` |
| `ffi-demo/rust-caller/` | standalone Rust-крейт (0 внешних крейтов, `build.rs` линкует `-lsanguisvt` + rpath) — зовёт Blood-cdylib, печатает тот же JSONL, `--bench N` для per-call FFI latency |
| `bench.sh` | бенчмарк: N=20 прогонов корпуса для rust-dump/blood-vt/rust-caller, медианы, peak RSS (`os.wait4`), startup 50 спавнов, FFI latency, тайминги сборок, размеры |
| `docs/SANGUIS.md` | этот отчёт |

## 1. Архитектура

```
        corpus/cases.json (168) + corpus/resize-cases.json (9)
                        │                    │
                        └── check.sh merge ──┘ → out/corpus.json (177, steps сохранены)
                                       │
             ┌─────────────────────────┴─────────────────────────┐
             ▼                                                   ▼
  rust-dump (Rust 2021, standalone crate)             blood-vt (Blood package, vt 0.1.0)
  tadd_vt::Screen::new(cols, rows)                    vt.Terminal.new(rows, cols)  ← порядок аргументов разный!
  s.feed(input.as_bytes())                            t.feed_str(input)
  s.resize(cols, rows)                                t.resize(rows, cols)        ← порядок разный!
  s.text/row/cells/cell_at/scrollback/title/cwd/      t.row_text/cell/style_at/scrollback_len/scrollback_row_text/
  take_responses                                      title/cwd/drain_events(Event.Reply)
             │                                                   │
             ▼ out/{rust,blood}.jsonl + out/{rust,blood}-bytewise.jsonl
   один JSON на строку (см. схему ниже)
             └─────────────────────────┬─────────────────────────┘
                                       ▼
                        compare.py (python3) + expected-diffs.json
                        PASS | DIFF* (классифицировано) | FAIL
                        + chunk_split: whole == bytewise для каждого движка
                                       ▼
                        check.sh: cargo build + blood build + прогон + дифф + тайминги
                        exit 0 без FAIL и без chunk-split нарушений, exit 1 иначе

  UDS-история (отдельно):
  tadd daemon (Rust, repos/tadd)  ◄── JSON-RPC по Unix-сокету ──  tadd-probe (Blood, только std)
```

### Схема вывода дамперов (общая)

Обязательные поля остались как в Sanguis-1: `{"name", "text", "cursor":[row,col], "alt"}`. `text` — строки экрана через `\n`, обрезанные справа (как `tadd-vt::Screen::text()`), курсор 0-based. `compare.py` парсит JSON (порядок полей не важен); новые поля опциональны — во входных старых записях отсутствие трактуется как пустое/дефолтное.

Новые поля (оба дампера печатают одинаково):

- `styles`: по строкам экрана RLE-сегменты `{start, len, bold, dim, italic, underline, strike, reverse, fg, bg}`. `start`/`len` — в колонках от 0; RLE сжимает подряд идущие одинаковые стили. `underline`: `0` нет, `1` single, `2` double, `3` curly, `4` dotted, `5` dashed. Цвета нормализованы к `default` | `i:N` | `rgb:RRGGBB` (`Color::Default/Indexed/Rgb` у `tadd-vt` ↔ `vt.Color.Default/Indexed/Rgb` у `pkg/vt`). Сегменты строятся до последней «активной» колонки (непробел или непустой стиль), чтобы ловить BCE на пробелах; пустые строки — `[]`.
- `responses`: hex-строка байтов, сгенерированных в ответ на запросы в input (`CSI c` DA1, `CSI > c` DA2, `CSI 5n` DSR, `CSI 6n` CPR, `CSI ? u` kitty query, и т.п.). `tadd-vt`: `Screen::take_responses()`; `pkg/vt`: `Terminal.drain_events()` → конкатенация `Event.Reply(...)`. Нет запросов — `""`.
- `scrollback`: `{ "len": N, "tail": [последние ≤8 строк текста] }` после переполнения/скролла. `tadd-vt`: `scrollback_len()` + `scrollback()` (ячейки → текст с пропуском `WIDE_CONT` и `trim_end`); `pkg/vt`: `scrollback_len()` + `scrollback_row_text(i)`.
- `title` — результат OSC 0/1/2; `cwd` — результат OSC 7 (пустая строка, если не задано); `size` — `[cols, rows]` после всех шагов (включая resize).
- `steps` (только вход, resize/reflow-корпус): после `input` выполняются шаги по порядку — `{"input": "..."}` (доп. подача) и `{"cols": N, "rows": M}` (resize). В `--bytewise` режиме каждый `input`-шаг тоже подаётся побайтово.

`compare.py` при наличии `out/rust-bytewise.jsonl` и `out/blood-bytewise.jsonl` проверяет **chunk-split инвариант** для каждого кейса и каждого движка: запись при побайтовой подаче должна совпадать с записью при подаче целиком (все поля, включая styles/responses/scrollback/title/cwd/size). Это отдельная проверка, изменения (`chunk_split_ok/fail`) входят в сводку.

## 2. Корпус и результаты (реальный прогон)

`bash sanguis/check.sh` → rc=0, полная сводка (после S7-A, `tadd-vt` HEAD `381362f`):

```
sanguis summary: total=177 pass=167 classified_diff=10 fail=0 chunk_split_ok=177 chunk_split_fail=0
```

- **177 кейсов** = `corpus/cases.json` 168 (старые 65 сохранены по именам + 103 новых) + `corpus/resize-cases.json` 9.
- **167 PASS** — все сравниваемые поля совпали (после нормализации JSON).
- **10 DIFF*** — все классифицированы в `expected-diffs.json` с `kind` + `why`; `WARN` об устаревших записях нет. Остались: 6 `pkg/vt superset` (`dec_line_draw_charset`, `combining_grapheme`, `combining_multiple_marks`, `combining_wide_after`, `emoji_zwj_family`, `emoji_skin_tone`), `osc7_cwd_file_uri`, `scrollback_while_alt_visible`, `resize_cursor_clamp_shrink`, `resize_alt_screen_behaviour`.
- **Upd (после S7-A, commit `381362f`):** 7 кейсов перешли в PASS и удалены из whitelist (17 → 10): `sgr_empty_params_trailing` (хвостовой пустой SGR-параметр), `decawm_toggle_midline` (pending-wrap при DECAWM off), `rep_many_clamps` (REP clamp как у pkg/vt), `ris_clears_title_cwd` (RIS чистит title/cwd/icon_title), `resp_da1`, `resp_da2`, `resp_mixed_queries` (DA1/DA2 списки приведены к pkg/vt: `\x1b[?62;22c` / `\x1b[>1;10;0c`). `cargo test -p tadd-vt` — 82 passed, 0 failed. Срез рабочего дерева; финально перепроверить после коммита S7.
- **Upd (после S6 reflow):** 5 из 9 resize/reflow-кейсов (`resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_height_shrink_to_2`, `resize_wide_reflow_shrink_to_3`) перешли в PASS; в whitelist из resize-темы остались `resize_cursor_clamp_shrink` и `resize_alt_screen_behaviour` (семантика alt/курсора).
- **Upd (после фиксов S5 в tadd-vt):** 21 кейс из разобранных ниже исправлен в `tadd-vt` и стал PASS: SGR `4:x` (6), SGR 21, SGR out-of-range, BCE (7), 1048, DECOM, OSC 1, HTS, TBC (2). Итог после фиксов паритета: 155 PASS / 22 DIFF*; после S6 reflow — **160 PASS / 17 DIFF***; после S7-A — **167 PASS / 10 DIFF* / 0 FAIL**. Таблица категорий ниже — срез до фиксов.
- **0 FAIL** — неклассифицированных расхождений нет; ошибок/падений одного из дамперов нет.
- **chunk_split: 177/177 кейсов OK на обоих движках** (354 проверки «движок × кейс»: whole == bytewise) — на этом корпусе оба парсера устойчивы к побайтовой подаче (включая UTF-8, CSI/OSC/DCS-последовательности, разрезы escape-последовательностей и многобайтовых символов).

### Категории корпуса (срез Sanguis-2 до фиксов; актуальный итог 167/10 — выше)

| Категория | всего | PASS | DIFF* | что покрывает |
|---|---:|---:|---:|---|
| legacy (кейсы Sanguis-1) | 65 | 60 | 5 | старые кейсы + новые проверки стилей на `sgr_strike_underline` и `sgr_out_of_range_values` |
| SGR / цвета | 20 | 13 | 7 | 16/256/truecolor fg+bg, bold/dim/italic/underline 4:1..4:5, strike, reverse, сбросы, colon-формы, RLE-сегменты, `sgr_21` |
| BCE (erase with bg) | 7 | 0 | 7 | EL0/1/2, ED0/2, ECH, 256/RGB bg на стёртых ячейках |
| scroll region / DECSTBM / SU/SD | 10 | 10 | 0 | регионы, SU/SD/IL/DL/RI в регионе, клампы, reset `CSI r`, scrollback из региона с top=0 |
| tabs / HTS / TBC | 4 | 2 | 2 | TBC 0/3, HTS, сброс RIS |
| alt screen / cursor modes | 9 | 6 | 3 | 1048/1049/1047, alt+стили+пере-вход, alt без scrollback, DECOM, IRM, DECAWM toggle |
| OSC / title / cwd / 133 / RIS / DECSTR / parser | 13 | 10 | 3 | OSC 0/1/2 BEL/ST, OSC 7 plain/URI/last-wins, OSC 133 A/B/C/D, RIS/DECSTR, DCS/CAN/ESC |
| wide / combining / emoji / wrap | 14 | 10 | 4 | широкие CJK, переносы, перезапись/стирание/ICH/DCH, combining, ZWJ/skin-tone, длинные строки |
| C0 / C1 / REP | 12 | 11 | 1 | BS/HT/VT/FF/CR/LF/BEL/NUL/SO/SI, C1 single-byte (invalid UTF-8), REP (wide, wrap, SGR, clamp) |
| query responses | 9 | 6 | 3 | DA1/DA2, DSR 5n, CPR 6n, kitty `CSI ? u` / push-pop, смешанные запросы, запросы посреди текста |
| scrollback | 5 | 4 | 1 | много строк (len+tail), стилизованный, alt-видимость, длинный перенос, ED3 |
| resize/reflow (отдельный файл) | 9 | 2 | 7 | 20×5→10×5→20×5, reflow-перенос, expand, height shrink, cursor clamp, CPR после resize, wide reflow, alt resize |

103 новых кейса в `cases.json` + 9 resize-кейсов = 112 новых имён; старые 65 имён не менялись, whitelist Sanguis-1 расширен (старые 3 записи сохранены).

## 3. Разбор расхождений (срез Sanguis-2: 43 DIFF* до фиксов → 22 после фиксов → 17 после S6 reflow → 10 после S7-A)

**Актуальный срез после S7-A (`381362f`):** 167 PASS / 10 DIFF* / 0 FAIL. Из таблицы ниже S7-A закрыл `semantic difference: trailing empty SGR parameter` (`sgr_empty_params_trailing`), `semantic difference: DECAWM pending-wrap state` (`decawm_toggle_midline`), `semantic difference: REP count clamp` (`rep_many_clamps`), `semantic difference: RIS resets title/cwd` (`ris_clears_title_cwd`), `response difference: DA1 feature list` (`resp_da1`, `resp_mixed_queries`) и `response difference: DA2 feature list` (`resp_da2`) — все 7 стали PASS, записи удалены из `expected-diffs.json` (17 → 10; 7 WARN comparer'а ушли). В whitelist остались только `pkg/vt superset` (6 графем/DEC graphics), `API shape: OSC 7` (`osc7_cwd_file_uri`), `API difference: scrollback_len on alt` (`scrollback_while_alt_visible`) и 2 resize-кейса (`resize_cursor_clamp_shrink`, `resize_alt_screen_behaviour`).

На момент генерации отчёта все 43 записи были в `expected-diffs.json`; после фиксов в `tadd-vt` whitelist сокращён до 22 (оставшиеся — `pkg/vt superset`, смысловые/API-различия и resize/reflow). Сводка по типам (срез до фиксов):

| kind | кол-во | кейсы | суть |
|---|---:|---|---|
| `pkg/vt superset` | 10 | `dec_line_draw_charset`, `hts_custom_tab_stop`, `combining_grapheme`, `combining_multiple_marks`, `combining_wide_after`, `emoji_zwj_family`, `emoji_skin_tone`, `tbc_clear_all_tabs`, `tbc_clear_single_tab`, `origin_mode_cup` | DEC Special Graphics, HTS/TBC, grapheme clusters (combining/ZWJ/skin-tone), DECOM (?6): `pkg/vt` реализует, `tadd-vt` игнорирует/упрощает. `pkg/vt` = xterm/libghostty. |
| `tadd-vt lacks BCE` | 7 | `bce_el0_bg`, `bce_el1_bg`, `bce_el2_bg`, `bce_ed0_bg`, `bce_ed2_bg`, `bce_ech_bg`, `bce_rgb_bg_el0` | `pkg/vt` сохраняет текущий bg (включая 256/RGB inline) на стёртых EL/ED/ECH ячейках; `tadd-vt` `blank_cell()` всегда пишет `Cell::blank()` с default bg. |
| `tadd-vt bug: SGR 4:x underline style off-by-one` | 6 | `sgr_underline_4_1`..`4_4`, `sgr_underline_style_with_color`, `sgr_strike_underline` | `tadd-vt` кладёт subparam `4:x` прямо в `attrs::UNDERLINE_STYLE` (0=single…4=dashed), не вычитая 1; `pkg/vt` даёт Single/Double/Curly/Dotted/Dashed. Нормализовано: `pkg/vt` 4:1..4:4 → 1..4, `tadd-vt` → 2..5. |
| `tadd-vt no resize reflow (known limitation)` | 0 (было 4, S6 закрыл) | `resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_wide_reflow_shrink_to_3` | **Исправлено в S6:** `tadd-vt` делает reflow primary-экрана по флагам переноса; 4 кейса + `resize_height_shrink_to_2` теперь PASS. Остались `resize_cursor_clamp_shrink` и `resize_alt_screen_behaviour` (alt-экран без reflow, политика курсора) |
| `tadd-vt resize semantics (known limitation)` | 3 | `resize_height_shrink_to_2`, `resize_cursor_clamp_shrink`, `resize_alt_screen_behaviour` | height shrink: `pkg/vt` держит bottom-anchored viewport и уводит верхние строки в scrollback, `tadd-vt` оставляет верхние и отбрасывает нижние; resize выходит из alt в `tadd-vt` и сохраняет alt в `pkg/vt`. |
| `response difference: DA1 feature list` | 2 | `resp_da1`, `resp_mixed_queries` | оба отвечают на `CSI c`, но списки возможностей разные: `pkg/vt` `\x1b[?62;22c`, `tadd-vt` `\x1b[?62;1;6;2;18c`. DSR/CPR/kitty в `resp_mixed_queries` совпадают. |
| `response difference: DA2 feature list` | 1 | `resp_da2` | `CSI > c`: `pkg/vt` `\x1b[>1;10;0c`, `tadd-vt` `\x1b[>0;276;0c`. |
| `tadd-vt bug: DEC mode 1048 ignored` | 1 | `alt_1048_save_restore_cursor` | `pkg/vt` реализует 1048h/l (save/restore cursor); `tadd-vt` не имеет ветки 1048 — курсор не сохраняется/не восстанавливается. |
| `tadd-vt deviation: OSC 1 sets window title` | 1 | `osc1_sets_title_tadd` | xterm OSC 1 — только icon title; `pkg/vt` оставляет `title=""`; `tadd-vt` трактует `0/1/2` как window title. |
| `tadd-vt deviation: SGR 21` | 1 | `sgr_21_double_underline` | `pkg/vt` SGR 21 = double underline; `tadd-vt` только снимает BOLD (underline=0). |
| `tadd-vt deviation: out-of-range/malformed SGR colors` | 1 | `sgr_out_of_range_values` | `tadd-vt` кастует >255 к u8 (wrap: `rgb:e77809`/`i:44`), `pkg/vt` клампит к 255; на `38;9` `pkg/vt` применяет следующую 9 как SGR 9 (strike), `tadd-vt` съедает оба параметра. |
| `semantic difference: trailing empty SGR parameter` | 1 | `sgr_empty_params_trailing` | `CSI 31;m`: `pkg/vt` игнорирует одиночный хвостовой пустой параметр (red остаётся), `tadd-vt` трактует его как SGR 0 (сброс). |
| `semantic difference: DECAWM pending-wrap state` | 1 | `decawm_toggle_midline` | после записи в последнюю колонку при DECAWM off и включении DECAWM: `pkg/vt` сохраняет pending wrap (следующий символ переносится), `tadd-vt` сбрасывает (перезапись последней колонки). |
| `semantic difference: REP count clamp` | 1 | `rep_many_clamps` | `CSI 20 b` на 8×1: `tadd-vt` клампит к cols*rows=8, `pkg/vt` — к 2*rows*cols с выравниванием по шагу строки (12); scrollback-строка одинаковая. |
| `semantic difference: RIS resets title/cwd` | 1 | `ris_clears_title_cwd` | `pkg/vt` RIS (ESC c) очищает title/cwd; `tadd-vt` сохраняет OSC-метаданные. |
| `API shape: OSC 7 cwd raw URI vs path` | 1 | `osc7_cwd_file_uri` | `pkg/vt` `Terminal.cwd()` возвращает сырой payload (`file://host/tmp/work`); `tadd-vt` `Screen::cwd()` парсит в путь (`/tmp/work`). На plain-path OSC 7 совпадают. |
| `API difference: scrollback_len on alt screen` | 1 | `scrollback_while_alt_visible` | `pkg/vt` `scrollback_len()` возвращает 0 на alt-экране; `tadd-vt` продолжает отдавать сохранённый primary-scrollback. |

### 3.1 Найдено пилотом: отклонения/баги `tadd-vt` (8 из 10 исправлены в tadd-vt; остались semantic/API-различия)

Пилот Sanguis-2 нашёл расширенной схемой (styles/title/cwd/scrollback) новые отклонения `tadd-vt`. мин. repro — имя кейса в `corpus/`. **Upd:** пункты 1–8 (SGR 4:x, SGR 21, 1048, DECOM, OSC 1, out-of-range SGR, HTS/TBC, BCE) исправлены в `tadd-vt` — их кейсы теперь PASS; остались только semantic/API-различия (RIX title, OSC 7 API, DECAWM pending-wrap, REP clamp, trailing empty SGR, DA1/DA2 list, scrollback on alt).

1. **SGR `4:x` — off-by-one стиля подчёркивания.** `tadd-vt` сохраняет subparam как `attrs::UNDERLINE_STYLE` без `-1`: `4:1` даёт double, `4:2` curly, `4:3` dotted, `4:4` dashed (нормализовано 2..5 вместо 1..4); `4:5` попадает в неопределённое значение 5. Repro: `sgr_underline_4_1`, `sgr_underline_4_2`, `sgr_underline_4_3`, `sgr_underline_4_4`, `sgr_underline_style_with_color`, `sgr_strike_underline`. Где чинить: `apply_sgr`, ветка `4` (маппить 1..5 → 0..4).
2. **SGR 21 не включает double underline, а снимает BOLD.** Repro: `sgr_21_double_underline`; xterm/libghostty/`pkg/vt` — double underline.
3. **DEC mode 1048 (`CSI ?1048h/l`) игнорируется.** Repro: `alt_1048_save_restore_cursor`; в `apply_dec_mode` нет ветки 1048 (курсор не save/restore).
4. **DECOM (`CSI ?6h/l`, origin mode) игнорируется.** Repro: `origin_mode_cup`; `tadd-vt` позиционирует CUP от абсолютного (0,0), `pkg/vt` — от scroll region.
5. **OSC 1 ставит window title.** Repro: `osc1_sets_title_tadd`; в `dispatch_osc` ветка `\"0\" | \"1\" | \"2\"` пишет в `self.title`; по xterm OSC 1 — только icon title (`pkg/vt` оставляет title пустым).
6. **SGR out-of-range / malformed цвета.** Repro: `sgr_out_of_range_values`; `parse_extended_color` делает `as u8` (999→231, 888→120, 777→9, 300→44) вместо clamp к 255; `38;9` потребляет и `38`, и `9`, тогда как `pkg/vt` применяет 9 как SGR strike.
7. **TBC (`CSI 0 g` / `CSI 3 g`) игнорируется** (как и HTS ранее): `tbc_clear_all_tabs`, `tbc_clear_single_tab`; `pkg/vt` реализует.
8. **BCE отсутствует** (`blank_cell()` не учитывает pen bg): `bce_el0_bg`, `bce_el1_bg`, `bce_el2_bg`, `bce_ed0_bg`, `bce_ed2_bg`, `bce_ech_bg`, `bce_rgb_bg_el0`. Это функциональный пробел `tadd-vt` относительно xterm/`pkg/vt`.

Пограничные семантические расхождения (не обязательно «баги», но важны для адаптера): `decawm_toggle_midline` (pending-wrap через DECAWM toggle), `sgr_empty_params_trailing` (хвостовой пустой параметр SGR), `rep_many_clamps` (кламп REP), `ris_clears_title_cwd` (RIS и метаданные), `osc7_cwd_file_uri` (API cwd), `scrollback_while_alt_visible` (API scrollback_len), resize-поведение (`resize_alt_screen_behaviour`, height shrink). **S7-A (commit `381362f`)** закрыл четыре из них — pending-wrap, trailing empty SGR, REP clamp, RIS metadata — и выровнял DA1/DA2; в корпусе они теперь PASS (см. §2), остались `osc7_cwd_file_uri`, `scrollback_while_alt_visible` и два resize-кейса.

Старые 3 отклонения Sanguis-1 (`CSI 3J`, курсор 47/1047, `ICH` на широком) в текущем `tadd` исправлены — соответствующие кейсы PASS (см. Sanguis-1 историю в git).

## 4. Как запускать

```sh
cd sanguis
bash check.sh                       # сборка обоих + merge корпусов + прогон whole/bytewise + дифф + тайминги (rc=0 при 0 FAIL)

# по отдельности:
(cd rust-dump && cargo test --release && cargo build --release)
python3 - <<'PY'                    # merge cases.json + resize-cases.json -> out/corpus.json
import json
c=json.load(open('corpus/cases.json'))['cases']+json.load(open('corpus/resize-cases.json'))['cases']
json.dump({"cases":c}, open('out/corpus.json','w'), ensure_ascii=False)
PY
rust-dump/target/release/sanguis-rust-dump out/corpus.json > out/rust.jsonl
rust-dump/target/release/sanguis-rust-dump out/corpus.json --bytewise > out/rust-bytewise.jsonl
(cd blood-vt && blood check && blood test && blood build -o sanguis-blood-vt)
blood-vt/sanguis-blood-vt out/corpus.json > out/blood.jsonl
blood-vt/sanguis-blood-vt out/corpus.json --bytewise > out/blood-bytewise.jsonl
python3 compare.py out/corpus.json out/rust.jsonl out/blood.jsonl expected-diffs.json \
    out/rust-bytewise.jsonl out/blood-bytewise.jsonl

# новый кейс: объект в corpus/cases.json (или resize-cases.json + steps); новый ожидаемый дифф —
# в expected-diffs.json (kind + why; comparer ругнётся WARN, если запись устарела).

# FFI-мост Blood → Rust (Sanguis-3):
(cd ffi-demo/blood-vt-ffi && blood check && blood test && \
    blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so)
(cd ffi-demo/rust-caller && cargo test && cargo build --release)
ffi-demo/rust-caller/target/release/sanguis-rust-caller out/corpus.json > out/ffi.jsonl
cmp out/ffi.jsonl out/blood.jsonl                     # байт-в-байт с бинарём blood-vt
ffi-demo/rust-caller/target/release/sanguis-rust-caller out/corpus.json --bench 1000
bash bench.sh 20                                      # perf/memory/startup/FFI latency
```

Про FFI-сборку: `blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so` → `ok: built blood_vt_ffi -> libsanguisvt.so`; заголовок `sanguis_vt.h` (2,354 B) генерируется рядом с `.so`. `rust-caller/build.rs` печатает `cargo:rustc-link-search`/`rustc-link-lib=dylib=sanguisvt`/`-Wl,-rpath,<abs path до ffi-demo/blood-vt-ffi>` — поэтому `libsanguisvt.so` должен быть собран до `cargo build`/`cargo test` (иначе build.rs падает с подсказкой).

Про сборку Blood: `blood build -o sanguis-blood-vt` создаёт бинарь `sanguis-blood-vt` в каталоге пакета (`ok: built sanguis_blood_vt.main -> sanguis-blood-vt`); без `-o` имя бинаря = имя пакета из `package.blood` (`sanguis_blood_vt`, entry `sanguis_blood_vt.main`). `blood pkg add vt` подтянул `vt 0.1.0` + `ui.tokens 0.1.0` с тега `v0.0.23` (commit `f3fc22cb0bea`, lock с blake3).

## 5. Замеры (эта машина, кэш Blood и cargo тёплый, если не указано иное)

| Операция | Результат | Время |
|---|---|---|
| `blood check` (blood-vt) | `ok: check` | 0.21 s (первый прогон после `pkg add vt` — 2.38 s) |
| `blood test` (blood-vt) | `listed=0 picked=10 executed=8 passed=10 failed=0 skipped=0 refused=0 cached=2` | 0.94 s (первый — 1.75 s) |
| `blood build` (blood-vt, после правки кода) | `ok: built sanguis_blood_vt.main -> sanguis-blood-vt` | 0.12 s (тёплый; в check.sh без изменений — 0.043 s) |
| `cargo test --release` (rust-dump) | 8 passed; 0 failed | 0.37 s |
| `cargo build --release` (rust-dump) | `Finished release` | 0.02 s (тёплый); первый — 1.22 s (сборка `tadd-vt` + `unicode-width` + `unicode-segmentation`) |
| `check.sh` целиком | PASS 160 / DIFF* 17 / FAIL 0; chunk_split 177/177 | 0.61 s (последний прогон, rust_build 0.46 s); 0.24 s тёплый |
| прогон `rust-dump` на 177 кейсов | 177 JSONL-строк | 0.003 s (whole), 0.004 s (bytewise) |
| прогон `blood-vt` на 177 кейсов | 177 JSONL-строк | 0.005 s (whole), 0.006 s (bytewise) |
| `compare.py` | дифф 177 кейсов + 354 chunk-split проверки | 0.028 s |
| бинарь `rust-dump` | 546,824 B (release, зависимости: `tadd-vt 0.5.0`, `unicode-width`, `unicode-segmentation`) | — |
| бинарь `blood-vt` | 1,367,096 B (`pkg/vt` + `ui.tokens`, линкуется только с `libc.so.6`) | — |
| бинарь `tadd-probe` | 538,624 B (только `std`, `libc.so.6`) | — |
| `blood check`/`test`/`build` (tadd-probe, кэш) | `ok: check`; 8 passed; built | 0.005 / 0.012 / 0.029 s |
| корпус | 168 + 9 = 177 кейсов, 23,025 B + 2,254 B | — |
| строки харнесса | 1,613 (rust-dump 726, blood-vt 301+117, compare 206, check 87, cases.json 1012, resize-cases.json 126, expected-diffs 176) | — |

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

## 7. FFI-мост (cdylib): проверено

**Цель:** доказать, что `pkg/vt` (Blood) можно собрать как C-ABI `cdylib` и вызывать из Rust — не только бинарём, но и как библиотеку в чужом процессе. Сделано в `sanguis/ffi-demo/`.

### 7.1 Blood-сторона (`ffi-demo/blood-vt-ffi/`)

Пакет `blood_vt_ffi` (namespace `blood_vt_ffi`, `deps: [vt 0.1.0]`, `package.lock` скопирован из `blood-vt/`): те же `Case`/`Step`/`CaseOut`/`StyleSeg`/`render_rows`/`run_case`, что в `blood-vt/main.blood` (177 кейсов, включая `steps` и `--bytewise`), плюс C ABI:

```blood
Package {
    name: "blood_vt_ffi"
    version: "0.1.0"
    deps: [Dep { name: "vt", source: .Blood }]
    ffi: Ffi { symbols: ["malloc", "free", "sanguis_*"] }
}

@repr(C) pub struct Buf { pub ptr: std.ffi.MutPtr<u8>, pub len: u64 }

extern service CHeap {
    fn malloc(n: u64) -> std.ffi.MutPtr<u8> = "malloc"
    fn free(p: std.ffi.MutPtr<u8>) = "free"
}

@export("sanguis_abi_version") pub fn sanguis_abi_version() -> u32 { 1u32 }
@export("sanguis_eval") pub fn sanguis_eval(case_json: [u8], bytewise: u8) -> Buf { ... }
@export("sanguis_free") pub fn sanguis_free(ptr: std.ffi.MutPtr<u8>, len: u64) { ... }
```

- `sanguis_eval` принимает один case-JSON (`{name, cols, rows, input, steps}`), декодирует его `std.json.decode<Case>`, гоняет через `vt.Terminal` (как `blood-vt`), кодирует `CaseOut` через `std.json.encode` и копирует JSON в буфер, выделенный libc `malloc` (NUL-терминированный; `len` — длина без NUL). `bytewise != 0` — побайтовая подача. `sanguis_free(ptr, len)` освобождает буфер тем же libc `free`. На битом JSON / не-UTF-8 возвращается `{NULL, 0}` без трепа.
- Сборка: `blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so` → `ok: built blood_vt_ffi -> libsanguisvt.so`; `nm -D --defined-only libsanguisvt.so` → ровно `sanguis_abi_version`, `sanguis_eval`, `sanguis_free`; `ldd libsanguisvt.so` → только `libc.so.6` + `ld-linux-x86-64`. Размер `.so` — 1,319,648 B (включает vt+ui.tokens).
- **Сгенерированный заголовок** `sanguis_vt.h` (2,354 B) присутствует в каталоге пакета; фрагмент:

```c
typedef struct blood_vt_ffi_Buf {
    uint8_t *ptr;
    uint64_t len;
} blood_vt_ffi_Buf;
static_assert(sizeof(blood_vt_ffi_Buf) == 16, "blood_vt_ffi_Buf size mismatch");
static_assert(alignof(blood_vt_ffi_Buf) == 8, "blood_vt_ffi_Buf alignment mismatch");

extern uint32_t sanguis_abi_version(void);
extern blood_vt_ffi_Buf sanguis_eval(const uint8_t *case_json_ptr, size_t case_json_len, uint8_t bytewise);
extern void sanguis_free(uint8_t *ptr, uint64_t len);
/* Embedding runtime: ... */
extern int32_t blood_thread_enter(void);
extern void blood_thread_leave(void);
extern int32_t blood_last_trap_code(void);
extern const char *blood_last_trap_msg(void);
extern int32_t blood_cdylib_last_trap(void);
```

- Найденные на практике правила Blood FFI (пригодятся адаптеру):
  1. `@export` с `needs { std.Unsafe }` отвергается (`exported functions may only need extern service host services`); нужно **без** `needs`, а внутри тела `provide { blood_vt_ffi.CHeap, std.Unsafe } { ... }` (внешний `extern service` + `std.Unsafe` можно открыть только на `@export`/`@c_fn` без `needs`/`main`/`test`).
  2. `ffi.symbols` должны покрывать **и экспортируемые, и импортируемые** C-имена: `["malloc", "free", "sanguis_*"]`; иначе `error: ffi.symbols does not admit C symbol ...`.
  3. `mut out: std.ffi.MutPtr<u32>` в заголовке превращается в `uint32_t **` (указатель на указатель), а не в out-параметр. Возврат `@repr(C)`-структуры `Buf` **по значению** даёт чистый C-typedef с `static_assert` размера/выравнивания — выбран этот вариант; Rust-сторона проверяет те же 16 байт/8 align через `#[repr(C)]`. (Вариант «slice-возврат» Blood не поддерживает: только `Ptr<u8>` + длина или упакованный `u64`.)
  4. Буфер, выделенный Blood через libc `malloc`, освобождается экспортированным `sanguis_free` (либc `free`) — кросс-аллокаторной пары «Rust `Vec` ↔ Blood» нет; Rust копирует байты к себе до `sanguis_free`.
  5. Треп-протокол: `sanguis_eval` не трепает на ошибках входа (возвращает `{NULL,0}`); `blood_last_trap_code()/blood_last_trap_msg()/blood_cdylib_last_trap()` доступны из заголовка и проверяются Rust-обёрткой на случай трепа (нулевой sentinel). Многопоточный хост должен использовать `blood_thread_enter/leave` из заголовка (демо однопоточное, вызывается с главного потока без явного enter — работает, но для пула потоков это обязательный протокол).

### 7.2 Rust-сторона (`ffi-demo/rust-caller/`)

Standalone-крейт, **ноль внешних зависимостей** (только `std` + `build.rs` на std):
- `build.rs`: находит `../blood-vt-ffi/libsanguisvt.so`, печатает `cargo:rustc-link-search=native=...`, `cargo:rustc-link-lib=dylib=sanguisvt`, `cargo:rustc-link-arg=-Wl,-rpath,<абсолютный путь>` (собственный минимальный JSON-парсер/сериализатор кейсов — без serde).
- `src/main.rs`: `#[repr(C)] struct Buf { ptr: *mut u8, len: u64 }`; `extern "C" { sanguis_abi_version, sanguis_eval, sanguis_free, blood_last_trap_code, blood_last_trap_msg }`; `blood_eval` копирует срез в `String` и сразу зовёт `sanguis_free`.
- Режимы: `sanguis-rust-caller <corpus.json> [--bytewise]` (печатает тот же JSONL), `--bench [N]` (per-call FFI latency, по умолчанию 1000 вызовов), `--abi-version`.

### 7.3 Гейты и паритет (реальные выводы)

```
$ cd ffi-demo/blood-vt-ffi && blood check
ok: check                                              # 0.040s
$ blood test
ok listed=0 picked=4 executed=4 passed=4 failed=0 skipped=0 refused=0   # 1.256s (warm)
$ blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so
ok: built blood_vt_ffi -> libsanguisvt.so              # 0.123s
$ nm -D --defined-only libsanguisvt.so | grep sanguis
00000000000be760 T sanguis_abi_version
00000000000be7a0 T sanguis_eval
00000000000bf070 T sanguis_free
$ ldd libsanguisvt.so
        linux-vdso.so.1 ...
        libc.so.6 => /usr/lib/libc.so.6
        /usr/lib64/ld-linux-x86-64.so.2

$ cd ffi-demo/rust-caller && cargo test
running 7 tests
test tests::abi_version_is_one ... ok
test tests::case_to_json_roundtrips_escapes_and_steps ... ok
test tests::malformed_case_json_is_reported_not_trapped ... ok
test tests::parser_decodes_corpus_and_surrogate_pair ... ok
test tests::eval_plain_case_through_cdylib ... ok
test tests::eval_styles_replies_title_cwd_alt_wide ... ok
test tests::eval_steps_and_bytewise_through_cdylib ... ok
test result: ok. 7 passed; 0 failed; 0 ignored                     # 0.047s warm (первый прогон ~0.7s)
$ cargo build --release
    Finished `release` profile [optimized] target(s) ...          # 0.039s warm (первый ~1.25s)
$ ./target/release/sanguis-rust-caller ../../out/corpus.json > out/ffi.jsonl   # 0.009s, 177 строк
$ cmp out/ffi.jsonl out/blood.jsonl && echo BYTE-IDENTICAL
BYTE-IDENTICAL
$ cmp out/ffi-bytewise.jsonl out/blood-bytewise.jsonl && echo BYTEWISE-IDENTICAL
BYTEWISE-IDENTICAL
$ wc -c out/ffi.jsonl out/blood.jsonl; sha256sum out/ffi.jsonl out/blood.jsonl
  74183 out/ffi.jsonl  74183 out/blood.jsonl
  0f04b0fcd3eb8dcf875e1f5c27b468a3371c21d7d3d1917d08ca875652aef8fe  out/ffi.jsonl
  0f04b0fcd3eb8dcf875e1f5c27b468a3371c21d7d3d1917d08ca875652aef8fe  out/blood.jsonl
```

Итог: **177/177 кейсов whole и 177/177 bytewise из Rust через Blood-cdylib совпадают с бинарём `blood-vt` байт-в-байт** (тот же `std.json.encode(CaseOut)`); Rust-тесты дополнительно проверяют стили/ответы/title/cwd/alt/wide/steps/битый JSON. Это снимает главный риск FFI: ABI-контракт (`Buf` 16/8, `[u8]`→`(ptr,len)`), владение буфером и поведение на ошибках работают на полном корпусе, а не на hello-world.

### 7.4 Per-call FFI latency

`sanguis-rust-caller out/corpus.json --bench 1000` (1000 вызовов `sanguis_eval`):

```
bench: mode=ffi cycle=corpus cases=177 calls=1000 total_ms=33.892 mean_us=33.80 median_us=29.16 p95_us=56.45 min_us=22.00 max_us=232.82 calls_per_s=29506
bench: mode=ffi cycle=fixed case=plain_text calls=1000 mean_us=26.17 median_us=24.59 p95_us=33.41 min_us=23.66 max_us=213.48
```

- В замер входят: переход Rust→C, `std.json.decode<Case>` в Blood, прогон `vt.Terminal` (включая построение `CaseOut` со стилями), `std.json.encode`, libc `malloc`+копирование, копирование в Rust и `sanguis_free`. То есть ~29 µs/кейс медианно (по корпусу, от 16 до 233 µs из-за разных размеров кейсов), ~25 µs на фиксированном кейсе `plain_text`; между прогонами медиана плавала 21.6–30.4 µs (шум машины/соседних сборок tadd).
- Чистая стоимость FFI-перехода отдельно не изолирована (не мерили no-op экспорт); по сравнению с прямым `blood-vt` бинарём (13 ms/корпус) `rust-caller` тратит 15 ms/корпус — разница ~2 ms/177 = ~11 µs/кейс на Rust-сериализацию кейса + Blood-decode + malloc/copy/free + FFI. Это приемлемая цена моста для embedding, но не zero-copy.
- Ограничение дизайна: API передаёт JSON, а не бинарный буфер терминала; для высокочастотного PTY-feed (тысячи мелких `feed`) нужен отдельный батч/`feed`-экспорт (например, `sanguis_feed(ptr,len)` на handle терминала), а не per-case JSON. Для «вызвать VT из Rust» и для адаптера этого достаточно.

## 8. Perf/memory

`bash sanguis/bench.sh` (N=20, корпус 177 кейсов, целый `feed`; финальный прогон на этой машине):

```
== [1/6] builds
build: blood check (ffi)                     31 ms  rc=0
build: blood test (ffi)                    1110 ms  rc=0
build: blood build cdylib (ffi)             125 ms  rc=0
build: blood check (blood-vt)                46 ms  rc=0
build: blood test (blood-vt)               1265 ms  rc=0
build: blood build (blood-vt)               121 ms  rc=0
build: cargo build --release (dump)          44 ms  rc=0   # warm; при параллельных правках tadd-vt — 3.5–4.6 s (пересборка tadd-vt)
build: cargo build --release (caller)        42 ms  rc=0
== [3/6] full-corpus runs, N=20 (wall ms per process invocation)
run: rust-dump    n=20 total=146 ms mean=7.30 ms median=7.00 ms min=7 ms max=8 ms
run: blood-vt     n=20 total=261 ms mean=13.05 ms median=13.00 ms min=12 ms max=15 ms
run: rust-caller  n=20 total=296 ms mean=14.80 ms median=15.00 ms min=14 ms max=16 ms
== [4/6] peak RSS + single-run wall (os.wait4 ru_maxrss)
rss: rust-dump    maxrss_kib=7448 wall_ms=6.57 cpu_ms=5.07 status=0
rss: blood-vt     maxrss_kib=7524 wall_ms=14.79 cpu_ms=13.27 status=0
rss: rust-caller  maxrss_kib=7596 wall_ms=19.13 cpu_ms=17.41 status=0
parity: rust-dump vs blood-vt: DIFF (see compare.py whitelist) (74183 bytes)
parity: rust-caller vs blood-vt: BYTE-IDENTICAL (74183 bytes)
parity: rust-caller (via .so) vs blood-vt binary: BYTE-IDENTICAL over corpus
== [5/6] process startup (50 spawns, empty corpus)
startup: rust-dump    spawns=50 median=1.945 ms mean=1.950 ms p95=2.232 ms min=1.685 ms
startup: blood-vt     spawns=50 median=1.940 ms mean=2.002 ms p95=2.279 ms min=1.709 ms
startup: rust-caller  spawns=50 median=2.143 ms mean=2.189 ms p95=2.495 ms min=1.935 ms
== sizes
size: rust-dump/target/release/sanguis-rust-dump                 574688 bytes
size: blood-vt/sanguis-blood-vt                                  1367096 bytes
size: ffi-demo/rust-caller/target/release/sanguis-rust-caller    534224 bytes
size: ffi-demo/blood-vt-ffi/libsanguisvt.so                      1319648 bytes
size: ffi-demo/blood-vt-ffi/sanguis_vt.h                         2354 bytes
```

Сводка (медианы/суммы N=20):

| Бинарь | Σ 20 прогонов | mean / median на прогон | peak RSS | startup (50 спавнов, медиана) | размер |
|---|---:|---:|---:|---:|---:|
| `rust-dump` (tadd-vt) | 146 ms | 7.30 / 7.00 ms | 7,448 KiB (~7.3 MiB) | 1.945 ms | 574,688 B |
| `blood-vt` (pkg/vt) | 261 ms | 13.05 / 13.00 ms | 7,524 KiB (~7.3 MiB) | 1.940 ms | 1,367,096 B |
| `rust-caller` (Rust→cdylib) | 296 ms | 14.80 / 15.00 ms | 7,596 KiB (~7.4 MiB) | 2.143 ms | 534,224 B + `libsanguisvt.so` 1,319,648 B |

Честная интерпретация и ограничения:
- Замер — **полный дамп корпуса** (177 кейсов, включая JSON-кодирование `CaseOut` со стилями и построение экранов), а не чистая скорость VT-парсера. `blood-vt` на этом корпусе ~1.8× медленнее `rust-dump` (13 ms против 7 ms), `rust-caller` — ~2.1× (15 ms; +~2 ms на мост: Rust-парсинг/сериализация + Blood-decode + malloc/free + FFI, см. 7.4). Часть разницы — `std.json.encode`, alloc-профиль Blood и отсутствие LTO, а не только парсер; отдельного feed-throughput бенча пока нет.
- **Память:** пиковый RSS у всех трёх почти одинаков — 7.3–7.6 MiB на этом корпусе; `.so` добавляет ~1.3 MB mapped-кода (но `blood-vt`/`.so` включают весь vt+ui.tokens, в то время как Rust-бинарь с tadd-vt — 574 KB). На **больших потоках/scrollback** (лимиты 5000 у tadd-vt vs 10000 строк / 1 GiB у pkg/vt) замер ещё не делался — это открытый пункт.
- **Process startup:** все три стартуют ~2 ms (пустой корпус, 50 спавнов через Python `subprocess`; включает накладные расходы спавна из Python). `rust-caller` +0.2 ms на динамическую линковку 1.3 MB `.so` и релокации; `blood-vt` без заметной разницы с `rust-dump`. `ldd` кровного `.so` — только libc.
- Метод RSS: `/usr/bin/time` в системе отсутствует, поэтому `os.fork`+`execv`+`os.wait4(2)` из python3, `ru_maxrss` (KiB) однократного прогона; числа — ориентир (несколько прогонов давали 7.3–9.5 MiB в зависимости от нагрузки/соседних сборок), сравнивать стоит относительно.
- Тайминги сборок (тёплый кэш, эта машина): `blood check` 31–46 ms, `blood test` 1.1–1.8 s (ffi 4 теста / blood-vt 10 тестов; `blood test` всегда пересобирает тестовый таргет), `blood build` 0.12–0.13 s (cdylib и бинарь), `cargo build --release` caller 42 ms warm / ~1.25 s cold, rust-dump 44 ms warm / ~1.2–4.6 s при пересборке `tadd-vt` (параллельные правки tadd вызывали пересборку path-зависимости на 3.5–4.6 s). Первый `cargo test` caller — 0.69 s.

## 9. Mouse/key: вердикт

Проверено чтением API и исходников (read-only): `pkg.sig` (vt 0.1.0), закэшированный исходник `pkg/vt` (`encode.blood`, `encode_tests.blood`), и `tadd` (`crates/tadd-vt/src/lib.rs`, `crates/tadterm/src/keys.rs`, `app.rs`).

**Что даёт `pkg/vt` (vt 0.1.0):**
- Исходящие энкодеры (namespace `vt`, файл `encode.blood`, 1589 строк; `encode_tests.blood` — 964 строки, 20 test-блоков):
  - `vt.encode_key_into(ev: KeyEvent, config: KeyEncodeConfig{modes, kitty, option_as_alt}, mut out)` и `vt.Terminal.encode_key(ev, option_as_alt)` — legacy (app cursor/app keypad, modifyOtherKeys, newline mode, option-as-alt Left/Right/Both), Kitty keyboard: flags disambiguate(1), event_types(2), alternate_keys(4), report_all(8), report_text(16), press/repeat/release, `shifted_key`/`base_layout_key`, UTF-16 surrogates, keypad, win32-input-mode, Ctrl/Alt/Shift/Super/CapsLock/NumLock, `Key { Char(u32), Enter, Tab, Backspace, Escape, Insert, Delete, Left/Right/Up/Down, Home/End, PageUp/PageDown, F(u8), Keypad(...) }`.
  - `vt.encode_mouse_into(ev: MouseEvent, modes: Modes, mut out)` и `vt.Terminal.encode_mouse(ev)` — tracking `None/X10/Normal/Button/Any`, encodings `X10/Utf8/Sgr/Urxvt/SgrPixel`, press/release/move, модификаторы, wheel Up/Down/Left/Right, `Extra(u8)`, alt-scroll (`\x1bOA/B` при alt screen + alt_scroll), фильтры переполнения координат.
  - `encode_paste_into` (bracketed paste, нормализация CRLF, замена C1), `check_paste` (`PasteCheck.Safe/Unsafe{newline,control,bracket_end}`), `encode_focus_into`, `encode_resize_report_into`, `encode_color_scheme_report_into`.
  - Также `Terminal.modes()` (структура `Modes` с `mouse_tracking`, `mouse_encoding`, `app_cursor`, `app_keypad`, `modify_other_keys`, `color_scheme_reports`, `win32_input`, `in_band_resize`, …) и `Terminal.kitty_flags() -> KittyFlags` (+ `KittyStack`, `KITTY_STACK_CAP=8`, ответы на `CSI ? u` / запросы флагов).
- Вход (парсинг из PTY-потока): `pkg/vt` трекает mouse-режимы/протоколы и kitty-флаги/стек, отвечает на kitty-запросы, поддерживает DECRQSS/XTGETTCAP/tmux -CC/Kitty graphics (см. vt-README).
- То есть в `pkg/vt` **кодирование ввода — часть VT-ядра**, а не UI-клиента: хост может позвать `Terminal.encode_key/encode_mouse/...` и получить готовые байты для PTY.

**Что есть в `tadd-vt` (Rust, 0.7.0, HEAD `381362f` S7-A):**
- Исходящих энкодеров **нет вообще**: в `crates/tadd-vt/src/lib.rs` нет `encode_key`/`encode_mouse` (grep пуст). Есть только состояние: `pub fn mouse_mode(&self) -> u16` (биты 1000/1002/1003/1006 ставятся в `apply_dec_mode`; S7-A добавил vt-тесты и `Frame.mouse_mode`) и `pub fn kitty_flags(&self) -> u16` (`kitty_stack`/push/pop/set, ответ `\x1b[?{flags}u` на query).
- Эквивалент ключей живёт в UI-клиенте `tadd`: `crates/tadterm/src/keys.rs` — `encode_key` (legacy) и `encode_key_ex` (Kitty) с константами `KITTY_DISAMBIGUATE=1`, `KITTY_REPORT_EVENTS=2`, `KITTY_ALTERNATE_KEYS=4`, `KITTY_ALL_KEYS=8` (бита `REPORT_TEXT` нет), вызывается из `tadterm/src/app.rs` с `f.kitty_flags`/`f.app_cursor_keys` из кадра. **S7 влит в master `1099118` (tadd 0.8.0):** bit2 (`report alternate keys`) теперь в `keys.rs` (при `kitty_flags & 4` Shift/Alt на печатных клавишах уходят в `CSI <code>;mods u`; с `REPORT_ALL|ALTERNATE_KEYS` — без поля `shifted`). Свежий срез Sanguis-5 (§11): **222/400 match, 178 diff в 14 классах, 0 FAIL**; S7-bit2 закрыл 3 из 5 векторов `kitty-alternate-keys` (5→2), match вырос 219→222. Побайтовый adapter-пилот — §12.
- Mouse: **S7-B добавляет** mouse reporting в `tadterm` (`crates/tadterm/src/mouse.rs`, uncommitted): режимы из `Frame.mouse_mode` (1000/1002/1003/1006), SGR `CSI < Cb;Cx;Cy M/m` и legacy X10 `CSI M Cb+32 Cx+32 Cy+32` (кламп к 223), press/release/motion/wheel Up/Down, модификаторы +4/+8/+16, `route_mouse` (Alt/Shift-drag → локальное выделение, иначе — приложению или клиенту); панельные координаты 1-based, клэмпятся в сетку панели. Энкодер остаётся в клиенте `tadterm`, не в `tadd-vt`.

**Вердикт по паритету:**
- **Mouse reporting — новая функциональность (S7-B), с `pkg/vt encode_mouse` сопоставимо по назначению; `pkg/vt` — строгий superset.** S7-B (`mouse.rs`) реализует подмножество: tracking 1000/1002/1003, кодировки SGR (1006) и X10, кнопки Left/Middle/Right, wheel Up/Down, move с/без кнопки, модификаторы. У `pkg/vt` сверх этого: кодировки `Utf8`/`Urxvt`/`SgrPixel` (пиксельные координаты), `WheelLeft/Right`, `Extra(0/1)`, матрица фильтров `X10/Normal/Button/Any` (X10 отбрасывает release/move/wheel/Extra; Normal — move; Button — move без кнопки; Any — всё), в X10 модификаторы не кодируются, alt-scroll (`\x1b[A/B` ×3 при tracking=None + alt screen + `alt_scroll`, с учётом `app_cursor`), переполнение координат **отбрасывается** (X10 `col/row>=223` → пусто), а S7-B **клампит** к 223. Замена `mouse.rs` на `pkg/vt encode_mouse` возможна позже тонким слоем: `MouseReport` → `MouseEvent{button, action, mods, col, row}` (0-based), `Frame.mouse_mode` → `Modes` (публичные сеттеры `set_mouse_tracking_bit(1000/1002/1003)` / `set_mouse_encoding_bit(1006)`; `app_cursor`/`alt_scroll` берутся из `Terminal.modes()`, т.к. литерал `Modes` с priv-полями снаружи не собрать) + `Terminal.encode_mouse(ev)`; логика `route_mouse`/clamp остаётся в tadterm. Поведенческие отличия на краях (clamp vs drop, X10 mods) надо выбрать явно.
- **Key encoding — измерено в Sanguis-4 (§11), переизмерено после S7 и проверено адаптером в Sanguis-5 (§12): 400 векторов, 222 byte-identical, 178 расхождений в 14 классах, 0 FAIL; adapter-пилот на 727 winit-like векторах — 399 match / 328 classified_diff / 0 FAIL, FFI-путь байт-в-байт равен CLI (727/727).** У `pkg/vt` энкодер шире (legacy app cursor/app keypad/modifyOtherKeys/newline/option-as-alt, все 5 kitty-битов, super/caps/num, keypad, base/shifted layout, win32-input) + paste/focus/resize/color-scheme. Расхождения — это либо баги/пробелы `tadterm/keys.rs` (F1–F12 legacy → `None`; модификаторы на nav/стрелках игнорируются; Shift+Tab; Ctrl+Backspace; uppercase CSI-u code; потеря Ctrl/Alt в kitty-фолбэке; PUA в REPORT_ALL; нет REPORT_TEXT), либо API-разница (нет super, нет mode/layout-параметров) и семантика kitty-гейтинга `pkg/vt` (disambiguate/alternate/events). Вердикт: `tadterm/keys.rs` **заменим** на `pkg/vt encode_key` через тонкий адаптер (готов в `sanguis/key-adapter/`, §12).
- Влияние на адаптер: при переносе `tadd-vt` на `pkg/vt` кодирование ввода логично брать из `pkg/vt` (`Terminal.encode_key/mouse/paste/focus/resize/color-scheme`) — key-часть доказана харнессом §11, mouse — по API-сравнению выше; `route_mouse`/UI-политика остаются в `tadterm`.

## 10. Честный вердикт и 稟-06

**Контекст 稟-06:** «порт `tadd-vt` → `pkg/vt` — после mouse/key, perf и адаптера». Sanguis-3 закрывает доказательную часть по FFI/perf/mouse-key, Sanguis-4 — побайтовый key-parity и реклассификацию после S7-A, Sanguis-5 — key-adapter пилот и финальный срез после S7 (`tadd` master `1099118`, 0.8.0). Решение о порте — за shidouessa; рекомендация Sanguis-5: **условный GO** (условия — чек-лист ниже, детали — §12).

**Можно ли ставить `pkg/vt` на место `tadd-vt`?** По расширенному харнессу — да, это убедительная замена для ядра экрана: схема теперь шире, а все расхождения либо в пользу `pkg/vt` (xterm-семантика), либо честно объяснены как известные ограничения/API-различия (после S7-A осталось 10 DIFF*, из них 6 — `pkg/vt superset`, 2 — API-различия, 2 — resize).

- **Что доказано теперь:** на **177 кейсах** (включая 65 старых, 103 новых и 9 resize; сетки 3×1…80×24) `pkg/vt` совпал с `tadd-vt` в **167** случаях; **10** расхождений классифицированы, **0 FAIL** (после исправления в tadd-vt 21 отклонения по паритету в S5, 5 reflow-кейсов в S6 и 7 семантических/DA-кейсов в S7-A), ошибок/падений `pkg/vt` нет. Сравниваются уже не только `text/cursor/alt`, но и **стили** (RLE по строкам: bold/dim/italic/underline 0..5/strike/reverse/fg/bg в `default|i:N|rgb:RRGGBB`), **ответы** на запросы (DA1/DA2/DSR/CPR/kitty), **scrollback** (длина + хвост из 8 строк), **title**, **cwd**, **size**, а также **chunk-split инвариантность** (177/177 на обоих движках). Покрыты SGR 16/256/truecolor + комбинации + все 4:x, BCE, scroll regions/SU/SD/IL/DL, HTS/TBC, alt 1047/1048/1049 и cursor modes (включая DECOM), OSC 0/1/2/7/133, RIS/DECSTR, wide/CJK/combining/emoji/ZWJ, длинные переносы, C0/C1/REP, DA/DSR/CPR/kitty-запросы, scrollback tail, resize/reflow. `pkg/vt` — pure Blood, `caps: []`, ноль FFI, бинарь 1.37 MB, линкуется только с libc; собирается и проверяется без единой правки кода. Он покрывает заметно больше заявленного (BCE, DEC graphics, HTS/TBC, graphemes, DECOM, reflow, prompt marks, Kitty, tmux -CC, HTML-экспорт, zstd-сжатие scrollback).
- **Что найдено в `tadd-vt`:** 6 новых багов/отклонений по стилям/метаданным/режимам (SGR 4:x off-by-one, SGR 21, DEC 1048, DECOM, OSC 1, out-of-range SGR) + пробелы BCE/HTS/TBC + семантические расхождения (DA-списки, trailing empty SGR, DECAWM pending-wrap, REP clamp, RIS metadata, OSC 7 raw URI vs path, scrollback_len на alt, resize без reflow/особенности height shrink/alt). Ни один не чинился в `tadd` на момент Sanguis-2 — **позже исправлены в S5 (21 кейс), S6 (5 reflow) и S7-A (7 семантических/DA-кейсов)**; актуальный срез — 167 PASS / 10 DIFF* (§2). **Upd Sanguis-3:** в рабочем дереве `tadd` (S6, uncommitted, `tadd-vt 0.6.0`) появился reflow: `bash sanguis/check.sh` теперь даёт `total=177 pass=160 classified_diff=17 fail=0 chunk_split_ok=177` (rc=0), 5 reflow-кейсов из whitelist стали PASS (`resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_height_shrink_to_2`, `resize_wide_reflow_shrink_to_3` — comparer печатает WARN об устаревших записях); оставшиеся resize-диффы — `resize_cursor_clamp_shrink`, `resize_alt_screen_behaviour` и др. Это срез движущегося дерева, финально перепроверить после коммита S6.
- **Что добавлено в Sanguis-3 (FFI/perf/mouse-key):** (1) `pkg/vt` собран как `cdylib` (`libsanguisvt.so`, 1,319,648 B) с C ABI (`sanguis_eval`/`sanguis_free`/`sanguis_abi_version`, заголовок `sanguis_vt.h`) и вызван из standalone Rust-крейта: **177/177 whole и 177/177 bytewise байт-в-байт совпадают с `blood-vt`**, 7 Rust-тестов + 4 Blood-теста; (2) perf/memory на корпусе N=20: rust-dump 7.0 ms медиана / 7,448 KiB RSS, blood-vt 13.0 ms / 7,524 KiB, rust-caller (через `.so`) 15.0 ms / 7,596 KiB; startup ~1.94–2.14 ms; FFI per-call ~29 µs медиана (JSON-вход/выход + malloc/free); (3) mouse/key: у `tadd-vt`/`tadd` нет mouse-report энкодера (pkg/vt — superset, N/A), key-энкодер живёт в `tadterm/keys.rs` (legacy + частичный Kitty); побайтовый key-parity не мерился. Детали — разделы 7–9.
- **Что добавлено в Sanguis-4 (key-parity + S7-A):** (1) побайтовый харнесс `tadterm/keys.rs` (`encode_key_ex`) против `pkg/vt encode_key_into`: **400 векторов, 219 byte-identical, 181 расхождение в 14 классифицированных классах, 0 FAIL**; в legacy-режиме совпало 62/174, в kitty — 157/226; все 181 — либо баги/пробелы tadterm (169), либо отсутствие super в API (12). Вердикт: `tadterm/keys.rs` заменим на `pkg/vt encode_key` с тонким адаптером winit→`KeyEvent` (детали и классы — §11). (2) Реклассификация корпуса после S7-A (`381362f`): **167 PASS / 10 DIFF* / 0 FAIL**, whitelist 17 → 10 (7 кейсов SGR/DECAWM/REP/RIS/DA стали PASS), `cargo test -p tadd-vt` 82 passed; `check.sh` rc=0. (3) Mouse-вердикт обновлён под S7-B (§9).
- **Что добавлено в Sanguis-5 (key-adapter pilot + свежий срез после S7):** (1) `sanguis/key-adapter/`: winit-like JSONL-схема (727 векторов: printable/Unicode/Cyrillic/upper/shift-punct, `NamedKey::Space`, named/nav/F-клавиши, mods incl super, repeat/release, `text` None/control/multi-char, kitty-флаги 0..31, `app_cursor`, `newline_mode`, `modifyOtherKeys`, `option_as_alt`, `shifted_key`/`base_layout_key`), Rust-адаптер (zero-dep: `--map`/`--ffi`/`--bench`, 6 unit-тестов), Blood-пакет `sanguis_key_adapter` (CLI + cdylib `sanguis_encode_key`/`sanguis_key_adapter_free`/`sanguis_abi_version`, 5 тестов) и baseline `tadterm::keys::encode_key_ex` (3 теста). Итог: **727 векторов — 399 match (54.9%) / 328 classified_diff в 22 классах / 0 FAIL**; FFI-путь байт-в-байт равен Blood CLI **727/727**. Из 328 расхождений **294 (89.6% diff-ов) снимаются нормами адаптера/pkg/vt и его расширениями** (super 44, legacy-пробелы 130, kitty-правила 100, режимы 14, layout-поля 6), **34 (4.7% всех векторов)** — 5 семантических решений, требующих явного выбора (Cyrillic Ctrl 13, `text=None` 13, disambig Shift+Space 2, EVENT_TYPES unmodified Enter 4, multi-char/IME 2). Стоимость FFI: **median 21.4–29.7 µs, обычно 25–26 µs** (mean 26.1–32.3, p95 40–46 µs, min 20.7; JSON 206 B/вызов), adapter map 0.3–0.4 µs, `encode_key_ex` ~0.04 µs; 1000 клавиш/с ≈ 2.6% ядра — не блокер. (2) Свежий срез на `tadd` `1099118`: **`check.sh` total=177 pass=167 classified_diff=10 fail=0 chunk_split_ok=177** (без изменений vs S7-A); **`key_check.sh` total=400 match=222 diff_classified=178 fail=0** — S7-bit2 закрыл 3 из 5 `kitty-alternate-keys` (5→2), match +3 (219→222), whitelist и docs обновлены. (3) Финальный port-readiness чек-лист и рекомендация — ниже и §12.
- **Что НЕ доказано (границы эксперимента):** adapter-пилот покрывает 727 winit-like векторов, но не живой поток winit-событий (реальный IME/preedit/Compose, multi-event key repeat, `ModifiersChanged` рассинхрон, `PhysicalKey`-раскладки на не-Latin layout), не проверены macOS/Windows варианты OptionAsAlt/супер-клавиши, нет побайтового mouse-parity `mouse.rs` (S7) против `pkg/vt encode_mouse` (сделан только концептуальный разбор §9), Kitty graphics/Unicode placeholders, tmux -CC DCS, расширенные OSC (`OSC 4/9/10/11/12/52/1337/7501…`, clipboard), cold-restore (`restore_lines` ↔ `format_vt`/повторный `feed`), реальные PTY-потоки и fuzz, лимиты scrollback (5000 у `tadd-vt` vs 10000 строк / 1 GiB у `pkg/vt`), **perf/memory на больших потоках/scrollback** (бенч Sanguis-3 — только корпус 177 кейсов + JSON-дамп; feed-throughput отдельно не мерили), 80×24 интерактивная сессия с таймингом. Resize/reflow показывает, что `pkg/vt` функционально полнее, а S6-правки в `tadd` уже дают reflow — политика resize (reflow vs crop) и alt-экран всё ещё требуют решения в адаптере.
- **Цена замены в tadd:** `tadd-vt` — ~2k строк + тесты; демон и `tadd-proto`/`tadterm` завязаны на `Screen` (feed, row_text, text, take_responses, take_osc133, scrollback, restore_lines, resize, alt/title/cwd, synchronized_output, kitty_*). У `pkg/vt` есть аналоги почти для всего (`feed`, `row_text`, `scrollback_row_text`, `prompt_marks`, `format_vt/format_plain`, `resize`, `encode_*`, `style_at`, `cell`, `modes()`, `kitty_flags()`), но потребуется адаптер: `take_responses` ↔ события `Event.Reply`; `title/cwd` (нормализация OSC 7 URI и OSC 1); `restore_lines` ↔ `format_vt`/повторный `feed`; `scrollback_len` на alt; `cursor_shape`/`kitty_flags`; `take_osc133` ↔ `prompt_marks`. Ловушка API уже видна: `vt.Terminal.new(rows, cols)` против `tadd_vt::Screen::new(cols, rows)` (перепутанные порядки), `resize(rows, cols)` vs `resize(cols, rows)`, и `row_text` у `pkg/vt` сам не обрезает хвост (в дампере добавлен `trim_end`). Для `tadd-vt`-багов SGR 4:x/21/DEC 1048/DECOM/BCE адаптер должен либо использовать `pkg/vt` как есть (там xterm-поведение), либо явно документировать смену семантики. FFI-мост Sanguis-3 показывает, что адаптер может жить и как Rust-обёртка над Blood-cdylib (тот же C ABI, `Buf` + `sanguis_free`), а не только как порт исходников.
- **`taddctl` на Blood:** прототип `tadd-probe` (2 RPC, 219 строк + 85 тестов) работает с живым демоном без FFI. Полный `taddctl` — ~1.4k строк Rust, ~40 CLI-команд и ~20 RPC-методов; на Blood это механическая работа (`std.sys.Unix` + `std.json` + `@derive`), реалистичная оценка для `taddctl`-лайт — 1–1.5k строк, 1–2 недели, без принципиальных блокеров.
- **`tadd-mcp` на Blood:** ~1.5k строк Rust, 13 tools, 943 строки тестов; `pkg/mcp` + `pkg/mcp/stdio` есть, но в `pkg/README.md` помечен **early**; главный риск — зрелость/API-churn `pkg/mcp`.
- **Чего НЕ делать:** переносить `tadterm` (нужен `pkg/ui` → Vulkan + `wgpu-native` v29 + dev-пакеты; CPU-рендера нет) и ядро brev (язык-мишень сам pre-alpha). Ядро brev остаётся Rust.

**Финальный port-readiness чек-лист (Sanguis-5, к 稟-06):**
- [x] дифференциальный харнесс 177 кейсов (Sanguis-2): whole+bytewise, стили/ответы/scrollback/title/cwd/size; 0 FAIL
- [x] FFI cdylib-мост Blood→Rust проверен на полном корпусе: `sanguis_eval`/`sanguis_free`/`sanguis_abi_version`, 177/177 байт-в-байт whole+bytewise, 7 Rust-тестов, 4 Blood-теста
- [x] первичный perf/memory на корпусе N=20: ~1.8× медиана Blood standalone vs Rust dump (13 vs 7 ms), RSS ~7.3–7.6 MiB у всех, startup ~1.9–2.1 ms, FFI ~29 µs/вызов; сборки Blood 31–125 ms / cargo warm 42–44 ms
- [x] mouse/key инвентаризация: mouse — N/A в Sanguis-3 (у tadd не было encoder, pkg/vt superset), в S7-B mouse reporting добавлен в `tadterm` (`mouse.rs`), вердикт и план замены на `encode_mouse` — §9; key — API-сопоставимо, затем измерено в Sanguis-4 (§11)
- [x] **Key-encode parity-корпус (Sanguis-4/5)**: `pkg/vt encode_key` vs `tadterm/keys.rs` — 400 векторов; после S7 (`1099118`) **222 match / 178 classified_diff (14 классов) / 0 FAIL**; S7-bit2 закрыл 3/5 alternate-векторов; whitelist обновлён (§11)
- [x] **Key-adapter pilot (Sanguis-5, §12)**: `sanguis/key-adapter/` — 727 winit-like векторов, **399 match / 328 classified_diff (22 класса) / 0 FAIL**, FFI==CLI 727/727; 294 diff-ов сняты нормами адаптера/pkg/vt, 34 — 5 семантических решений; FFI **~26 µs/вызов** (median 21–30 µs, обычно 25–26), map 0.3–0.4 µs; вердикт: `tadterm/keys.rs` заменяем готовым адаптером (conditional ready)
- [x] **Свежий срез после S7 (tadd `1099118`, 0.8.0)**: `check.sh` — **167 PASS / 10 DIFF* / 0 FAIL, chunk_split 177/177**; `key_check.sh` — **222/178/0**; оба rc=0
- [ ] **Адаптер `tadd-vt` → `pkg/vt` по API (Screen-API shim)**: обёртка над ключевыми вызовами `Screen` (feed/row_text/text/take_responses/take_osc133/scrollback/restore_lines/resize/alt/title/cwd/synchronized_output/kitty_*) на `pkg/vt`; решить форму — Rust-адаптер поверх Blood-cdylib (`ffi-demo`/`key-adapter` как прототип) или порт исходников
- [ ] **Cold-restore equivalence**: `restore_lines` ↔ `format_vt`/повторный `feed` — побайтовое сравнение состояния экрана/scrollback/стилей/курсора после восстановления
- [ ] **Scrollback limits/carry-over**: политика лимитов (5000 у `tadd-vt` vs 10000/1 GiB у `pkg/vt`), перенос scrollback между проектами/панелями, поведение на alt-экране (`scrollback_while_alt_visible` — известный DIFF*)
- [ ] **Resize policy для alt-экрана и колеса**: зафиксировать семантику `resize_cursor_clamp_shrink`/`resize_alt_screen_behaviour` (DIFF*), реflow vs crop, совместимость с panes tadterm
- [ ] **PTY fuzz / oracle**: записанный PTY-корпус + фуззинг pkg/vt против xterm/tadd-vt, включая расширенные OSC, Kitty graphics/tmux -CC, если входят в объём порта
- [ ] **Big-stream perf/memory**: feed-throughput на больших потоках/scrollback (МБ/с), RSS, cold-restore, 80×24 интерактивная сессия
- [ ] **Замена `tadterm/keys.rs` на адаптер** (+ `mouse.rs` на `encode_mouse`, опционально): решить 5 семантических решений §12, прокинуть `super`/`Modes`/`OptionAsAlt.Both`, обновить unit-тесты `keys.rs`, выбрать форму поставки (cdylib FFI или порт `encode.blood`)
- [ ] **Mouse byte-parity** `tadterm/mouse.rs` (S7) против `pkg/vt encode_mouse` (если заменяем mouse-энкодер)
- [ ] после закрытия условий — решение 稟-06 (go/no-go), затем `taddctl`-лайт на Blood и опционально `tadd-mcp`

**Рекомендация shidouessa (Sanguis-5):**
- **GO (с условиями) на замену `tadterm/keys.rs`** адаптером `sanguis/key-adapter/` → `pkg/vt encode_key`: 693/727 (95.3%) векторов либо byte-identical с текущим tadterm (399), либо объяснены/разрешены нормами адаптера и pkg/vt (294); 0 FAIL; FFI ~26 µs/вызов; остаётся зафиксировать 5 семантических решений (34 вектора, 4.7%).
- **GO на перенос `tadd-vt` → `pkg/vt` — только после закрытия 6 условий:** Screen-API shim (1), cold-restore equivalence, scrollback limits/carry-over, resize policy alt screen, PTY fuzz/oracle, big-stream perf/memory (+ mouse byte-parity, если меняется `mouse.rs`). Текущие 167/10/0 и key-parity — необходимое, но недостаточное доказательство для свапа ядра.
- **NO-GO на «свап в один коммит»** без shim и перечисленных проверок: 10 известных DIFF* (resize/alt/scrollback) — это осознанные различия политики, их нельзя оставить нерешёнными в UI.

## 11. Key-parity: `tadterm` (Rust) против `pkg/vt encode_key` (Blood)

**Цель:** измерить побайтово, можно ли выкинуть `tadterm/keys.rs` и брать байты из `pkg/vt` (`vt.encode_key_into` / `Terminal.encode_key`). Харнесс — `sanguis/key-encode/` (Blood), `sanguis/key-encode-rust/` (Rust), `sanguis/key_parity.py`, `sanguis/key-expected-diffs.json`, `sanguis/key_check.sh`.

**Векторы.** `key_parity.py` детерминированно генерирует 400 JSONL-векторов `{id, key, mods, kitty_flags, event[, app_cursor]}`:
- `key`: `a A 1 space - [ ]` | `enter tab esc backspace delete insert home end pageup pagedown up down left right` | `f1..f12` (33 клавиши; `space` — `Key::Character(" ")`/`vt.Key.Char(32)` с `text=" "`, печатные несут `text = key`);
- `mods`: `none`, `shift`, `ctrl`, `alt`, `ctrl+alt`, `super`, `super+ctrl` (для печатных/именованных/стрелок/F-клавиш);
- `kitty_flags`: 0 (legacy) и битовые срезы 1,2,3,4,8,12,16,24 (disambiguate=1, events=2, alternate=4, report_all=8, report_text=16);
- `event`: `press` (матрица), `repeat`/`release` для flags 2/3; `app_cursor` для стрелок (3 вектора×2 модификатора).

Обе стороны используют одинаковую конфигурацию: `Modes.default()` (+ `app_cursor`, который в Blood выставляется через `Terminal` и `CSI ? 1 h`, потому что priv-поля `Modes` снаружи не собрать), `KittyFlags.from_bits(kitty_flags)`, **`OptionAsAlt.Both`** (Linux/xterm Alt-as-Meta; с дефолтным `.None` pkg/vt не шлёт ESC перед Alt-символом, и весь Alt-слой разошёлся бы конфигурационно). Rust зовёт `tadterm::keys::encode_key_ex(&Key, text, ctrl, alt, shift, app_cursor, kitty_flags, event_type)` — ту же функцию, что вызывает `app.rs`; `None` кодируется пустой hex-строкой.

**Результат (`bash sanguis/key_check.sh`, rc=0; свежий срез Sanguis-5 — `tadd` master `1099118` (S7 влит, 0.8.0), `tadterm/keys.rs` с bit2):**

```
key summary: {"total": 400, "match": 222, "diff_classified": 178, "fail": 0}
by mode/key group: kitty/arrow=23/34; kitty/char=61/94; kitty/fkey=18/34; kitty/named=58/64;
                   legacy/arrow=8/30; legacy/char=28/30; legacy/fkey=0/62; legacy/named=26/52
```

| Срез | векторов | match | diff* | match % |
|---|---:|---:|---:|---:|
| legacy (`kitty_flags=0`) | 174 | 62 | 112 | 35.6% |
| kitty (`kitty_flags!=0`) | 226 | 160 | 66 | 70.8% |
| **всего** | **400** | **222** | **178** | **55.5%** |

История: Sanguis-4 (worktree S7-B, до merge) — 219 match / 181 diff; после S7 (`1099118`) — **222 / 178**: bit2 закрыл 3 из 5 векторов `kitty-alternate-keys` (5→2), match +3. `key-expected-diffs.json` обновлён под новое поведение `kitty-alternate-keys`.

**14 классов расхождений (178 вектор; все в `key-expected-diffs.json`, FAIL = 0):**

| # | класс | n | суть |
|---|---|---:|---|
| 1 | `legacy-fkeys-dropped` | 60 | **баг/пробел tadterm:** `encode_key` в legacy-режиме возвращает `None` на F1..F12; pkg/vt шлёт SS3 `OP..OS` / `CSI 15~..24~` (+модификаторы) |
| 2 | `legacy-modified-nav` | 44 | **баг tadterm:** в legacy модификаторы Shift/Ctrl/Alt на стрелках/Home/End/PgUp/PgDn/Ins/Del игнорируются (Alt лишь префиксит ESC), app-cursor+Ctrl даёт `CSI OA`; pkg/vt — `CSI 1;5A`, `CSI 3;3~`, `CSI 1;3H`… |
| 3 | `kitty-report-all-nav` | 18 | **баг/семантика tadterm:** при REPORT_ALL стрелки/F-клавиши уходят Kitty-PUA `CSI 57352u`/`57364u`; pkg/vt держит legacy-формы `CSI A`/`CSI P` с модификаторами |
| 4 | `kitty-uppercase-key-code` | 15 | **баг tadterm:** в CSI-u для `'A'` шлётся код 65; pkg/vt нормализует ASCII uppercase к базовому 97 (`A`+shift → `CSI 97;2u`, с alt_keys — `97:65;2u`) |
| 5 | `tadterm-api-no-super` | 12 | **API gap:** у `encode_key_ex` нет параметра super; pkg/vt кодирует `KeyMods.super_key` (+8, xterm +8) |
| 6 | `kitty-ctrl-dropped` | 9 | **баг tadterm:** при `kitty_flags!=0` без DISAMBIGUATE/REPORT_ALL фолбэк в `encode_key(..., false, false, ...)` теряет Ctrl: Ctrl+a → `a` (pkg/vt `0x01`), Ctrl+Space → ` ` (pkg/vt `CSI 32;5u`) |
| 7 | `kitty-alternate-keys` | 2 | **S7-bit2 частично исправлен (было 5):** остались bit2-alone (`CSI 97:65;2u` у tadterm vs legacy `A` у pkg/vt) и REPORT_ALL\|ALTERNATE (`CSI 97;2u` vs `CSI 97:65;2u`); pkg/vt добавляет shifted/base только когда CSI-u уже triggered |
| 8 | `kitty-fkey-plain` | 5 | **расхождение семантики:** в kitty-режиме голый F1 — pkg/vt `CSI P`, tadterm legacy `SS3 OP` (F2..F4 аналогично) |
| 9 | `kitty-report-text` | 5 | **не реализовано в tadterm:** REPORT_TEXT (бит 4) — pkg/vt добавляет поле `;text` (`CSI 97;;97u`), tadterm бит игнорирует |
| 10 | `kitty-disambig-special` | 2 | факт pkg/vt: при DISAMBIGUATE без REPORT_ALL немодифицированный Enter остаётся `\r` (Tab/Backspace — аналогично); tadterm шлёт `CSI 13u` |
| 11 | `kitty-events-modified-special` | 2 | факт pkg/vt: EVENT_TYPES без DISAMBIGUATE поднимает модифицированный Enter до `CSI 13;2u`/`13;5u`; tadterm остаётся на `\r` |
| 12 | `legacy-ctrl-unmapped` | 2 | legacy Ctrl+`1`/Ctrl+`-`: pkg/vt падает в текст (`1`/`-`), tadterm возвращает `None` (дроп) |
| 13 | `legacy-ctrl-backspace` | 1 | legacy Ctrl+Backspace: pkg/vt `0x08`, tadterm `0x7f` |
| 14 | `legacy-shift-tab` | 1 | legacy Shift+Tab: pkg/vt backtab `CSI Z`, tadterm `\t` |

Итого: 13 классов (166 вектор) — баги/пробелы/семантика `tadterm/keys.rs`, 1 класс (12 вектор) — отсутствие super в API. Ни одного класса, где `pkg/vt` ломает ожидаемое поведение: его байты соответствуют `encode_tests.blood` (20 test-блоков) и xterm/kitty-семантике; `kitty-disambig-special`/`kitty-events-modified-special` — зафиксированная в тестах pkg/vt семантика гейтинга, её надо принять при замене (тесты `keys.rs` придётся обновить).

**Вердикт: можно ли заменить key-энкодер `tadterm` на `pkg/vt encode_key`?**
- **Да, для всех 14 классов поведение pkg/vt полное и покрывает tadterm** (включая super, REPORT_TEXT, alternate keys, модифицированные nav-клавиши, legacy F-клавиши). Готового «как есть» совпадения нет (222/400), но расхождения — не пробелы pkg/vt, а дефекты/ограничения tadterm; при замене функциональность только расширяется (F1–F12 в legacy перестают теряться, модификаторы на стрелках начинают работать, Shift+Tab/Ctrl+Backspace — как в xterm).
- **Что нужно как клей (тонкий адаптер, не энкодер):**
  1. `winit::keyboard::Key` + `text` + модификаторы → `vt.KeyEvent { key: vt.Key, mods: vt.KeyMods{shift,alt,ctrl,super_key,...}, action: .Press/.Repeat/.Release, text, shifted_key, base_layout_key }`. Для печатных winit отдаёт уже shifted-символ (`"A"` при Shift+a): pkg/vt сам нормализует код в CSI-u к 97 и берёт `text` для legacy — это совпадает с xterm; `shifted_key`/`base_layout_key` для alternate-keys можно заполнять из winit-физической клавиши (или оставить `None` — тогда pkg/vt сам выведет shifted для a–z).
  2. **Терминал-зависимые режимы:** `pkg/vt` берёт `modes`/`kitty` из `Terminal` (`Terminal.encode_key(ev, option_as_alt)` / `Terminal.modes()`/`kitty_flags()`), поэтому при порте `tadd-vt` на `vt.Terminal` отдельный проброс `f.kitty_flags`/`f.app_cursor_keys` из кадра больше не нужен (или адаптер строит `KeyEncodeConfig`, но `Modes` с priv-полями снаружи литералом не собрать — только `Terminal`/`Modes.default()`+сеттеры). Это находка харнесса: в Blood-пакете `app_cursor` пришлось выставлять через `Terminal.feed_str("\x1b[?1h")`.
  3. **`OptionAsAlt.Both` на Linux** (иначе дефолтный `.None` не шлёт ESC для Alt+символ — расхождение конфигурации, а не энкодера).
  4. `event_type` 1/2/3 → `KeyAction.Press/Repeat/Release`; `None` больше не нужен — pkg/vt возвращает пустой вывод только для подавленных событий (release без event_types и т.п.).
  5. Обновить вызовы в `tadterm/src/app.rs` и unit-тесты `keys.rs` (сейчас они фиксируют старые байты: legacy F-клавиши `None`, `Shift+Tab` = `\t`, `Ctrl+Backspace` = `0x7f`, `Up`+Ctrl = `CSI OA` в app-cursor).
- **Форма поставки:** либо Rust-адаптер поверх Blood-cdylib (как `ffi-demo`: один экспорт `sanguis_encode_key(json|bytes) -> bytes`, ~29 µs/вызов по Sanguis-3 — для keystroke-частоты с запасом), либо порт `encode.blood` (1589 строк, чистый Blood, `caps: []`). Key-часть после Sanguis-4 — **проверенный кандидат на замену**; mouse-часть (S7-B) — тот же путь через `encode_mouse` (§9).

## 12. Key-adapter pilot: winit-like → Blood `pkg/vt encode_key` (Sanguis-5)

**Цель:** доказать, что winit-слой `tadterm` (`crates/tadterm/src/keys.rs` + вызовы `encode_key_ex` в `app.rs`) заменяется на `pkg/vt encode_key` через тонкий адаптер, а не переписыванием энкодера. Всё лежит в `sanguis/key-adapter/` (`check.sh`, `README.md`, `key_adapter_parity.py`, `key-adapter-expected-diffs.json`):

| Компонент | Что делает |
|---|---|
| `key-adapter/blood-key/` | Blood-пакет `sanguis_key_adapter` (dep `vt`): расширенная схема вектора (`char:<cp>`, `text`, `mods` incl `super`, `shifted_key`/`base_layout_key`, `newline_mode`, `modify_other_keys`, `option_as_alt`, `app_cursor`), CLI (JSONL→`{id,hex}`) и cdylib C ABI (`sanguis_abi_version`, `sanguis_encode_key`, `sanguis_key_adapter_free`, header `sanguis_key_adapter.h`); 5 Blood-тестов |
| `key-adapter/adapter-rust/` | zero-dependency Rust-крейт: winit-like JSONL → adapter-params JSON (`--map`) / per-vector FFI в `libsanguiskeyadapter.so` (`--ffi`) / `--bench N`; 6 unit-тестов; линкуется с Blood-cdylib через `build.rs` (rpath) |
| `key-adapter/baseline-rust/` | baseline: те же векторы → `winit::keyboard::Key` + `text` → `tadterm::keys::encode_key_ex` ровно как в `app.rs` (path-dep на read-only `tadd`, без super/mode/layout параметров); 3 теста |
| `key-adapter/key_adapter_parity.py` | детерминированный генератор 727 winit-like векторов, прогон всех трёх путей, побайтовое сравнение, классификация всех diff-ов, `out/key-adapter-summary.json` |

**Winit-like схема входа (JSONL):**
```json
{"id":"0301-a|none|k0|repeat","logical_key":"a","text":"a",
 "shift":false,"ctrl":false,"alt":false,"super":false,
 "repeat":true,"release":false,
 "kitty_flags":0,"app_cursor":false,
 "newline_mode":false,"modify_other_keys":0,"option_as_alt":"both"}
```
- `logical_key`: winit `Key::Character` (один скаляр, уже shifted раскладкой: `A`+shift, `!`+shift, `ж`+ctrl, `€`) или named: `enter tab esc backspace delete insert home end pageup pagedown up down left right f1..f12 space`.
- `text`: `string | null` (winit `KeyEvent.text`, `null` = dead key/composing); `shift/ctrl/alt/super`, `repeat/release` (winit `event.repeat` / `state==Released`).
- Снимок режимов: `kitty_flags` (0..31), `app_cursor`, опц. `newline_mode`, `modify_other_keys` (0/1/2), `option_as_alt` (`none|left|right|both`, default `both`).
- Опционально layout-данные с физической клавиши winit: `shifted_key`, `base_layout_key` (коды codepoint).

**Нормы адаптера (вся склейка, ~40 строк логики):** (1) одно-скалярный `logical_key` → `vt.Key.Char(cp)` (`char:<cp>`), код не меняется — pkg/vt сам нормализует ASCII uppercase к базовому CSI-u коду; named → 1:1; `NamedKey::Space` → `vt.Key.Char(32)`; (2) модификаторы → `vt.KeyMods{shift,alt,ctrl,super_key}` (super пробрасывается; в `ModifyOtherKeys.Other/All` super участвует в xterm 27;mods;code~); (3) `text` как есть (`None`→`""`), `repeat/release` → `KeyAction.Repeat/Release`; (4) режимы → `vt.KeyEncodeConfig{modes, kitty, option_as_alt}`, `Modes` собирается через scratch-`Terminal` feed (`CSI ?1h`, `CSI 20h`, `CSI >4;1m|2m`) из-за priv-полей; (5) `OptionAsAlt.Both` по умолчанию (Linux Alt-as-Meta, как tadterm); (6) `shifted_key`/`base_layout_key` пробрасываются, если хост их дал.

**Векторная матрица (727):** printable+Unicode/Cyrillic/upper/shift-punct × 9 наборов модификаторов; control-byte `text`; `text=None` dead-key; NamedKey::Space; named/nav 14×6; F1..F12×5; legacy app-cursor; legacy repeat/release; kitty-флаги `1,2,3,4,8,12,16,24` × 9 клавиш × 4 модификатора + super-подмножество + kitty repeat/release; `newline_mode`/`modifyOtherKeys` 1/2/`option_as_alt` none/left/right/both/app_cursor+kitty; `shifted_key`/`base_layout_key` + shifted punctuation; multi-scalar logical/text (IME).

**Результат (`bash sanguis/key-adapter/check.sh`, rc=0):**
```
adapter vectors: 727  match: 399  diff_classified: 328  fail: 0
by engine mode: kitty=252/390; legacy=147/337
by mode/key group: kitty/arrow=34/58; kitty/char=97/156; kitty/fkey=23/46; kitty/named=71/92; kitty/space=27/38;
                   legacy/arrow=10/45; legacy/char=93/142; legacy/fkey=2/66; legacy/named=34/74; legacy/space=8/10
FFI vs Blood CLI byte-identical: 727/727
```

| Срез | векторов | match | diff* | match % |
|---|---:|---:|---:|---:|
| legacy (`kitty_flags=0`) | 337 | 147 | 190 | 43.6% |
| kitty (`kitty_flags!=0`) | 390 | 252 | 138 | 64.6% |
| **всего** | **727** | **399** | **328** | **54.9%** |

**Разрешение 328 расхождений (22 объявленных класса, 0 FAIL):**

| Категория | n | классы (n) | смысл |
|---|---:|---|---|
| `super-support` | 44 | `tadterm-api-no-super` (44) | адаптер прокидывает super в `KeyMods`; в tadterm API его нет |
| `legacy-gaps` | 130 | fkeys 60, modified-nav 49, ctrl-unmapped 11, repeat-dropped 8, ctrl-bs 1, shift-tab 1 | legacy-пробелы/баги tadterm, pkg/vt кодирует по xterm |
| `kitty-rules` | 100 | mods-dropped 36, report-all-nav 30, uppercase 15, report-text 8, fkey-plain 5, disambig-special 3, alternate-keys 2, events-modified-special 1 | правила kitty-энкодера pkg/vt (в т.ч. fallback сохраняет Ctrl/Alt) |
| `mode-extensions` | 14 | `tadterm-mode-api` (14) | newline_mode (CRLF), modifyOtherKeys (CSI 27;m;c~), option_as_alt none/left/right |
| `layout-extensions` | 6 | `tadterm-no-layout-fields` (6) | shifted_key/base_layout_key → `CSI 97:65:97;2u` |
| `semantic-decision` | 34 | Cyrillic Ctrl 13, text=None 13, EVENT_TYPES unmodified Enter 4, disambig Shift+Space 2, multi-char/IME 2 | **не «исправлено» автоматически — нужно решение продукта** |

Итог: **693/727 (95.3%)** либо byte-identical с текущим tadterm (399), либо снято нормами адаптера/pkg/vt (294); **34/727 (4.7%)** — 5 семантических решений. Ни одного FAIL; FFI-путь байт-в-байт равен CLI на всех 727 векторах.

**5 семантических решений (остаются, требуют явного выбора):**
1. **Cyrillic Ctrl (13):** tadterm маппит кириллицу в control-коды по алфавиту (Ctrl+ж → `0x07`); pkg/vt умеет только ASCII control mapping и падает в UTF-8 текст (`ж`). Вариант: адаптер pre-map'ит кириллицу перед вызовом pkg/vt (сохранить поведение tadd) или принять xterm-поведение. Для ru-раскладки это осознанная регрессия/фича — решить явно.
2. **`text=None` на Character (13):** dead key/composing: pkg/vt падает в codepoint ключа (`a`), tadterm возвращает `None` (дроп). Адаптер должен либо подавлять при compose/dead, либо явно принять fallback.
3. **EVENT_TYPES unmodified Enter repeat/release (4):** pkg/vt при одном бите 2 держит legacy CR на repeat и дропает release; tadterm шлёт `CSI 13;1:2u`/`13;1:3u`. Гейтинг pkg/vt зафиксирован в его тестах; при строгом kitty-соответствии — вопрос upstream.
4. **DISAMBIGUATE + Shift+Space (2):** pkg/vt оставляет текстовый пробел, tadterm шлёт `CSI 32;2u`.
5. **Multi-char logical/text (IME/paste-like, 2):** tadterm форвардит text-байты; pkg/vt берёт первый скаляр и при REPORT_ALL шлёт CSI-u. Реальный адаптер должен уводить IME-commit/многосимвольный текст в text/paste путь до энкодера.

**Legacy shift / fish workaround, keypad, app modes:** для обычного Shift+printable в legacy и в DISAMBIGUATE-only обе стороны остаются на UTF-8 тексте (эти 399 match включают такие векторы); fish-совместимость не ломается. Отличия только на REPORT_ALL/REPORT_TEXT/alternate/kitty-fallback. Shifted punctuation при `ALTERNATE_KEYS` не имеет base-layout кода из winit logical key (`!`, `_`, `Ж`): pkg/vt остаётся на legacy (или выводит shifted только для a–z); адаптер может заполнить `base_layout_key` из `PhysicalKey`. Keypad: в winit-like логической схеме нет Numpad-варианта; `pkg/vt` поддерживает `vt.Key.Keypad` и `modes.app_keypad`, у tadterm этого нет вообще — если нужно, адаптер маппит `PhysicalKey::Code(Numpad*)` в `Keypad` (вне пилота, отмечено как gap). App cursor: 10/45 legacy arrow-match, остальное — `legacy-modified-nav` как и раньше; app_cursor выставляется в `Modes` через `CSI ?1h`.

**Стоимость (эта машина, тёплый кэш, 20k/50k вызовов; bench в `check.sh`):**

| Путь | median | mean | p95 | min | max |
|---|---:|---:|---:|---:|---:|
| FFI cdylib (`sanguis_encode_key`, JSON 206 B/вызов) | **21.4–29.7 µs**, обычно 25–26 µs (6 прогонов 20k/50k) | 26.1–32.3 µs | 40–46 µs | 20.7 µs | 255–356 µs (scheduler spikes) |
| adapter map (Rust, без FFI) | 0.29–0.40 µs | 0.35–0.39 µs | — | — | — |
| `tadterm::keys::encode_key_ex` (baseline) | 0.03–0.04 µs | 0.034–0.045 µs | 0.04–0.06 µs | 0.02–0.03 µs | 5.4–12.6 µs |

FFI в ~650× медленнее прямого вызова, но абсолютно дёшево: 1000 клавиш/с ≈ 26 мс/с ≈ 2.6% одного ядра, 100 клавиш/с — 0.26%. Один cdylib `libsanguiskeyadapter.so` 1.21 MB; адаптер 555 KB; baseline 1.07 MB. При желании JSON-ABI можно заменить компактной бинарной структурой (206 B/вызов JSON — основной оверхед) или портировать `encode.blood` (1589 строк); для свапа это не блокер.

**Чек-лист миграции `tadterm` (файлы/риски):**
1. `crates/tadterm/src/app.rs::on_key` — заменить оба вызова `encode_key_ex` (press ~1488, release ~1348) на адаптер; `is_prefix_key`/`prefix_command`/`PrefixCmd`/`is_modifier_key` оставить в `keys.rs` (canvas-хоткеи и префикс Ctrl+B — не энкодер). Перехват F1/F2 (fit_all/present) остаётся в `app.rs` до энкодера — F1/F2 в PTY не уходят, как и сейчас.
2. Прокинуть `st.mods.super_key()` в `KeyMods`; решить, являются ли Super-комбинации локальными хоткеями (сейчас не обрабатываются) или уходят приложению.
3. Режимы: пока `tadd-vt` не заменён — брать `f.kitty_flags`/`f.app_cursor_keys` из кадра (+ добавить `newline_mode`/`modify_other_keys`/`option_as_alt` в `Frame`, если нужно); после свапа на `vt.Terminal` — `t.modes()`/`t.kitty_flags()` и `t.encode_key(ev, OptionAsAlt.Both)` без проброса из кадра.
4. `OptionAsAlt.Both` на Linux; для macOS (если tadd туда собирается) — конфиг Left/Right/Both, поведение не проверялось.
5. IME/preedit: многосимвольный `text`/composing уводить в text-commit/paste путь, не в key-энкодер; `text=None` dead-key — политика п.2 семантики.
6. Зафиксировать 5 семантических решений (см. выше) и переписать unit-тесты `keys.rs` (строки ~547–776 фиксируют старые байты: legacy F-клавиши `None`, Shift+Tab=`\t`, Ctrl+Backspace=`0x7f`, app-cursor+Ctrl=`CSI OA`, uppercase `65`, PUA в REPORT_ALL).
7. Форма поставки: один cdylib для всего входа (`encode_key/mouse/paste/focus/resize/color_scheme`) при свапе `Terminal`, либо порт `encode.blood`. Для key-пилота FFI ~26 µs/вызов — с запасом.
8. Риски: FFI/упаковка `.so`/rpath проверена только на Linux x86-64 (macOS/Windows не тестировались); граница trap в cdylib (нулевой `Buf` + `blood_last_trap_code/message`, как в `ffi-demo`/адаптере); владение malloc/free; экранирование/UTF-16 surrogate-пары в JSON-парсере покрыты тестами; вызовы с UI-потока (без потокобезопасности Blood-cdylib); при бинарной ABI — помнить о выравнивании/размере `Buf` (16 B, static_assert в заголовке).

**Вердикт Sanguis-5:** key-слой **READY to replace (conditional)** — адаптер тонкий, 95.3% векторов match или объяснены нормами, 0 FAIL, FFI байт-идентичен и дёшев; условия: принять/закрыть 5 семантических решений, обновить тесты `keys.rs`, решить форму поставки (cdylib vs порт). Рекомендация: менять `keys.rs` на адаптер в рамках свапа `tadd-vt` → `pkg/vt` (или раньше — он самодостаточен), после закрытия условий §10.

## 13. Воспроизведение

```sh
export PATH="$HOME/.local/bin:$PATH"   # blood 0.0.23
cd /home/lain/.hermes/profiles/libraressa/workspace/repos/brev-sanguis/sanguis
bash check.sh
# ожидаемо (S7 влит, tadd-vt 0.8.0, master 1099118): total=177 pass=167 classified_diff=10 fail=0 chunk_split_ok=177 chunk_split_fail=0
# фактически (Sanguis-5, tadd master 1099118): total=177 pass=167 classified_diff=10 fail=0 chunk_split_ok=177 (rc=0)
# история среза: Sanguis-2 43 DIFF* -> S5 22 (155 PASS) -> S6 17 (160 PASS) -> S7-A 10 (167 PASS) -> S7 merge 10 (167 PASS)

# Sanguis-5 key-parity (Blood pkg/vt encode_key vs Rust tadterm::keys, после S7):
bash key_check.sh
# key summary: {"total": 400, "match": 222, "diff_classified": 178, "fail": 0}   (rc=0)
# история: Sanguis-4 (S7-B worktree) 219/181 -> Sanguis-5 (1099118, S7 bit2) 222/178 (kitty-alternate-keys 5->2)

# Sanguis-5 key-adapter pilot (winit-like -> adapter -> pkg/vt vs tadterm):
bash key-adapter/check.sh
# adapter vectors: 727  match: 399  diff_classified: 328  fail: 0
# FFI vs Blood CLI byte-identical: 727/727
# bench: FFI median ~26 µs/call, adapter map ~0.35 µs, tadterm encode_key_ex ~0.04 µs

# Sanguis-3 FFI demo:
(cd ffi-demo/blood-vt-ffi && blood check && blood test && \
    blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so)
(cd ffi-demo/rust-caller && cargo test && cargo build --release)
ffi-demo/rust-caller/target/release/sanguis-rust-caller out/corpus.json > out/ffi.jsonl
cmp out/ffi.jsonl out/blood.jsonl                # BYTE-IDENTICAL, 74,183 B
bash bench.sh 20
```
