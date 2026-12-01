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
                    &format!(r#"{{"capabilities":{{"textDocumentSync":1,"hoverProvider":false}},"serverInfo":{{"name":"brev","version":"{}"}}}}"#, env!("CARGO_PKG_VERSION")),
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
            "textDocument/didClose" => match uri_of(&message) {
                Some(uri) => vec![publish(&uri, &[])],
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
            _ => key(&key(message, "params").unwrap_or(Val::Nil), "contentChanges")
                .and_then(|changes| match changes {
                    Val::List(items) => items
                        .first()
                        .and_then(|first| key(first, "text"))
                        .and_then(|value| text_of(&value)),
                    _ => None,
                })
                .unwrap_or_default(),
        };
        let found = analyse(&source);
        vec![publish(&uri, &found)]
    }
}

/// Разбор + статика + типы → список (строка 0-базисная, код, сообщение).
pub fn analyse(source: &str) -> Vec<(u32, String, String)> {
    let program = match parse::parse(source) {
        Ok(program) => program,
        Err(error) => {
            let line = error.line.unwrap_or(1).saturating_sub(1);
            return vec![(line, "E-READ".to_string(), error.msg.clone())];
        }
    };
    let mut report = check::check(&program);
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
    format!(r#"{{"jsonrpc":"2.0","id":{},"result":{}}}"#, crate::json::print(id), result)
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
        assert!(out[0].contains("\"textDocumentSync\":1"), "ответ: {}", out[0]);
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
        let out = open(&mut server, "file:///b.brev", "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\n");
        assert!(out.contains("\"diagnostics\":[]"), "вывод: {}", out);
    }

    #[test]
    fn type_errors_reach_the_editor() {
        let mut server = Server::new();
        let out = open(&mut server, "file:///c.brev", "a = upper(42).\n");
        assert!(out.contains("E-TYPE"), "вывод: {}", out);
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
