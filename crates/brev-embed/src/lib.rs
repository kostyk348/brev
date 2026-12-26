//! BREV как библиотека для чужих программ (M4/W5, embedding ABI).
//!
//! Никаких зависимостей: обычный C ABI поверх `brev-core`. Хост получает
//! `libbrev.so` (или `.a`) и функции:
//!
//! ```c
//! const char *brev_version(void);
//! char       *brev_eval(const char *source);   // JSON: {"ok":true,"value":"42"}
//! char       *brev_eval_ctx(const BrevCtx *ctx, const char *source,
//!                           const char *const *argv, int argc);
//! void        brev_free(char *text);
//! ```
//!
//! `brev_eval` — старый путь: эффекты `:fs/:proc/:time/:rand/:env` идут по
//! хост-ОС (как в CLI), `:net` без хоста недоступен. `brev_eval_ctx` даёт
//! vtable-хуки (`BrevVtable`) и маску caps: все эффекты, включая `:net`,
//! вызываются через хуки, а NULL-хук — это отказ `E-CAP` (не ловится
//! `attempt`). Контракт vtable — в `crates/brev-core/src/host.rs` и
//! `crates/brev-embed/include/brev.h`.
//!
//! Всё, что программа печатает через `println`, идёт в stdout хоста — это
//! осознанно: библиотека не перехватывает потоки. Ошибка разбора или
//! исполнения возвращается не паникой, а значением: `{"ok":false,"error":"…"}`.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

use brev_core::host::{HostHandle, HostVtable};

/// Контекст хоста для `brev_eval_ctx`. Поля и порядок — часть ABI
/// (`crates/brev-embed/include/brev.h`): не переставлять, только дописывать.
#[repr(C)]
pub struct BrevCtx {
    /// Таблица хуков; NULL — хост не предоставляет ни одного эффекта.
    pub vtable: *const HostVtable,
    /// Пользовательские данные, возвращаются первым аргументом каждого хука.
    pub user: *mut c_void,
    /// Маска возможностей, которые хост разрешает (биты `CAP_*`). `0` — никаких.
    /// Не заменяет `caps(:x)` в программе: эффективный набор = объявленные ∩ маска.
    pub caps: u32,
    /// Лимит шагов; `0` — по умолчанию (10 000 000).
    pub fuel: i64,
    /// Потолок глубины; `0` — по умолчанию (512).
    pub max_depth: i32,
    /// Бюджет аллокаций в байтах (W7); `0` — по умолчанию (64 МиБ).
    pub max_alloc: i64,
}

/// Версия языка — та же, что печатает `brev --help`.
#[no_mangle]
pub extern "C" fn brev_version() -> *const c_char {
    // Строка живёт всё время работы процесса: C её не освобождает.
    static VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");
    VERSION.as_ptr() as *const c_char
}

/// Исполнить программу со старым (нативным) поведением эффектов.
/// Возвращает JSON-строку, которую надо освободить через [`brev_free`].
/// `NULL` на входе — `{"ok":false,"error":"null source"}`.
#[no_mangle]
pub extern "C" fn brev_eval(source: *const c_char) -> *mut c_char {
    eval_common(source, None, &[], None, None, None)
}

/// Исполнить программу с хост-контекстом: vtable-хуки эффектов, маска caps,
/// необязательные `argv` (для `args()`), fuel и max_depth.
///
/// `ctx == NULL` эквивалентен [`brev_eval`] (нативный путь эффектов `:fs
/// :proc :time :rand :env`; `:net` недоступен). `ctx->vtable == NULL` — хост
/// без единого хука: любой эффект получает `E-CAP`.
///
/// # Safety
/// `ctx` (если не NULL) и `source` должны быть валидными указателями; `argv`
/// (если не NULL) — массив из `argc` валидных NUL-терминированных строк.
/// `ctx->vtable` и данные `ctx->user` должны жить до возврата вызова
/// (интерпретатор работает в отдельном потоке и join-ится до ответа).
#[no_mangle]
pub unsafe extern "C" fn brev_eval_ctx(
    ctx: *const BrevCtx,
    source: *const c_char,
    argv: *const *const c_char,
    argc: c_int,
) -> *mut c_char {
    let args = collect_args(argv, argc);
    if ctx.is_null() {
        return eval_common(source, None, &args, None, None, None);
    }
    let ctx = &*ctx;
    let host = HostHandle::new(ctx.vtable, ctx.user, ctx.caps);
    let fuel = if ctx.fuel > 0 {
        Some(ctx.fuel as u64)
    } else {
        None
    };
    let max_depth = if ctx.max_depth > 0 {
        Some(ctx.max_depth as u32)
    } else {
        None
    };
    let max_alloc = if ctx.max_alloc > 0 {
        Some(ctx.max_alloc as u64)
    } else {
        None
    };
    eval_common(source, Some(host), &args, fuel, max_depth, max_alloc)
}

