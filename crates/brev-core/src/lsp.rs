//! LSP-сервер BREV (M5): диагностика в редакторе без внешних зависимостей.
//!
//! Протокол — JSON-RPC 2.0 поверх stdio с заголовком `Content-Length`, как у
//! любого language server. Логика здесь чистая (строка на входе — строки на
//! выходе), поэтому её можно проверять тестами без запуска редактора.

use crate::check;
use crate::parse;
use crate::types;
use crate::value::Val;

pub struct Server {
    pub initialized: bool,
    pub shutdown: bool,
    /// Открытые документы: uri → последний текст (нужен для completion/definition).
    pub documents: std::collections::HashMap<String, String>,
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

impl Server {
    pub fn new() -> Self {
        Server {
            initialized: false,
            shutdown: false,
            documents: std::collections::HashMap::new(),
        }
    }

    /// Разобрать одно сообщение и вернуть всё, что надо отправить назад:
    /// ответ на запрос и/или уведомления (`textDocument/publishDiagnostics`).
    pub fn handle(&mut self, raw: &str) -> Vec<String> {
        let message = match crate::json::parse(raw) {
            Ok(value) => value,
            Err(error) => {
                return vec![error_response(
                    &Val::Nil,
                    -32700,
                    &format!("не разобрал JSON: {}", error.msg),
                )]
            }
        };
        let id = key(&message, "id").unwrap_or(Val::Nil);
        let method = match key(&message, "method") {
            Some(Val::Str(name)) => name.to_string(),
            _ => return vec![], // ответ на наш собственный запрос — не наш случай
        };
        match method.as_str() {
            "initialize" => {
                self.initialized = true;
                vec![result_response(
                    &id,
                    &format!(
                        r#"{{"capabilities":{{"textDocumentSync":1,"hoverProvider":true,"completionProvider":{{"triggerCharacters":["(",":"]}},"definitionProvider":true,"documentFormattingProvider":true}},"serverInfo":{{"name":"brev","version":"{}"}}}}"#,
                        env!("CARGO_PKG_VERSION")
                    ),
                )]
            }
            "initialized" => vec![],
            "shutdown" => {
                self.shutdown = true;
                vec![result_response(&id, "null")]
            }
            "exit" => vec![],
            "textDocument/didOpen" => self.diagnostics_for(&message, "text"),
            "textDocument/didChange" => self.diagnostics_for(&message, "contentChanges"),
            "textDocument/completion" => {
                let uri = uri_of(&message).unwrap_or_default();
                let text = self.documents.get(&uri).cloned().unwrap_or_default();
                vec![result_response(&id, &completion_json(&text))]
            }
            "textDocument/hover" => {
                let uri = uri_of(&message).unwrap_or_default();
                let text = self.documents.get(&uri).cloned().unwrap_or_default();
                let params = key(&message, "params").unwrap_or(Val::Nil);
                let position = key(&params, "position");
                let line = position
                    .clone()
                    .and_then(|p| key(&p, "line"))
                    .and_then(|v| match v {
                        Val::Int(n) => Some(n as usize),
                        _ => None,
                    })
                    .unwrap_or(0);
                let character = position
                    .and_then(|p| key(&p, "character"))
                    .and_then(|v| match v {
                        Val::Int(n) => Some(n as usize),
                        _ => None,
                    })
                    .unwrap_or(0);
                vec![result_response(&id, &hover_json(&text, line, character))]
            }
            "textDocument/formatting" => {
                let uri = uri_of(&message).unwrap_or_default();
                let text = self.documents.get(&uri).cloned().unwrap_or_default();
                vec![result_response(&id, &formatting_json(&text))]
            }
            "textDocument/definition" => {
                let uri = uri_of(&message).unwrap_or_default();
                let text = self.documents.get(&uri).cloned().unwrap_or_default();
                let params = key(&message, "params").unwrap_or(Val::Nil);
                let position = key(&params, "position");
                let line = position
                    .clone()
                    .and_then(|p| key(&p, "line"))
                    .and_then(|v| match v {
                        Val::Int(n) => Some(n as usize),
                        _ => None,
                    })
                    .unwrap_or(0);
                let character = position
                    .and_then(|p| key(&p, "character"))
                    .and_then(|v| match v {
                        Val::Int(n) => Some(n as usize),
                        _ => None,
                    })
                    .unwrap_or(0);
                let mut answer = definition_json(&uri, &text, line, character);
                if answer == "null" {
                    // не нашли в открытом документе — ищем в модулях из `load(...)`
                    answer = definition_in_modules(&uri, &text, line, character)
                        .unwrap_or_else(|| "null".to_string());
                }
                vec![result_response(&id, &answer)]
            }
            "textDocument/didClose" => match uri_of(&message) {
                Some(uri) => {
                    self.documents.remove(&uri);
                    vec![publish(&uri, &[])]
                }
                None => vec![],
            },
            other => vec![error_response(
                &id,
                -32601,
                &format!("метод `{}` не поддерживается", other),
            )],
        }
    }

