# Sanguis — pilot «Brev in Sanguinem»: differential-харнесс `pkg/vt` (Blood) против `tadd-vt` (Rust)

Дата: 2026-12-27. Ветка: `sanguis` (worktree `brev-sanguis`, от `b561313` master brev). Sanguis-2 — расширение пилота.
Окружение: Linux x86-64, `blood 0.0.23 (#304e45c1, store vintage #ce5d0f30)`, `rustc/cargo 1.99.0`.
`tadd-vt` берётся path-зависимостью из рабочей копии `/home/lain/.hermes/profiles/forgessa/workspace/repos/tadd` — на момент прогона Sanguis-2 её HEAD `7ded6c6`, crate `tadd-vt 0.5.0` (во время работы версия в рабочем дереве поднялась с 0.4.0; сравнение идёт с текущим деревом `tadd`).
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
| `expected-diffs.json` | whitelist 22 ожидаемых расхождений с типом и обоснованием |
| `check.sh` | одну команду: собрать оба, слить корпуса, прогнать whole+bytewise, сравнить, напечатать тайминги/размеры бинарей |
| `tadd-probe/` | Blood-клиент к живому `tadd`-демону по Unix-сокету (`ping` + `world.get`), только `std`, без FFI |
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
sanguis summary: total=177 pass=155 classified_diff=22 fail=0 chunk_split_ok=177 chunk_split_fail=0
```

- **177 кейсов** = `corpus/cases.json` 168 (старые 65 сохранены по именам + 103 новых) + `corpus/resize-cases.json` 9.
- **155 PASS** — все сравниваемые поля совпали (после нормализации JSON).
- **22 DIFF*** — все классифицированы в `expected-diffs.json` с `kind` + `why`; `WARN` об устаревших записях нет.
- **Upd (после фиксов в tadd-vt):** 21 кейс из разобранных ниже исправлен в `tadd-vt` и стал PASS: SGR `4:x` (6), SGR 21, SGR out-of-range, BCE (7), 1048, DECOM, OSC 1, HTS, TBC (2). Итог: **155 PASS / 22 DIFF* / 0 FAIL**. Таблица категорий ниже отражает срез до фиксов.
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

## 3. Разбор расхождений (срез Sanguis-2: 43 DIFF* до фиксов; после фиксов — 22 DIFF*, 0 FAIL)

На момент генерации отчёта все 43 записи были в `expected-diffs.json`; после фиксов в `tadd-vt` whitelist сокращён до 22 (оставшиеся — `pkg/vt superset`, смысловые/API-различия и resize/reflow). Сводка по типам (срез до фиксов):

| kind | кол-во | кейсы | суть |
|---|---:|---|---|
| `pkg/vt superset` | 10 | `dec_line_draw_charset`, `hts_custom_tab_stop`, `combining_grapheme`, `combining_multiple_marks`, `combining_wide_after`, `emoji_zwj_family`, `emoji_skin_tone`, `tbc_clear_all_tabs`, `tbc_clear_single_tab`, `origin_mode_cup` | DEC Special Graphics, HTS/TBC, grapheme clusters (combining/ZWJ/skin-tone), DECOM (?6): `pkg/vt` реализует, `tadd-vt` игнорирует/упрощает. `pkg/vt` = xterm/libghostty. |
| `tadd-vt lacks BCE` | 7 | `bce_el0_bg`, `bce_el1_bg`, `bce_el2_bg`, `bce_ed0_bg`, `bce_ed2_bg`, `bce_ech_bg`, `bce_rgb_bg_el0` | `pkg/vt` сохраняет текущий bg (включая 256/RGB inline) на стёртых EL/ED/ECH ячейках; `tadd-vt` `blank_cell()` всегда пишет `Cell::blank()` с default bg. |
| `tadd-vt bug: SGR 4:x underline style off-by-one` | 6 | `sgr_underline_4_1`..`4_4`, `sgr_underline_style_with_color`, `sgr_strike_underline` | `tadd-vt` кладёт subparam `4:x` прямо в `attrs::UNDERLINE_STYLE` (0=single…4=dashed), не вычитая 1; `pkg/vt` даёт Single/Double/Curly/Dotted/Dashed. Нормализовано: `pkg/vt` 4:1..4:4 → 1..4, `tadd-vt` → 2..5. |
| `tadd-vt no resize reflow (known limitation)` | 4 | `resize_shrink_20x5_to_10x5`, `resize_grow_back_20x5_10x5_20x5`, `resize_wrap_reflow_shrink_to_10`, `resize_wide_reflow_shrink_to_3` | `tadd-vt` resize делает top-left crop + truncate/pad (без reflow); `pkg/vt` пересобирает soft-wrap строки. Это известное ограничение `tadd-vt`, не баг. |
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
```