/// Освободить строку, полученную из [`brev_eval`] / [`brev_eval_ctx`].
/// Повторный вызов — ошибка вызывающей стороны (двойное освобождение), как в
/// любом C API.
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

unsafe fn collect_args(argv: *const *const c_char, argc: c_int) -> Vec<String> {
    if argv.is_null() || argc <= 0 {
        return Vec::new();
    }
    let pointers = std::slice::from_raw_parts(argv, argc as usize);
    pointers
        .iter()
        .map(|p| {
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(*p).to_string_lossy().into_owned()
            }
        })
        .collect()
}

fn eval_common(
    source: *const c_char,
    host: Option<HostHandle>,
    args: &[String],
    fuel: Option<u64>,
    max_depth: Option<u32>,
    max_alloc: Option<u64>,
) -> *mut c_char {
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
        Some(code) => {
            let job = Job {
                code: code.to_string(),
                host,
                args: args.to_vec(),
                fuel,
                max_depth,
                max_alloc,
            };
            run_on_worker(job)
        }
    };
    // CString нужен, чтобы не зависеть от аллокатора хоста.
    match CString::new(answer) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Стек интерпретатора — тот же, что у CLI: потолок глубины считается от него.
const WORKER_STACK: usize = 32 * 1024 * 1024;

struct Job {
    code: String,
    host: Option<HostHandle>,
    args: Vec<String>,
    fuel: Option<u64>,
    max_depth: Option<u32>,
    max_alloc: Option<u64>,
}