    fn diagnostics_for(&mut self, message: &Val, shape: &str) -> Vec<String> {
        let Some(uri) = uri_of(message) else {
            return vec![];
        };
        let source = match shape {
            "text" => key(&key(message, "params").unwrap_or(Val::Nil), "textDocument")
                .and_then(|doc| key(&doc, "text"))
                .and_then(|value| text_of(&value))
                .unwrap_or_default(),
            _ => key(
                &key(message, "params").unwrap_or(Val::Nil),
                "contentChanges",
            )
            .and_then(|changes| match changes {
                Val::List(items) => items
                    .first()
                    .and_then(|first| key(first, "text"))
                    .and_then(|value| text_of(&value)),
                _ => None,
            })
            .unwrap_or_default(),
        };
        self.documents.insert(uri.clone(), source.clone());
        let base = uri_to_path(&uri).and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let found = analyse_with_base(&source, base.as_deref());
        vec![publish(&uri, &found)]
    }
}

/// Разбор + статика + типы → список (строка 0-базисная, код, сообщение).
/// W6: сюда же входят W4-диагностики — `W-PARTIAL`/`W-TERM` (флаг `--totality`
/// включён) и `E-CONTRACT`/`W-CONTRACT-UNPROVEN` (флаг `--contracts`), плюс
/// профили эффектов в hover. Правило дома не нарушено: это диагностика
/// редактору, исполнение она не блокирует.
pub fn analyse(source: &str) -> Vec<(u32, String, String)> {
    analyse_with_base(source, None)
}

pub fn analyse_with_base(
    source: &str,
    base: Option<&std::path::Path>,
) -> Vec<(u32, String, String)> {
    let program = match parse::parse(source) {
        Ok(program) => program,
        Err(error) => {
            let line = error.line.unwrap_or(1).saturating_sub(1);
            return vec![(line, "E-READ".to_string(), error.msg.clone())];
        }
    };
    let mut report = crate::check::check_with_opts(
        &program,
        base,
        crate::effects::Opts {
            totality: true,
            contracts: true,
        },
    );
    report.diags.extend(types::typecheck(&program));
    report
        .diags
        .iter()
        .map(|diag| {
            (
                diag.line.unwrap_or(1).saturating_sub(1),
                diag.code.to_string(),
                diag.msg.clone(),
            )
        })
        .collect()
}

fn text_of(value: &Val) -> Option<String> {
    match value {
        Val::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

fn key(value: &Val, name: &str) -> Option<Val> {
    match value {
        Val::Map(pairs) => pairs.iter().find_map(|(k, v)| match k {
            Val::Str(s) if &**s == name => Some(v.clone()),
            _ => None,
        }),
        _ => None,
    }
}

fn uri_of(message: &Val) -> Option<String> {
    key(&key(message, "params").unwrap_or(Val::Nil), "textDocument")
        .and_then(|doc| key(&doc, "uri"))
        .and_then(|value| text_of(&value))
}

fn result_response(id: &Val, result: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{}}}"#,
        crate::json::print(id),
        result
    )
}

fn error_response(id: &Val, code: i64, message: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":{},"message":{}}}}}"#,
        crate::json::print(id),
        code,
        crate::json::print(&Val::string(message))
    )
}

fn publish(uri: &str, found: &[(u32, String, String)]) -> String {
    let mut items = String::from("[");
    for (index, (line, code, message)) in found.iter().enumerate() {
        if index > 0 {
            items.push(',');
        }
        items.push_str(&format!(
            r#"{{"range":{{"start":{{"line":{line},"character":0}},"end":{{"line":{line},"character":120}}}},"severity":1,"source":"brev","code":{},"message":{}}}"#,
            crate::json::print(&Val::string(code)),
            crate::json::print(&Val::string(message))
        ));
    }
    items.push(']');
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":{},"diagnostics":{}}}}}"#,
        crate::json::print(&Val::string(uri)),
        items
    )
}