Про сборку Blood: `blood build -o sanguis-blood-vt` создаёт бинарь `sanguis-blood-vt` в каталоге пакета (`ok: built sanguis_blood_vt.main -> sanguis-blood-vt`); без `-o` имя бинаря = имя пакета из `package.blood` (`sanguis_blood_vt`, entry `sanguis_blood_vt.main`). `blood pkg add vt` подтянул `vt 0.1.0` + `ui.tokens 0.1.0` с тега `v0.0.23` (commit `f3fc22cb0bea`, lock с blake3).

## 5. Замеры (эта машина, кэш Blood и cargo тёплый, если не указано иное)

| Операция | Результат | Время |
|---|---|---|
| `blood check` (blood-vt) | `ok: check` | 0.21 s (первый прогон после `pkg add vt` — 2.38 s) |
| `blood test` (blood-vt) | `listed=0 picked=10 executed=8 passed=10 failed=0 skipped=0 refused=0 cached=2` | 0.94 s (первый — 1.75 s) |
| `blood build` (blood-vt, после правки кода) | `ok: built sanguis_blood_vt.main -> sanguis-blood-vt` | 0.12 s (тёплый; в check.sh без изменений — 0.043 s) |
| `cargo test --release` (rust-dump) | 8 passed; 0 failed | 0.37 s |
| `cargo build --release` (rust-dump) | `Finished release` | 0.02 s (тёплый); первый — 1.22 s (сборка `tadd-vt` + `unicode-width` + `unicode-segmentation`) |
| `check.sh` целиком | PASS 155 / DIFF* 22 / FAIL 0; chunk_split 177/177 | 0.61 s (последний прогон, rust_build 0.46 s); 0.24 s тёплый |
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

## 7. Честный вердикт

**Можно ли ставить `pkg/vt` на место `tadd-vt`?** По расширенному харнессу — да, это убедительная замена для ядра экрана: схема теперь шире, а все расхождения либо в пользу `pkg/vt` (xterm-семантика), либо честно объяснены как известные ограничения/API-различия.