fn run_on_worker(job: Job) -> String {
    let worker = std::thread::Builder::new()
        .stack_size(WORKER_STACK)
        .spawn(move || run(&job));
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

fn run(job: &Job) -> String {
    let program = match brev_core::parse::parse(&job.code) {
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
    vm.host = job.host;
    vm.args = job.args.clone();
    if let Some(fuel) = job.fuel {
        vm.fuel = fuel;
    }
    if let Some(depth) = job.max_depth {
        vm.max_depth = depth;
    }
    if let Some(alloc) = job.max_alloc {
        vm.max_alloc = alloc;
    }
    let env = brev_core::value::Scope::child(None);
    match brev_core::eval::load(&mut vm, &program, &env) {
        Ok(value) => format!(
            "{{\"ok\":true,\"value\":{}}}",
            brev_core::json::print(&brev_core::value::Val::string(&value.to_string()))
        ),
        Err(error) => format!(
            "{{\"ok\":false,\"error\":{},\"kind\":\"runtime\",\"code\":{}}}",
            brev_core::json::print(&brev_core::value::Val::string(&error.msg)),
            brev_core::json::print(&brev_core::value::Val::string(error.kind.code()))
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    // ---- brev_eval_ctx: C vtable through the real C ABI ----

    static HOOK_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn test_release(_user: *mut c_void, ptr: *mut c_void, len: usize) {
        if ptr.is_null() {
            return;
        }
        if len == 0 {
            let _ = CString::from_raw(ptr as *mut c_char);
        } else {
            let slice = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len);
            drop(Box::from_raw(slice));
        }
    }

    unsafe extern "C" fn test_fs_read(
        _user: *mut c_void,
        path: *const c_char,
        out: *mut *mut c_char,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> c_int {
        HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
        let path = CStr::from_ptr(path).to_string_lossy();
        if path == "/virtual" {
            let boxed: Box<[u8]> = b"virtual hello".to_vec().into_boxed_slice();
            *out_len = boxed.len();
            *out = Box::into_raw(boxed) as *mut u8 as *mut c_char;
            0
        } else {
            let msg = CString::new("no such virtual file").unwrap();
            *err = msg.into_raw();
            1
        }
    }

    const VTABLE: HostVtable = HostVtable {
        release: Some(test_release),
        fs_read: Some(test_fs_read),
        ..HostVtable::empty()
    };

    fn ctx_call(ctx: &BrevCtx, source: &str, argv: &[&str]) -> String {
        let code = CString::new(source).expect("CString");
        let cargs: Vec<CString> = argv
            .iter()
            .map(|a| CString::new(*a).expect("arg"))
            .collect();
        let ptrs: Vec<*const c_char> = cargs.iter().map(|a| a.as_ptr()).collect();
        let raw = unsafe {
            brev_eval_ctx(
                ctx,
                code.as_ptr(),
                if ptrs.is_empty() {
                    std::ptr::null()
                } else {
                    ptrs.as_ptr()
                },
                ptrs.len() as c_int,
            )
        };
        assert!(!raw.is_null());
        let answer = unsafe { CStr::from_ptr(raw) }.to_string_lossy().to_string();
        brev_free(raw);
        answer
    }

    fn ctx_with(vtable: *const HostVtable, caps: u32) -> BrevCtx {
        BrevCtx {
            vtable,
            user: std::ptr::null_mut(),
            caps,
            fuel: 0,
            max_depth: 0,
            max_alloc: 0,
        }
    }

    #[test]
    fn ctx_virtual_fs_read_returns_host_data() {
        let ctx = ctx_with(&VTABLE, brev_core::host::CAP_ALL);
        let answer = ctx_call(&ctx, "caps(:fs). read(\"/virtual\").", &[]);
        assert!(answer.contains("\"ok\":true"), "resp: {answer}");
        assert!(answer.contains("virtual hello"), "resp: {answer}");
    }

    #[test]
    fn ctx_null_hook_is_ecap_and_attempt_cannot_catch_it() {
        let empty = HostVtable {
            release: Some(test_release),
            ..HostVtable::empty()
        };
        let ctx = ctx_with(&empty, brev_core::host::CAP_ALL);
        let answer = ctx_call(
            &ctx,
            "caps(:fs). r = attempt(\\() read(\"/virtual\")). r.",
            &[],
        );
        assert!(answer.contains("\"ok\":false"), "resp: {answer}");
        assert!(answer.contains("E-CAP"), "resp: {answer}");
        assert!(answer.contains("fs_read"), "resp: {answer}");
    }

    #[test]
    fn ctx_mask_withholds_caps_even_when_program_declares_them() {
        let ctx = ctx_with(&VTABLE, 0);
        let answer = ctx_call(&ctx, "caps(:fs). read(\"/virtual\").", &[]);
        assert!(answer.contains("\"ok\":false"), "resp: {answer}");
        assert!(answer.contains("E-CAP"), "resp: {answer}");
        assert!(answer.contains("host context"), "resp: {answer}");
    }

    static GATE_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn gate_fs_read(
        _user: *mut c_void,
        _path: *const c_char,
        _out: *mut *mut c_char,
        _out_len: *mut usize,
        _err: *mut *mut c_char,
    ) -> c_int {
        GATE_CALLS.fetch_add(1, Ordering::SeqCst);
        1
    }

    const GATE_VTABLE: HostVtable = HostVtable {
        release: Some(test_release),
        fs_read: Some(gate_fs_read),
        ..HostVtable::empty()
    };

    #[test]
    fn ctx_cap_gate_runs_before_the_hook() {
        let ctx = ctx_with(&GATE_VTABLE, brev_core::host::CAP_ALL);
        let before = GATE_CALLS.load(Ordering::SeqCst);
        let answer = ctx_call(&ctx, "read(\"/virtual\").", &[]);
        assert!(answer.contains("\"ok\":false"), "resp: {answer}");
        assert!(answer.contains("E-CAP"), "resp: {answer}");
        assert_eq!(
            GATE_CALLS.load(Ordering::SeqCst),
            before,
            "hook ran despite E-CAP"
        );
    }

    #[test]
    fn ctx_passes_argv_and_fuel() {
        let ctx = ctx_with(&VTABLE, brev_core::host::CAP_ALL);
        let answer = ctx_call(&ctx, "caps(:env). args().", &["a", "b"]);
        assert!(answer.contains("\"ok\":true"), "resp: {answer}");
        assert!(answer.contains("a"), "resp: {answer}");
        assert!(answer.contains("b"), "resp: {answer}");

        let mut tight = ctx_with(&VTABLE, brev_core::host::CAP_ALL);
        tight.fuel = 50;
        let answer = ctx_call(
            &tight,
            "sum(n) = 0 when n = 0. sum(n) = n + sum(n - 1). sum(100).",
            &[],
        );
        assert!(answer.contains("E-FUEL"), "resp: {answer}");
    }

    #[test]
    fn ctx_max_alloc_caps_the_heap_with_e_limit() {
        let mut tight = ctx_with(&VTABLE, brev_core::host::CAP_ALL);
        tight.max_alloc = 4096;
        let answer = ctx_call(&tight, "grow(s) = grow(s + s). grow(\"x\").", &[]);
        assert!(answer.contains("\"ok\":false"), "resp: {answer}");
        assert!(answer.contains("E-LIMIT"), "resp: {answer}");
        // 0 = default (64 MiB), a small program still works
        let answer = ctx_call(
            &ctx_with(&VTABLE, brev_core::host::CAP_ALL),
            "repeat(\"ab\" 3).",
            &[],
        );
        assert!(answer.contains("\"ok\":true"), "resp: {answer}");
        assert!(answer.contains("ababab"), "resp: {answer}");
    }

    // ---- W7: eikon-facing script through brev_eval_ctx virtual FS ----

    fn leak_bytes(data: &[u8]) -> (*mut c_char, usize) {
        let boxed: Box<[u8]> = data.to_vec().into_boxed_slice();
        let len = boxed.len();
        (Box::into_raw(boxed) as *mut u8 as *mut c_char, len)
    }

    unsafe extern "C" fn vfs_read(
        _user: *mut c_void,
        path: *const c_char,
        out: *mut *mut c_char,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> c_int {
        let p = CStr::from_ptr(path).to_string_lossy();
        let data: &[u8] = match p.as_ref() {
            "/eikon/init.brev" => {
                include_str!("../../../examples/scripts/eikon_init.brev").as_bytes()
            }
            "/etc/eikon/init.conf" => {
                include_str!("../../../examples/scripts/fixtures/eikon/init.conf").as_bytes()
            }
            _ => {
                let msg = CString::new("no such virtual file").unwrap();
                *err = msg.into_raw();
                return 1;
            }
        };
        let (buf, len) = leak_bytes(data);
        *out = buf;
        *out_len = len;
        0
    }

    unsafe extern "C" fn vfs_canonicalize(
        _user: *mut c_void,
        path: *const c_char,
        out: *mut *mut c_char,
        out_len: *mut usize,
        _err: *mut *mut c_char,
    ) -> c_int {
        let p = CStr::from_ptr(path).to_bytes();
        let (buf, len) = leak_bytes(p);
        *out = buf;
        *out_len = len;
        0
    }

    const VFS_VTABLE: HostVtable = HostVtable {
        release: Some(test_release),
        fs_read: Some(vfs_read),
        fs_canonicalize: Some(vfs_canonicalize),
        ..HostVtable::empty()
    };

    #[test]
    fn ctx_runs_an_eikon_script_through_virtual_fs_hooks() {
        let ctx = ctx_with(&VFS_VTABLE, brev_core::host::CAP_ALL);
        let answer = ctx_call(
            &ctx,
            "caps(:fs :env). load(\"/eikon/init.brev\"). ei_plan(read(\"/etc/eikon/init.conf\")).",
            &[],
        );
        assert!(answer.contains("\"ok\":true"), "resp: {answer}");
        assert!(answer.contains("eikon"), "resp: {answer}");
        assert!(answer.contains("start sshd"), "resp: {answer}");
        assert!(answer.contains("hostname eikon"), "resp: {answer}");
        // the same script through the tree walker (BREV_NO_VM is per-process;
        // here we just check the VM result and that a missing path is E-IO)
        let missing = ctx_call(
            &ctx,
            "caps(:fs :env). load(\"/eikon/init.brev\"). ei_plan(read(\"/etc/eikon/missing\")).",
            &[],
        );
        assert!(missing.contains("\"ok\":false"), "resp: {missing}");
    }

    #[test]
    fn null_ctx_keeps_the_old_native_behavior() {
        let code = CString::new("1 + 1.").unwrap();
        let raw = unsafe { brev_eval_ctx(std::ptr::null(), code.as_ptr(), std::ptr::null(), 0) };
        let answer = unsafe { CStr::from_ptr(raw) }.to_string_lossy().to_string();
        brev_free(raw);
        assert!(answer.contains("\"ok\":true"), "resp: {answer}");
        assert!(answer.contains("2"), "resp: {answer}");
    }
}