/// Имена, которые стоит предложить: ключевые слова, встроенные функции и то,
/// что объявлено в самом документе.
pub fn completion_items(text: &str) -> Vec<(String, &'static str)> {
    let mut items: Vec<(String, &'static str)> = Vec::new();
    for def in crate::builtins::BUILTINS {
        items.push((def.name.to_string(), "function"));
    }
    for keyword in [
        "if", "then", "else", "cond", "when", "case", "record", "variant", "macro", "caps", "load",
    ] {
        items.push((keyword.to_string(), "keyword"));
    }
    if let Ok(program) = crate::parse::parse(text) {
        for item in &program.items {
            match item {
                crate::parse::Item::Clause(c) => items.push((c.name.to_string(), "function")),
                crate::parse::Item::Binding { name, .. } => {
                    items.push((name.to_string(), "variable"))
                }
                crate::parse::Item::Record { name, .. } => items.push((name.to_string(), "struct")),
                crate::parse::Item::Variant { name, .. } => items.push((name.to_string(), "enum")),
                crate::parse::Item::Macro { name, .. } => {
                    items.push((name.to_string(), "function"))
                }
                crate::parse::Item::Contract { name, .. } => {
                    items.push((name.to_string(), "function"))
                }
                crate::parse::Item::Export { names, .. } => {
                    for name in names {
                        items.push((name.to_string(), "function"))
                    }
                }
                crate::parse::Item::Undef { .. } => {}
                crate::parse::Item::Expr(_) => {}
            }
        }
    }
    items.sort();
    items.dedup();
    items
}

fn completion_json(text: &str) -> String {
    let mut out = String::from(r#"{"isIncomplete":false,"items":["#);
    for (index, (label, kind)) in completion_items(text).iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let kind_number = match *kind {
            "function" => 3,
            "variable" => 6,
            "struct" => 22,
            _ => 14,
        };
        out.push_str(&format!(
            r#"{{"label":{},"kind":{}}}"#,
            crate::json::print(&Val::string(label)),
            kind_number
        ));
    }
    out.push_str("]}");
    out
}

/// Найти слово под курсором и строку, где оно объявлено.
pub fn definition_at(text: &str, line: usize, character: usize) -> Option<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let current = lines.get(line)?;
    let chars: Vec<char> = current.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '?' || c == '-';
    if character > chars.len() {
        return None;
    }
    let mut start = character.min(chars.len());
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = character.min(chars.len());
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    if start == end {
        return None;
    }
    let word: String = chars[start..end].iter().collect();
    // ищем объявление: `word(`, `word =`, `record word`, `macro word`
    if let Some(found) = find_declaration(text, &word) {
        return Some(found);
    }
    // Поле записи: `p:x` → объявление `record Point(x y).`, где x есть в списке полей.
    for (index, candidate) in lines.iter().enumerate() {
        let trimmed = candidate.trim_start();
        let Some(rest) = trimmed.strip_prefix("record ") else {
            continue;
        };
        if let (Some(open), Some(close)) = (rest.find('('), rest.find(')')) {
            let fields: Vec<&str> = rest[open + 1..close].split_whitespace().collect();
            if fields.iter().any(|field| *field == word) {
                return Some((index, candidate.chars().count()));
            }
        }
    }
    None
}

fn definition_json(uri: &str, text: &str, line: usize, character: usize) -> String {
    match definition_at(text, line, character) {
        Some((target, width)) => format!(
            r#"{{"uri":{},"range":{{"start":{{"line":{target},"character":0}},"end":{{"line":{target},"character":{width}}}}}}}"#,
            crate::json::print(&Val::string(uri))
        ),
        None => "null".to_string(),
    }
}