- **Что доказано теперь:** на **177 кейсах** (включая 65 старых, 103 новых и 9 resize; сетки 3×1…80×24) `pkg/vt` совпал с `tadd-vt` в **155** случаях; **22** расхождения классифицированы, **0 FAIL** (после исправления в tadd-vt 21 отклонения, найденного пилотом), ошибок/падений `pkg/vt` нет. Сравниваются уже не только `text/cursor/alt`, но и **стили** (RLE по строкам: bold/dim/italic/underline 0..5/strike/reverse/fg/bg в `default|i:N|rgb:RRGGBB`), **ответы** на запросы (DA1/DA2/DSR/CPR/kitty), **scrollback** (длина + хвост из 8 строк), **title**, **cwd**, **size**, а также **chunk-split инвариантность** (177/177 на обоих движках). Покрыты SGR 16/256/truecolor + комбинации + все 4:x, BCE, scroll regions/SU/SD/IL/DL, HTS/TBC, alt 1047/1048/1049 и cursor modes (включая DECOM), OSC 0/1/2/7/133, RIS/DECSTR, wide/CJK/combining/emoji/ZWJ, длинные переносы, C0/C1/REP, DA/DSR/CPR/kitty-запросы, scrollback tail, resize/reflow. `pkg/vt` — pure Blood, `caps: []`, ноль FFI, бинарь 1.37 MB, линкуется только с libc; собирается и проверяется без единой правки кода. Он покрывает заметно больше заявленного (BCE, DEC graphics, HTS/TBC, graphemes, DECOM, reflow, prompt marks, Kitty, tmux -CC, HTML-экспорт, zstd-сжатие scrollback).
- **Что найдено в `tadd-vt`:** 6 новых багов/отклонений по стилям/метаданным/режимам (SGR 4:x off-by-one, SGR 21, DEC 1048, DECOM, OSC 1, out-of-range SGR) + пробелы BCE/HTS/TBC + семантические расхождения (DA-списки, trailing empty SGR, DECAWM pending-wrap, REP clamp, RIS metadata, OSC 7 raw URI vs path, scrollback_len на alt, resize без reflow/особенности height shrink/alt). Ни один не чинился в `tadd`.
- **Что НЕ доказано (границы эксперимента):** не сравнивались mouse/key-кодирование (`pkg/vt` `encode_key/encode_mouse/...` против tadd-стороны), Kitty graphics/Unicode placeholders, tmux -CC DCS, расширенные OSC (`OSC 4/9/10/11/12/52/1337/7501…`, clipboard), cold-restore (`restore_lines` ↔ `format_vt`/повторный feed), реальные PTY-потоки и fuzz, лимиты scrollback (5000 у `tadd-vt` vs 10000/1 GiB у `pkg/vt`), производительность/память на больших потоках, 80×24 интерактивная сессия с таймингом. Resize/reflow показывает, что `pkg/vt` функционально полнее, но для замены нужно принять решение по политике resize (reflow vs crop) и alt-экрану.
- **Цена замены в tadd:** `tadd-vt` — ~2k строк + тесты; демон и `tadd-proto`/`tadterm` завязаны на `Screen` (feed, row_text, text, take_responses, take_osc133, scrollback, restore_lines, resize, alt/title/cwd, synchronized_output, kitty_*). У `pkg/vt` есть аналоги почти для всего (`feed`, `row_text`, `scrollback_row_text`, `prompt_marks`, `format_vt/format_plain`, `resize`, `encode_*`, `style_at`, `cell`), но потребуется адаптер: `take_responses` ↔ события `Event.Reply`; `title/cwd` (нормализация OSC 7 URI и OSC 1); `restore_lines` ↔ `format_vt`/повторный `feed`; `scrollback_len` на alt; `cursor_shape`/`kitty_flags` (`pkg/vt` `modes()`/`kitty_flags()`); `take_osc133` ↔ `prompt_marks`. Ловушка API уже видна: `vt.Terminal.new(rows, cols)` против `tadd_vt::Screen::new(cols, rows)` (перепутанные порядки), `resize(rows, cols)` vs `resize(cols, rows)`, и `row_text` у `pkg/vt` сам не обрезает хвост (в дампере добавлен `trim_end`). Для `tadd-vt`-багов SGR 4:x/21/DEC 1048/DECOM/BCE адаптер должен либо использовать `pkg/vt` как есть (там xterm-поведение), либо явно документировать смену семантики.
- **`taddctl` на Blood:** прототип `tadd-probe` (2 RPC, 219 строк + 85 тестов) работает с живым демоном без FFI. Полный `taddctl` — ~1.4k строк Rust, ~40 CLI-команд и ~20 RPC-методов; на Blood это механическая работа (`std.sys.Unix` + `std.json` + `@derive`), реалистичная оценка для `taddctl`-лайт — 1–1.5k строк, 1–2 недели, без принципиальных блокеров.
- **`tadd-mcp` на Blood:** ~1.5k строк Rust, 13 tools, 943 строки тестов; `pkg/mcp` + `pkg/mcp/stdio` есть, но в `pkg/README.md` помечен **early**; главный риск — зрелость/API-churn `pkg/mcp`.
- **Чего НЕ делать:** переносить `tadterm` (нужен `pkg/ui` → Vulkan + `wgpu-native` v29 + dev-пакеты; CPU-рендера нет) и ядро brev (язык-мишень сам pre-alpha). Ядро brev остаётся Rust.

**Следующие шаги перед решением:** (1) пилот-адаптер `tadd-vt` → `pkg/vt` на ветке `tadd` + живой демон с `cargo test` tadd и сравнение снапшотов на реальных сценариях; (2) сравнение mouse/key-кодирования (`encode_key`/`encode_mouse`/paste/focus/resize/color-scheme) и расширенных OSC; (3) Kitty graphics / tmux -CC / sixel; (4) бенчмарки и память на больших потоках/scrollback + записанный PTY-корпус и fuzz (chunk-split уже проверен на 177 кейсах); (5) затем `taddctl`-лайт на Blood и, опционально, `tadd-mcp`.

## 8. Воспроизведение

```sh
export PATH="$HOME/.local/bin:$PATH"   # blood 0.0.23
cd /home/lain/.hermes/profiles/libraressa/workspace/repos/brev-sanguis/sanguis
bash check.sh
# ожидаемо: sanguis summary: total=177 pass=155 classified_diff=22 fail=0 chunk_split_ok=177 chunk_split_fail=0
#           exit code 0
```
