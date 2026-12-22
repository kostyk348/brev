//! BREV как библиотека для чужих программ (M4, embedding ABI).
//!
//! Никаких зависимостей: обычный C ABI поверх `brev-core`. Хост получает
//! `libbrev.so` (или `.a`) и три функции:
//!
//! ```c
//! const char *brev_version(void);
//! char       *brev_eval(const char *source);   // JSON: {"ok":true,"value":"42"}
//! void        brev_free(char *text);
//! ```
//!
//! Всё, что программа печатает через `println`, идёт в stdout хоста — это
//! осознанно: библиотека не перехватывает потоки. Ошибка разбора или
//! исполнения возвращается не паникой, а значением: `{"ok":false,"error":"…"}`.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

/// Версия языка — та же, что печатает `brev --help`.
#[no_mangle]
pub extern "C" fn brev_version() -> *const c_char {
    // Строка живёт всё время работы процесса: C её не освобождает.
    static VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");
    VERSION.as_ptr() as *const c_char
}

/// Исполнить программу. Возвращает JSON-строку, которую надо освободить
/// через [`brev_free`]. `NULL` на входе — `{"ok":false,"error":"null source"}`.
#[no_mangle]
pub extern "C" fn brev_eval(source: *const c_char) -> *mut c_char {
    let text = if source.is_null() {
        None
    } else {
        // SAFETY: вызывающая сторона обещает NUL-терминированную строку.
        unsafe { CStr::from_ptr(source) }.to_str().ok()
    };
    let answer = match text {
        None => error_json("источник не читается как UTF-8 или равен NULL"),
        // Исполняем на своём потоке с известным стеком: хост может звать из
        // потока с 1 МБ (так делает, например, тестовый рантайм Windows), и
        // глубокая рекурсия уронила бы весь его процесс.
        Some(code) => run_on_worker(code.to_string()),
    };
    // CString нужен, чтобы не зависеть от аллокатора хоста.
    match CString::new(answer) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Освободить строку, полученную из [`brev_eval`]. Повторный вызов — ошибка
/// вызывающей стороны (двойное освобождение), как в любом C API.
#[no_mangle]
pub extern "C" fn brev_free(text: *mut c_char) {
    if text.is_null() {
        return;
    }
    // SAFETY: указатель пришёл из CString::into_raw и не использовался после.
    unsafe {
        let _ = CString::from_raw(text);
    }
}

/// Стек интерпретатора — тот же, что у CLI: потолок глубины считается от него.
const WORKER_STACK: usize = 32 * 1024 * 1024;

fn run_on_worker(code: String) -> String {
    let worker = std::thread::Builder::new()
        .stack_size(WORKER_STACK)
        .spawn(move || run(&code));
    match worker {
        Ok(handle) => match handle.join() {
            Ok(answer) => answer,
            // Паника внутри интерпретатора не должна убивать хост.
            Err(_) => error_json("интерпретатор аварийно завершил программу"),
        },
        Err(error) => error_json(&format!("не удалось создать поток интерпретатора: {error}")),
    }
}

fn error_json(message: &str) -> String {
    format!(
        "{{\"ok\":false,\"error\":{}}}",
        brev_core::json::print(&brev_core::value::Val::string(message))
    )
}

fn run(code: &str) -> String {
    let program = match brev_core::parse::parse(code) {
        Ok(program) => program,
        Err(error) => {
            return format!(
                "{{\"ok\":false,\"error\":{},\"kind\":\"parse\",\"line\":{}}}",
                brev_core::json::print(&brev_core::value::Val::string(&error.msg)),
                error.line.unwrap_or(0)
            )
        }
    };
    let mut vm = brev_core::eval::Vm::new();
    let env = brev_core::value::Scope::child(None);
    match brev_core::eval::load(&mut vm, &program, &env) {
        Ok(value) => format!(
            "{{\"ok\":true,\"value\":{}}}",
            brev_core::json::print(&brev_core::value::Val::string(&value.to_string()))
        ),
        Err(error) => format!(
            "{{\"ok\":false,\"error\":{},\"kind\":\"runtime\"}}",
            brev_core::json::print(&brev_core::value::Val::string(&error.msg))
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(source: &str) -> String {
        let code = CString::new(source).expect("CString");
        let raw = brev_eval(code.as_ptr());
        assert!(!raw.is_null(), "brev_eval вернул NULL");
        // SAFETY: строка создана brev_eval и ещё не освобождена.
        let answer = unsafe { CStr::from_ptr(raw) }.to_string_lossy().to_string();
        brev_free(raw);
        answer
    }

    #[test]
    fn evaluates_and_returns_the_value() {
        let answer = call("fact(n) = 1 when n <= 1. fact(n) = n * fact(n - 1). fact(5).");
        assert!(answer.contains("\"ok\":true"), "ответ: {answer}");
        assert!(answer.contains("120"), "нет значения: {answer}");
    }

    #[test]
    fn reports_a_parse_error_as_a_value() {
        let answer = call("f(x) = x + 1");
        assert!(answer.contains("\"ok\":false"), "ответ: {answer}");
        assert!(
            answer.contains("clause is not terminated"),
            "ответ: {answer}"
        );
    }

    #[test]
    fn reports_a_runtime_error_as_a_value() {
        let answer = call("spin(n) = spin(n + 1). spin(0).");
        assert!(answer.contains("\"ok\":false"), "ответ: {answer}");
        assert!(
            answer.contains("E-DEPTH") || answer.contains("depth"),
            "ответ: {answer}"
        );
    }

    #[test]
    fn null_source_and_free_are_safe() {
        let answer = brev_eval(std::ptr::null());
        assert!(!answer.is_null());
        unsafe { CStr::from_ptr(answer) };
        brev_free(answer);
        brev_free(std::ptr::null_mut()); // не падает
        assert!(!brev_version().is_null());
    }
}