/// Подсказка под курсором: сигнатура своей функции или арность встроенной.
pub fn hover_text(text: &str, line: usize, character: usize) -> Option<String> {
    let word = word_at(text, line, character)?;
    if let Ok(program) = crate::parse::parse(text) {
        let report = check::check(&program);
        for item in &program.items {
            if let crate::parse::Item::Clause(c) = item {
                if &*c.name == word {
                    let params: Vec<String> = c.pats.iter().map(|p| p.to_string()).collect();
                    let tail = if c.variadic { " …" } else { "" };
                    let mut text = format!(
                        "{}({}{}) — своя функция, {} клауз(ы) в файле",
                        c.name,
                        params.join(" "),
                        tail,
                        program
                            .items
                            .iter()
                            .filter(|other| matches!(other, crate::parse::Item::Clause(o) if o.name == c.name))
                            .count()
                    );
                    // W4 profile from the checker (effects, exn, total, div, contract)
                    if let Some(info) = report.defs.iter().find(|d| d.name == word) {
                        text.push('\n');
                        text.push_str(info.profile_text().trim());
                    }
                    return Some(text);
                }
            }
            if let crate::parse::Item::Record { name, fields, .. } = item {
                if &**name == word {
                    let fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
                    return Some(format!("record {}({})", name, fields.join(" ")));
                }
            }
            if let crate::parse::Item::Binding { name, .. } = item {
                if &**name == word {
                    return Some(format!("{name} — привязка (значение верхнего уровня)"));
                }
            }
        }
    }
    if let Some(def) = crate::builtins::def(&word) {
        let arity = match def.arity {
            Some(count) => format!("{count} арг."),
            None => "переменная арность".to_string(),
        };
        return Some(format!("{}() — встроенная, {}", def.name, arity));
    }
    None
}

fn hover_json(text: &str, line: usize, character: usize) -> String {
    match hover_text(text, line, character) {
        Some(contents) => format!(
            r#"{{"contents":{{"kind":"markdown","value":{}}},"range":{{"start":{{"line":{line},"character":0}},"end":{{"line":{line},"character":{character}}}}}}}"#,
            crate::json::print(&Val::string(&format!("```brev\n{contents}\n```")))
        ),
        None => "null".to_string(),
    }
}

/// Форматирование всего документа: канонический вид `brev fmt` одним TextEdit.
fn formatting_json(text: &str) -> String {
    let formatted = match crate::parse::parse(text) {
        Ok(program) => crate::fmt::format_program(&program),
        // битый файл не форматируем: вернуть «ничего» честнее, чем испортить текст
        Err(_) => return "[]".to_string(),
    };
    if formatted == text {
        return "[]".to_string();
    }
    let lines = text.lines().count().max(1);
    let last_width = text.lines().last().map(|l| l.chars().count()).unwrap_or(0);
    format!(
        r#"[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":{},"character":{}}}}},"newText":{}}}]"#,
        lines.saturating_sub(1),
        last_width,
        crate::json::print(&Val::string(&formatted))
    )
}

/// `file:///a/b.brev` → `/a/b.brev`
fn uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    Some(std::path::PathBuf::from(rest))
}

/// Переход по `load("…")`: объявление может жить в подключённом модуле.
fn definition_in_modules(uri: &str, text: &str, line: usize, character: usize) -> Option<String> {
    let base = uri_to_path(uri)
        .and_then(|path| path.parent().map(|p| p.to_path_buf()))
        .unwrap_or_default();
    let word = word_at(text, line, character)?;
    let program = crate::parse::parse(text).ok()?;
    for item in &program.items {
        let Some(target) = crate::parse::load_target(item) else {
            continue;
        };
        let direct = std::path::PathBuf::from(&target);
        let path = if direct.is_absolute() || direct.exists() {
            direct
        } else {
            base.join(&target)
        };
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        // ищем объявление слова прямо в модуле
        if let Some((definition_line, width)) = find_declaration(&source, &word) {
            let module_uri = format!("file://{}", path.display());
            return Some(format!(
                r#"{{"uri":{},"range":{{"start":{{"line":{definition_line},"character":0}},"end":{{"line":{definition_line},"character":{width}}}}}}}"#,
                crate::json::print(&Val::string(&module_uri))
            ));
        }
    }
    None
}

/// Слово под курсором (для поиска по модулям).
fn word_at(text: &str, line: usize, character: usize) -> Option<String> {
    let current = text.lines().nth(line)?;
    let chars: Vec<char> = current.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '?' || c == '-';
    let mut start = character.min(chars.len());
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = character.min(chars.len());
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    if start == end {
        return None;
    }
    Some(chars[start..end].iter().collect())
}

