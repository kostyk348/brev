//! Сетевой live-образ (M5): `brev serve` — HTTP без зависимостей.
//!
//! Правило безопасности одно и жёсткое: **в сервере эффекты запрещены**.
//! Программа, объявившая `caps(:fs)`, `caps(:proc)`, `caps(:env)` или
//! `caps(:net)`, отклоняется до исполнения — иначе любой, кто дотянется до
//! порта, получил бы доступ к файлам, процессам или сети машины. Ограничение
//! названо в README, а не спрятано.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use crate::check;
use crate::infer;
use crate::parse::{self, Item};
use crate::value::Val;

/// Объявленные в программе эффекты. Пусто — программа чистая.
pub fn declared_effects(program: &parse::Program) -> Vec<String> {
    let mut found = Vec::new();
    for item in &program.items {
        if let Item::Expr(Val::List(items)) = item {
            if let Some(Val::Sym(head)) = items.first() {
                if &**head == "caps" {
                    for arg in &items[1..] {
                        if let Val::Key(key) = arg {
                            found.push(key.to_string());
                        }
                    }
                }
            }
        }
    }
    found
}

/// Исполнить программу из сети. `Err` — отказ (эффекты, разбор, статика).
pub fn run_pure(source: &str) -> Result<String, String> {
    let program = parse::parse(source)
        .map_err(|error| format!("{} (строка {})", error.msg, error.line.unwrap_or(0)))?;
    let effects = declared_effects(&program);
    if !effects.is_empty() {
        return Err(format!(
            "в сервере эффекты запрещены: объявлено {}",
            effects
                .iter()
                .map(|e| format!(":{e}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let report = check::check(&program);
    if !report.diags.is_empty() {
        let first = &report.diags[0];
        return Err(format!("{}: {}", first.code, first.msg));
    }
    let type_diags = infer::typecheck(&program);
    if let Some(first) = type_diags.first() {
        return Err(format!("{}: {}", first.code, first.msg));
    }
    let mut vm = crate::eval::Vm::new();
    let env = crate::value::Scope::child(None);
    match crate::eval::load(&mut vm, &program, &env) {
        Ok(value) => Ok(value.to_string()),
        Err(error) => Err(format!("{}: {}", error.kind.code(), error.msg)),
    }
}

fn json_text(value: &str) -> String {
    crate::json::print(&Val::string(value))
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

const PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>brev serve</title>\
<style>body{font-family:system-ui;margin:2rem;max-width:46rem}textarea{width:100%;height:10rem;\
font-family:ui-monospace,monospace}pre{background:#f4f4f4;padding:1rem;overflow:auto}</style>\
<h1>brev serve</h1><p>Эффекты запрещены: <code>caps(:fs|:proc|:env|:net)</code> отклоняются.</p>\
<form method=\"post\" action=\"/run\"><textarea name=\"src\">sum_to(n) = 0 when n = 0.\nsum_to(n) = n + sum_to(n - 1).\nsum_to(100).</textarea>\
<p><button>выполнить</button></p></form><p>API: <code>POST /run</code> с телом-программой → JSON.</p>";

/// Один запрос: `<метод> <путь>` + тело. Возвращает статус и тело ответа.
pub fn handle_request(
    method: &str,
    path: &str,
    body: &str,
) -> (&'static str, &'static str, String) {
    match (method, path) {
        ("GET", "/") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        ("POST", "/run") => {
            let source = decode_body(body);
            match run_pure(&source) {
                Ok(value) => (
                    "200 OK",
                    "application/json",
                    format!("{{\"ok\":true,\"value\":{}}}", json_text(&value)),
                ),
                Err(error) => (
                    "400 Bad Request",
                    "application/json",
                    format!("{{\"ok\":false,\"error\":{}}}", json_text(&error)),
                ),
            }
        }
        ("GET", _) => (
            "404 Not Found",
            "application/json",
            "{\"ok\":false,\"error\":\"нет такого пути\"}".to_string(),
        ),
        _ => (
            "405 Method Not Allowed",
            "application/json",
            "{\"ok\":false,\"error\":\"только GET / и POST /run\"}".to_string(),
        ),
    }
}

/// Тело формы (`src=…`) или сырой текст.
fn decode_body(body: &str) -> String {
    let trimmed = body.trim();
    if let Some(rest) = trimmed.strip_prefix("src=") {
        return url_decode(rest);
    }
    trimmed.to_string()
}

fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Цикл сервера. `limit` — сколько соединений обработать (для тестов).
pub fn serve(listener: TcpListener, limit: Option<usize>) -> std::io::Result<()> {
    let mut served = 0usize;
    for stream in listener.incoming() {
        let mut stream = stream?;
        let mut buffer = [0u8; 65536];
        let read = stream.read(&mut buffer).unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        let mut lines = request.lines();
        let first = lines.next().unwrap_or_default();
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("/");
        let body = match request.split_once("\r\n\r\n") {
            Some((_, tail)) => tail.to_string(),
            None => String::new(),
        };
        let (status, kind, answer) = handle_request(method, path, &body);
        respond(&mut stream, status, kind, &answer);
        served += 1;
        if let Some(limit) = limit {
            if served >= limit {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_program_runs_over_http() {
        let (status, kind, body) = handle_request(
            "POST",
            "/run",
            "sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(100).",
        );
        assert_eq!(status, "200 OK");
        assert_eq!(kind, "application/json");
        assert!(body.contains("\"ok\":true"), "тело: {body}");
        assert!(body.contains("5050"), "тело: {body}");
    }

    #[test]
    fn effects_are_refused_without_running_anything() {
        let (status, _, body) = handle_request("POST", "/run", "caps(:fs). read(\"/etc/passwd\").");
        assert_eq!(status, "400 Bad Request");
        assert!(body.contains("эффекты запрещены"), "тело: {body}");
        assert!(body.contains(":fs"), "тело: {body}");
    }

    #[test]
    fn process_effects_are_refused_too() {
        let (_, _, body) =
            handle_request("POST", "/run", "caps(:proc). exec(\"sh\" \"-c\" \"id\").");
        assert!(body.contains("эффекты запрещены"), "тело: {body}");
    }

    #[test]
    fn net_effects_are_refused_too() {
        let (_, _, body) = handle_request(
            "POST",
            "/run",
            "caps(:net). http_get(\"http://127.0.0.1:1/\").",
        );
        assert!(body.contains("эффекты запрещены"), "тело: {body}");
        assert!(body.contains(":net"), "тело: {body}");
    }

    #[test]
    fn form_body_is_decoded() {
        let (status, _, body) =
            handle_request("POST", "/run", "src=f%28x%29+%3D+x+%2A+2.%0Af%285%29.");
        assert_eq!(status, "200 OK");
        assert!(body.contains("10"), "тело: {body}");
    }

    #[test]
    fn broken_program_reports_an_error_not_a_crash() {
        let (status, _, body) = handle_request("POST", "/run", "f(x) = x + 1");
        assert_eq!(status, "400 Bad Request");
        assert!(body.contains("\"ok\":false"), "тело: {body}");
    }

    #[test]
    fn index_and_unknown_paths() {
        assert_eq!(handle_request("GET", "/", "").0, "200 OK");
        assert_eq!(handle_request("GET", "/nope", "").0, "404 Not Found");
        assert_eq!(
            handle_request("PUT", "/run", "").0,
            "405 Method Not Allowed"
        );
    }
}
