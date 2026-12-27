# Sanguis — pilot «Brev in Sanguinem»: differential-харнесс `pkg/vt` (Blood) против `tadd-vt` (Rust)

Дата: 2026-12-27. Ветка: `sanguis` (worktree `brev-sanguis`, от `b561313` master brev). Sanguis-2 — расширение пилота; Sanguis-3 — FFI-мост (cdylib) Blood→Rust, perf/memory, mouse/key.
Окружение: Linux x86-64, `blood 0.0.23 (#304e45c1, store vintage #ce5d0f30)`, `rustc/cargo 1.99.0`.
`tadd-vt` берётся path-зависимостью из рабочей копии `/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd` — на момент прогона Sanguis-2 её HEAD `7ded6c6`, crate `tadd-vt 0.5.0` (во время работы версия в рабочем дереве поднялась с 0.4.0; сравнение идёт с текущим деревом `tadd`). Во время Sanguis-3 в `tadd` влит S6 (reflow при resize, `tadd-vt 0.7.0`): после этого `check.sh` даёт **160 PASS / 17 DIFF*** — 5 из 9 resize/reflow-кейсов перешли в PASS, whitelist сокращён 22 → 17; см. раздел 8 и раздел 10 про reflow-политику.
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
| `expected-diffs.json` | whitelist 17 ожидаемых расхождений с типом и обоснованием |
| `check.sh` | одну команду: собрать оба, слить корпуса, прогнать whole+bytewise, сравнить, напечатать тайминги/размеры бинарей |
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

`bash sanguis/check.sh` → rc=0, полная сводка:

```
sanguis summary: total=177 pass=160 classified_diff=17 fail=0 chunk_split_ok=177 chunk_split_fail=0
```

- **177 кейсов** = `corpus/cases.json` 168 (старые 65 сохранены по именам + 103 новых) + `corpus/resize-cases.json` 9.
- **160 PASS** — все сравниваемые поля совпали (после нормализации JSON).
- **17 DIFF*** — все классифицированы в `expected-diffs.json` с `kind` + `why`; `WARN` об устаревших записях нет.
- **Upd (после S6 reflow):** 5 из 9 resize/reflow-кейсов (`resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_height_shrink_to_2`, `resize_wide_reflow_shrink_to_3`) перешли в PASS; в whitelist из resize-темы остались `resize_cursor_clamp_shrink` и `resize_alt_screen_behaviour` (семантика alt/курсора).
- **Upd (после фиксов в tadd-vt):** 21 кейс из разобранных ниже исправлен в `tadd-vt` и стал PASS: SGR `4:x` (6), SGR 21, SGR out-of-range, BCE (7), 1048, DECOM, OSC 1, HTS, TBC (2). Итог после фиксов паритета: 155 PASS / 22 DIFF*; после S6 reflow — **160 PASS / 17 DIFF* / 0 FAIL**. Таблица категорий ниже отражает срез до фиксов.
- **0 FAIL** — неклассифицированных расхождений нет; ошибок/падений одного из дамперов нет.
- **chunk_split: 177/177 кейсов OK на обоих движках** (354 проверки «движок × кейс»: whole == bytewise) — на этом корпусе оба парсера устойчивы к побайтовой подаче (включая UTF-8, CSI/OSC/DCS-последовательности, разрезы escape-последовательностей и многобайтовых символов).

### Категории корпуса (кратко)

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

## 3. Разбор расхождений (срез Sanguis-2: 43 DIFF* до фиксов → 22 после фиксов → 17 после S6 reflow)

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

Пограничные семантические расхождения (не обязательно «баги», но важны для адаптера): `decawm_toggle_midline` (pending-wrap через DECAWM toggle), `sgr_empty_params_trailing` (хвостовой пустой параметр SGR), `rep_many_clamps` (кламп REP), `ris_clears_title_cwd` (RIS и метаданные), `osc7_cwd_file_uri` (API cwd), `scrollback_while_alt_visible` (API scrollback_len), resize-поведение (`resize_alt_screen_behaviour`, height shrink).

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

