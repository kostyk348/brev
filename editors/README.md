# Редакторы: `brev lsp`

`brev lsp` — language server на stdio (JSON-RPC 2.0, рамка `Content-Length`), без зависимостей.
Поддерживает: `initialize`, `textDocument/didOpen`, `didChange`, `didClose`, завершение работы по
команде протокола и `exit`.

Что умеет:

- **диагностика** — ошибки разбора (`E-READ`), статики (`E-UNBOUND`, `E-EFFECT`, `E-ARITY`)
  и типов (`E-TYPE`) прямо на строке, с кодом в поле `code`;
- **автодополнение** (`textDocument/completion`) — встроенные функции, ключевые слова и всё,
  что объявлено в документе (функции, привязки, записи, макросы);
- **переход к определению** (`textDocument/definition`) — функция ведёт к своей первой клаузе,
  поле `p:x` — к объявлению `record`; если имени нет в открытом файле, сервер идёт по
  `load("…")` в модуль, где оно объявлено; неизвестное имя даёт `null`;
- **форматирование по запросу** (`textDocument/formatting`) — канонический `brev fmt` одной
  правкой; неразбираемый файл не трогается;
- **подсказка под курсором** (`textDocument/hover`) — сигнатура своей функции (с числом клауз),
  объявление записи или арность встроенной функции.

## Neovim (0.10+, встроенный LSP)

```lua
vim.lsp.start({
  name = "brev",
  cmd = { "brev", "lsp" },
  root_dir = vim.fn.getcwd(),
})
```

Чтобы `.brev` открывался как свой тип файла:

```lua
vim.filetype.add({ extension = { brev = "brev" } })
```

## VS Code

Минимальный клиент без публикации в маркетплейсе — расширение-обёртка:

```js
const cp = require("child_process");
const proc = cp.spawn("brev", ["lsp"]);

function frame(message) {
  const body = JSON.stringify(message);
  proc.stdin.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
}

// после activate(): initialize, затем на каждое изменение документа didChange
```

Полноценный клиент — `vscode-languageclient` (тогда ошибки попадают и в панель Problems).

## Проверка без редактора

```bash
printf 'Content-Length: 58\r\n\r\n{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' | brev lsp
```

Ответ:

```json
{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"textDocumentSync":1,"hoverProvider":false,"completionProvider":{"triggerCharacters":["(",":"]},"definitionProvider":true,"documentFormattingProvider":true},"serverInfo":{"name":"brev","version":"0.19.0"}}}
```

Что реально приходит на битый файл:

```
a = upper(42).      → E-TYPE  `upper`: аргумент 1 имеет тип число, а требуется строка   (строка 0)
b = "x" + 1.        → E-TYPE  `+`: требуется два числа или две строки …                 (строка 1)
f(x) = x + 1        → E-READ  clause is not terminated: expected `.`
```

Границы: сервер отдаёт только диагностику — нет автодополнения, переходов к определению,
форматирования по запросу и hover. Это названо в README (Limits) и в SPEC (M5).