/// Объявление `word` в исходнике: клауза, привязка, запись, макрос.
fn find_declaration(source: &str, word: &str) -> Option<(usize, usize)> {
    for (index, candidate) in source.lines().enumerate() {
        let trimmed = candidate.trim_start();
        let declares = (trimmed.starts_with(&format!("{word}(")) && trimmed.contains("= "))
            || trimmed.starts_with(&format!("{word} = "))
            || trimmed.starts_with(&format!("record {word}"))
            || trimmed.starts_with(&format!("macro {word}"));
        if declares {
            return Some((index, candidate.chars().count()));
        }
    }
    None
}

/// Обернуть сообщение в LSP-рамку (`Content-Length`).
pub fn frame(message: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{}", message.len(), message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(server: &mut Server, uri: &str, text: &str) -> String {
        let message = format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{}","languageId":"brev","version":1,"text":{}}}}}}}"#,
            uri,
            crate::json::print(&Val::string(text))
        );
        server.handle(&message).join("\n")
    }

    #[test]
    fn initialize_reports_text_sync() {
        let mut server = Server::new();
        let out = server.handle(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].contains("\"textDocumentSync\":1"),
            "ответ: {}",
            out[0]
        );
        assert!(server.initialized);
    }

    #[test]
    fn did_open_publishes_diagnostics_for_a_broken_file() {
        let mut server = Server::new();
        let out = open(&mut server, "file:///a.brev", "f(x) = x + 1\n");
        assert!(out.contains("publishDiagnostics"), "вывод: {}", out);
        assert!(out.contains("E-READ"), "вывод: {}", out);
    }

    #[test]
    fn did_open_is_silent_on_a_clean_file() {
        let mut server = Server::new();
        let out = open(
            &mut server,
            "file:///b.brev",
            "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\n",
        );
        assert!(out.contains("\"diagnostics\":[]"), "вывод: {}", out);
    }

    #[test]
    fn type_errors_reach_the_editor() {
        let mut server = Server::new();
        let out = open(&mut server, "file:///c.brev", "a = upper(42).\n");
        assert!(out.contains("E-TYPE"), "вывод: {}", out);
    }

    #[test]
    fn w4_w5_diagnostics_reach_the_editor() {
        // W-PARTIAL: x = 0 matches neither guard
        let partial = analyse("f(x) = 1 when x > 0.\nf(x) = 2 when x < 0.\n");
        assert!(
            partial.iter().any(|(_, code, _)| code == "W-PARTIAL"),
            "{:?}",
            partial
        );
        // W-TERM: spin(n + 1) has no decreasing arc
        let term = analyse("spin(n) = spin(n + 1).\n");
        assert!(
            term.iter().any(|(_, code, _)| code == "W-TERM"),
            "{:?}",
            term
        );
        // E-CONTRACT: g returns 0 but ensures result >= 1
        let contract = analyse("contract g needs n >= 0 ensures result >= 1.\ng(n) = 0.\n");
        assert!(
            contract.iter().any(|(_, code, _)| code == "E-CONTRACT"),
            "{:?}",
            contract
        );
        // published through the protocol as well
        let mut server = Server::new();
        let out = open(&mut server, "file:///w4.brev", "spin(n) = spin(n + 1).\n");
        assert!(out.contains("W-TERM"), "вывод: {}", out);
    }

    #[test]
    fn hover_shows_the_effect_profile() {
        let hover = hover_text("spin(n) = spin(n + 1).\n", 0, 1).expect("hover");
        assert!(hover.contains("div: maybe"), "подсказка: {}", hover);
        assert!(hover.contains("total:"), "нет профиля: {}", hover);
        let hover = hover_text("read_all() = read(\"/etc/hosts\").\n", 0, 1).expect("hover");
        assert!(hover.contains("effects:"), "нет эффектов: {}", hover);
    }

    #[test]
    fn unknown_method_is_an_error_not_a_crash() {
        let mut server = Server::new();
        let out = server.handle(r#"{"jsonrpc":"2.0","id":9,"method":"workspace/wat","params":{}}"#);
        assert!(out[0].contains("-32601"), "ответ: {}", out[0]);
    }

    #[test]
    fn broken_json_is_reported_as_parse_error() {
        let mut server = Server::new();
        let out = server.handle("{not json");
        assert!(out[0].contains("-32700"), "ответ: {}", out[0]);
    }
}