**Что есть в `tadd-vt` (Rust, 0.6.0 в рабочем дереве S6):**
- Исходящих энкодеров **нет вообще**: в `crates/tadd-vt/src/lib.rs` нет `encode_key`/`encode_mouse` (grep пуст). Есть только состояние: `pub fn mouse_mode(&self) -> u16` (lib.rs:2025; биты 1000/1002/1003/1006 ставятся в `apply_dec_mode`, lib.rs:1342–1345) и `pub fn kitty_flags(&self) -> u16` (lib.rs:2052; `kitty_stack`/push/pop/set в lib.rs:1042–1102, ответ `\x1b[?{flags}u` на query в lib.rs:1102).
- Эквивалент ключей живёт в UI-клиенте `tadd`: `crates/tadterm/src/keys.rs` — `encode_key` (legacy, строка 106) и `encode_key_ex` (Kitty, строка 330) с константами `KITTY_DISAMBIGUATE=1`, `KITTY_REPORT_EVENTS=2`, `KITTY_ALTERNATE_KEYS=4`, `KITTY_ALL_KEYS=8` (строки 211–214; бита `REPORT_TEXT` нет), вызывается из `tadterm/src/app.rs:1171,1311` с `f.kitty_flags`/`f.app_cursor_keys` из кадра. Mouse: в `tadterm` **нет энкодера mouse-отчётов в PTY** — `on_mouse_press`/`on_mouse_release`/`on_wheel` (app.rs:1468/1606/1759) это только canvas/pane UI (выбор/перетаскивание/колесо над канвасом); `mouse_mode()` в `tadterm` не вызывается вовсе (только тесты `tadd-vt/tests/vt_tests.rs:626–636, 826`).

**Вердикт по паритету:**
- **Mouse reporting — N/A (у tadd нет реализации для сравнения).** `pkg/vt` — строгий superset: полный энкодер (X10/UTF-8/SGR/URXVT/SgrPixel, tracking-фильтры, alt-scroll) + тесты в `encode_tests.blood`. Для порта `tadd-vt → pkg/vt` это не «паритет», а **новая функциональность** (tadterm сейчас вообще не форвардит мышь в PTY).
- **Key encoding — сопоставимо по назначению, но поверхность разная.** У tadd: legacy + частичный Kitty (disambiguate/events/all/alternate, без report_text; только winit-события в клиенте). У `pkg/vt`: терминал-зависимый энкодер шире (win32-input, modifyOtherKeys, report_text, option_as_alt L/R/Both, keypad, base/shifted layout keys, keypad Begin/F1–F24 и т.п.) + paste/focus/resize/color-scheme. **Побайтовый parity-прогон ключей в Sanguis-3 не делался** — это отдельный маленький корпус (key × mods × kitty flags × режимы) против `tadterm/keys.rs`; на данный момент классифицируем как «API-сопоставимо, parity не измерен».
- Влияние на адаптер: при переносе `tadd-vt` на `pkg/vt` кодирование ввода логично брать из `pkg/vt` (`Terminal.encode_key/mouse/paste/focus/resize/color-scheme`), а `tadterm/keys.rs` либо заменить вызовами `pkg/vt` (через адаптер/FFI), либо оставить как есть и сравнить на encode-корпусе; mouse-отчёты станут доступны как новая фича tadterm.

## 10. Честный вердикт и 稟-06

**Контекст 稟-06:** «порт `tadd-vt` → `pkg/vt` — после mouse/key, perf и адаптера». Sanguis-3 закрывает доказательную часть по FFI/perf/mouse-key; решение о порте ещё не принято — остаётся адаптер и reflow-политика после S6.

**Можно ли ставить `pkg/vt` на место `tadd-vt`?** По расширенному харнессу — да, это убедительная замена для ядра экрана: схема теперь шире, а все расхождения либо в пользу `pkg/vt` (xterm-семантика), либо честно объяснены как известные ограничения/API-различия.

