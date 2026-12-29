//! W6: the REPL must survive bad input. Drive the real binary through a pipe:
//! parse, type and eval errors are reported, the live image keeps its state,
//! and the next prompt accepts more input.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_repl(input: &str) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_brev"))
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn brev repl");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn repl_survives_a_runtime_error_and_keeps_the_image() {
    let (code, out, err) = run_repl("x = 7.\n1 / 0.\nx\n(quit)\n");
    assert_eq!(code, 0, "REPL must exit cleanly:\n{}\n{}", out, err);
    assert!(err.contains("E-RUNTIME"), "ошибка не напечатана:\n{}", err);
    // `x = 7.` prints 7, then `x` prints 7 again after the failed division.
    // Match the prompt+value (the banner contains the version number, whose
    // digits must not be mistaken for a result).
    assert_eq!(out.matches("brev> 7").count(), 2, "образ потерян:\n{}", out);
}

#[test]
fn repl_reports_parse_and_type_errors_without_dying() {
    let (code, out, err) = run_repl("y = 9.\nbad = ).\nz = upper(42).\ny\n(quit)\n");
    assert_eq!(code, 0, "{}\n{}", out, err);
    assert!(
        err.contains("E-READ"),
        "parse-ошибка не напечатана:\n{}",
        err
    );
    assert!(
        err.contains("E-TYPE"),
        "типовая диагностика не напечатана:\n{}",
        err
    );
    assert!(
        out.matches("9").count() >= 2,
        "образ не пережил ошибки:\n{}",
        out
    );
}

#[test]
fn repl_undef_removes_a_name_and_the_session_continues() {
    let (code, out, err) = run_repl("f(x) = x + 1.\n\nf(3).\nundef f.\nf(3).\n2\n(quit)\n");
    assert_eq!(code, 0, "{}\n{}", out, err);
    assert!(out.contains("4"), "f(3) не посчитан:\n{}", out);
    assert!(err.contains("E-UNBOUND"), "undef не сработал:\n{}", err);
    assert!(out.contains("2\nbrev> "), "сессия умерла:\n{}", out);
}