#[cfg(test)]
mod feature_tests {
    use super::*;

    const SOURCE: &str =
        "record Point(x y).\nfact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\np = Point(1 2).\nprintln(fact(5) p:x).\n";

    #[test]
    fn completion_offers_builtins_and_user_names() {
        let items = completion_items(SOURCE);
        let labels: Vec<&str> = items.iter().map(|(label, _)| label.as_str()).collect();
        for expected in ["fact", "Point", "upper", "cond", "record"] {
            assert!(
                labels.contains(&expected),
                "нет `{expected}` в автодополнении"
            );
        }
    }

    #[test]
    fn definition_resolves_a_function_and_a_record_field() {
        // строка 4: println(fact(5) p:x). — `fact` начинается на 8-м символе
        let function = definition_at(SOURCE, 4, 10).expect("переход к fact");
        assert_eq!(function.0, 1, "ожидалась первая клауза fact");

        // `x` в `p:x` — поле записи: ведёт к объявлению record
        let field = definition_at(SOURCE, 4, 18).expect("переход к полю x");
        assert_eq!(field.0, 0, "ожидалось объявление record Point");
    }

    #[test]
    fn definition_is_null_for_unknown_names() {
        assert!(
            definition_at("x = 1.\n", 0, 0).is_some(),
            "объявление находится"
        );
        assert!(
            definition_at("f(1).\n", 0, 1).is_none(),
            "неизвестное имя — null"
        );
    }

    #[test]
    fn hover_explains_a_function_a_record_and_a_builtin() {
        let function = hover_text(SOURCE, 4, 10).expect("hover по fact");
        assert!(function.contains("fact(n)"), "подсказка: {function}");
        assert!(function.contains("2 клауз"), "нет числа клауз: {function}");

        let record = hover_text(SOURCE, 4, 18).or_else(|| hover_text(SOURCE, 0, 9));
        assert!(record.is_some(), "нет подсказки по записи");

        // встроенная функция: арность из таблицы
        let builtin = hover_text("x = upper(\"a\").\n", 0, 6).expect("hover по upper");
        assert!(builtin.contains("встроенная"), "подсказка: {builtin}");
        assert!(builtin.contains("1 арг"), "нет арности: {builtin}");

        // неизвестное имя — без подсказки
        assert!(
            hover_text("x = 1.\n", 0, 0).is_some(),
            "привязка объясняется"
        );
        assert!(
            hover_text("f(1 2 3).\n", 0, 0).is_none(),
            "неизвестное — null"
        );
    }

    #[test]
    fn formatting_returns_the_canonical_text() {
        let ugly = "x   =   1.\ny=2.\n";
        let json = formatting_json(ugly);
        assert!(json.contains("newText"), "нет правки: {json}");
        assert!(json.contains("x = 1."), "нет канонического текста: {json}");
        // уже канонический — правок нет
        assert_eq!(formatting_json("x = 1.\n"), "[]");
        // битый файл не форматируем
        assert_eq!(formatting_json("x = 1\n"), "[]");
    }

    #[test]
    fn definition_follows_a_load_into_another_file() {
        let dir = std::env::temp_dir().join(format!("brev-lsp-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        std::fs::write(dir.join("lib.brev"), "double(x) = x * 2.\n").expect("модуль");
        let main = "load(\"lib.brev\").\nuse(n) = double(n).\n";
        let main_path = dir.join("main.brev");
        std::fs::write(&main_path, main).expect("главный");
        let uri = format!("file://{}", main_path.display());
        // строка 1, символ 10 — `double`
        let answer = definition_in_modules(&uri, main, 1, 10).expect("переход в модуль");
        assert!(answer.contains("lib.brev"), "ответ: {}", answer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn documents_are_tracked_for_editor_features() {
        let mut server = Server::new();
        server.handle(r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///d.brev","languageId":"brev","version":1,"text":"fact(n) = n.\nfact(1).\n"}}}"#);
        let out = server.handle(
            r#"{"jsonrpc":"2.0","id":7,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///d.brev"},"position":{"line":1,"character":1}}}"#,
        );
        assert!(out[0].contains("\"line\":0"), "ответ: {}", out[0]);
    }
}