- **Что доказано теперь:** на **177 кейсах** (включая 65 старых, 103 новых и 9 resize; сетки 3×1…80×24) `pkg/vt` совпал с `tadd-vt` в **160** случаях; **17** расхождений классифицированы, **0 FAIL** (после исправления в tadd-vt 21 отклонения по паритету и 5 reflow-кейсов в S6), ошибок/падений `pkg/vt` нет. Сравниваются уже не только `text/cursor/alt`, но и **стили** (RLE по строкам: bold/dim/italic/underline 0..5/strike/reverse/fg/bg в `default|i:N|rgb:RRGGBB`), **ответы** на запросы (DA1/DA2/DSR/CPR/kitty), **scrollback** (длина + хвост из 8 строк), **title**, **cwd**, **size**, а также **chunk-split инвариантность** (177/177 на обоих движках). Покрыты SGR 16/256/truecolor + комбинации + все 4:x, BCE, scroll regions/SU/SD/IL/DL, HTS/TBC, alt 1047/1048/1049 и cursor modes (включая DECOM), OSC 0/1/2/7/133, RIS/DECSTR, wide/CJK/combining/emoji/ZWJ, длинные переносы, C0/C1/REP, DA/DSR/CPR/kitty-запросы, scrollback tail, resize/reflow. `pkg/vt` — pure Blood, `caps: []`, ноль FFI, бинарь 1.37 MB, линкуется только с libc; собирается и проверяется без единой правки кода. Он покрывает заметно больше заявленного (BCE, DEC graphics, HTS/TBC, graphemes, DECOM, reflow, prompt marks, Kitty, tmux -CC, HTML-экспорт, zstd-сжатие scrollback).
- **Что найдено в `tadd-vt`:** 6 новых багов/отклонений по стилям/метаданным/режимам (SGR 4:x off-by-one, SGR 21, DEC 1048, DECOM, OSC 1, out-of-range SGR) + пробелы BCE/HTS/TBC + семантические расхождения (DA-списки, trailing empty SGR, DECAWM pending-wrap, REP clamp, RIS metadata, OSC 7 raw URI vs path, scrollback_len на alt, resize без reflow/особенности height shrink/alt). Ни один не чинился в `tadd`. **Upd Sanguis-3:** в рабочем дереве `tadd` (S6, uncommitted, `tadd-vt 0.6.0`) появился reflow: `bash sanguis/check.sh` теперь даёт `total=177 pass=160 classified_diff=17 fail=0 chunk_split_ok=177` (rc=0), 5 reflow-кейсов из whitelist стали PASS (`resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_height_shrink_to_2`, `resize_wide_reflow_shrink_to_3` — comparer печатает WARN об устаревших записях); оставшиеся resize-диффы — `resize_cursor_clamp_shrink`, `resize_alt_screen_behaviour` и др. Это срез движущегося дерева, финально перепроверить после коммита S6.
- **Что добавлено в Sanguis-3 (FFI/perf/mouse-key):** (1) `pkg/vt` собран как `cdylib` (`libsanguisvt.so`, 1,319,648 B) с C ABI (`sanguis_eval`/`sanguis_free`/`sanguis_abi_version`, заголовок `sanguis_vt.h`) и вызван из standalone Rust-крейта: **177/177 whole и 177/177 bytewise байт-в-байт совпадают с `blood-vt`**, 7 Rust-тестов + 4 Blood-теста; (2) perf/memory на корпусе N=20: rust-dump 7.0 ms медиана / 7,448 KiB RSS, blood-vt 13.0 ms / 7,524 KiB, rust-caller (через `.so`) 15.0 ms / 7,596 KiB; startup ~1.94–2.14 ms; FFI per-call ~29 µs медиана (JSON-вход/выход + malloc/free); (3) mouse/key: у `tadd-vt`/`tadd` нет mouse-report энкодера (pkg/vt — superset, N/A), key-энкодер живёт в `tadterm/keys.rs` (legacy + частичный Kitty); побайтовый key-parity не мерился. Детали — разделы 7–9.
- **Что НЕ доказано (границы эксперимента):** побайтовый parity key-кодирования `pkg/vt encode_key` против `tadterm/keys.rs`; Kitty graphics/Unicode placeholders, tmux -CC DCS, расширенные OSC (`OSC 4/9/10/11/12/52/1337/7501…`, clipboard), cold-restore (`restore_lines` ↔ `format_vt`/повторный `feed`), реальные PTY-потоки и fuzz, лимиты scrollback (5000 у `tadd-vt` vs 10000 строк / 1 GiB у `pkg/vt`), **perf/memory на больших потоках/scrollback** (бенч Sanguis-3 — только корпус 177 кейсов + JSON-дамп; feed-throughput отдельно не мерили), 80×24 интерактивная сессия с таймингом. Resize/reflow показывает, что `pkg/vt` функционально полнее, а S6-правки в `tadd` уже дают reflow — политика resize (reflow vs crop) и alt-экран всё ещё требуют решения в адаптере.
- **Цена замены в tadd:** `tadd-vt` — ~2k строк + тесты; демон и `tadd-proto`/`tadterm` завязаны на `Screen` (feed, row_text, text, take_responses, take_osc133, scrollback, restore_lines, resize, alt/title/cwd, synchronized_output, kitty_*). У `pkg/vt` есть аналоги почти для всего (`feed`, `row_text`, `scrollback_row_text`, `prompt_marks`, `format_vt/format_plain`, `resize`, `encode_*`, `style_at`, `cell`, `modes()`, `kitty_flags()`), но потребуется адаптер: `take_responses` ↔ события `Event.Reply`; `title/cwd` (нормализация OSC 7 URI и OSC 1); `restore_lines` ↔ `format_vt`/повторный `feed`; `scrollback_len` на alt; `cursor_shape`/`kitty_flags`; `take_osc133` ↔ `prompt_marks`. Ловушка API уже видна: `vt.Terminal.new(rows, cols)` против `tadd_vt::Screen::new(cols, rows)` (перепутанные порядки), `resize(rows, cols)` vs `resize(cols, rows)`, и `row_text` у `pkg/vt` сам не обрезает хвост (в дампере добавлен `trim_end`). Для `tadd-vt`-багов SGR 4:x/21/DEC 1048/DECOM/BCE адаптер должен либо использовать `pkg/vt` как есть (там xterm-поведение), либо явно документировать смену семантики. FFI-мост Sanguis-3 показывает, что адаптер может жить и как Rust-обёртка над Blood-cdylib (тот же C ABI, `Buf` + `sanguis_free`), а не только как порт исходников.
- **`taddctl` на Blood:** прототип `tadd-probe` (2 RPC, 219 строк + 85 тестов) работает с живым демоном без FFI. Полный `taddctl` — ~1.4k строк Rust, ~40 CLI-команд и ~20 RPC-методов; на Blood это механическая работа (`std.sys.Unix` + `std.json` + `@derive`), реалистичная оценка для `taddctl`-лайт — 1–1.5k строк, 1–2 недели, без принципиальных блокеров.
- **`tadd-mcp` на Blood:** ~1.5k строк Rust, 13 tools, 943 строки тестов; `pkg/mcp` + `pkg/mcp/stdio` есть, но в `pkg/README.md` помечен **early**; главный риск — зрелость/API-churn `pkg/mcp`.
- **Чего НЕ делать:** переносить `tadterm` (нужен `pkg/ui` → Vulkan + `wgpu-native` v29 + dev-пакеты; CPU-рендера нет) и ядро brev (язык-мишень сам pre-alpha). Ядро brev остаётся Rust.

**Чек-лист до решения о порте (稟-06):**
- [x] дифференциальный харнесс 177 кейсов (Sanguis-2): whole+bytewise, стили/ответы/scrollback/title/cwd/size; 0 FAIL
- [x] FFI cdylib-мост Blood→Rust проверен на полном корпусе: `sanguis_eval`/`sanguis_free`/`sanguis_abi_version`, 177/177 байт-в-байт whole+bytewise, 7 Rust-тестов, 4 Blood-теста
- [x] первичный perf/memory на корпусе N=20: ~1.8× медиана Blood standalone vs Rust dump (13 vs 7 ms), RSS ~7.3–7.6 MiB у всех, startup ~1.9–2.1 ms, FFI ~29 µs/вызов; сборки Blood 31–125 ms / cargo warm 42–44 ms
- [x] mouse/key инвентаризация: mouse — N/A (у tadd нет encoder, pkg/vt superset); key — API-сопоставимо (pkg/vt шире), побайтовый parity не измерен
- [ ] **Адаптер `tadd-vt` → `pkg/vt` по API** (ветка `tadd`): обёртка над ключевыми вызовами `Screen` (feed/row_text/text/take_responses/take_osc133/scrollback/restore_lines/resize/alt/title/cwd/synchronized_output/kitty_*) на `pkg/vt`; решить форму — Rust-адаптер поверх Blood-cdylib (`ffi-demo` как прототип) или порт исходников
- [ ] **Key-encode parity-корпус** (key × mods × kitty flags × режимы) `pkg/vt encode_key` vs `tadterm/keys.rs` (`encode_key`/`encode_key_ex`), + mouse-отчёты как новая фича (тестовый набор `encode_tests.blood` уже есть)
- [ ] **Reflow-политика:** `tadd-vt` получает reflow в S6 параллельно — «будет проверено после S6»: перезапустить `check.sh` на закоммиченном S6 (ожидаемо 5 reflow-кейсов PASS и чистку `expected-diffs.json` от устаревших записей), затем зафиксировать политику reflow vs crop и alt-экрана для адаптера
- [ ] **Perf/memory на больших потоках/scrollback** + feed-throughput бенч (не только JSON-дамп корпуса), записанный PTY-корпус и fuzz; расширенные OSC/Kitty graphics/tmux -CC — если входят в объём порта
- [ ] после этого — решение по 稟-06; затем `taddctl`-лайт на Blood и, опционально, `tadd-mcp`

## 11. Воспроизведение

```sh
export PATH="$HOME/.local/bin:$PATH"   # blood 0.0.23
cd /home/lain/.hermes/profiles/libraressa/workspace/repos/brev-sanguis/sanguis
bash check.sh
# ожидаемо (после S6 reflow, tadd-vt 0.7.0): total=177 pass=160 classified_diff=17 fail=0 chunk_split_ok=177 chunk_split_fail=0
# фактически (Sanguis-3, tadd-vt 0.6.0 S6 uncommitted): total=177 pass=160 classified_diff=17 fail=0 chunk_split_ok=177 (rc=0, 5 WARN устаревших whitelist-записей)

# Sanguis-3 FFI demo:
(cd ffi-demo/blood-vt-ffi && blood check && blood test && \
    blood build blood_vt_ffi.sanguis_abi_version --emit cdylib --emit-header sanguis_vt.h -o libsanguisvt.so)
(cd ffi-demo/rust-caller && cargo test && cargo build --release)
ffi-demo/rust-caller/target/release/sanguis-rust-caller out/corpus.json > out/ffi.jsonl
cmp out/ffi.jsonl out/blood.jsonl                # BYTE-IDENTICAL, 74,183 B
bash bench.sh 20
```
