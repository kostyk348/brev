//! Native host for the CLI: the same `HostVtable` the embedder/eikon fills,
//! implemented on `std::fs` / `std::process` / `std::net`.
//!
//! Why the CLI goes through the vtable at all: the rule "быстрый путь не
//! переписывает семантику" — the VM and the tree walker call the same hook,
//! and the CLI exercises the exact contract that a bare-metal host implements.
//! `brev-core` itself never links OS networking; `std::net` lives here.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use brev_core::host::{HostHandle, HostVtable, CAP_ALL};

static NET: OnceLock<Mutex<(i64, HashMap<i64, TcpStream>)>> = OnceLock::new();

fn net_state() -> &'static Mutex<(i64, HashMap<i64, TcpStream>)> {
    NET.get_or_init(|| Mutex::new((1, HashMap::new())))
}

fn lock_net() -> std::sync::MutexGuard<'static, (i64, HashMap<i64, TcpStream>)> {
    net_state().lock().unwrap_or_else(|e| e.into_inner())
}

unsafe fn put_bytes(out: *mut *mut c_char, out_len: *mut usize, data: &[u8]) {
    if data.is_empty() {
        *out = null_mut();
        *out_len = 0;
        return;
    }
    let boxed: Box<[u8]> = data.to_vec().into_boxed_slice();
    let len = boxed.len();
    *out = Box::into_raw(boxed) as *mut u8 as *mut c_char;
    *out_len = len;
}

unsafe fn put_err(err: *mut *mut c_char, message: &str) {
    if err.is_null() {
        return;
    }
    let text = CString::new(message.replace('\0', " ")).unwrap_or_default();
    *err = text.into_raw();
}

unsafe extern "C" fn cli_release(_user: *mut c_void, ptr: *mut c_void, len: usize) {
    if ptr.is_null() {
        return;
    }
    // Error strings are CStrings (len 0); data buffers are Box<[u8]> (len > 0).
    if len == 0 {
        let _ = CString::from_raw(ptr as *mut c_char);
    } else {
        let slice = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len);
        drop(Box::from_raw(slice));
    }
}

unsafe extern "C" fn cli_fs_read(
    _user: *mut c_void,
    path: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    match std::fs::read(&path) {
        Ok(bytes) => {
            put_bytes(out, out_len, &bytes);
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_fs_write(
    _user: *mut c_void,
    path: *const c_char,
    data: *const c_char,
    data_len: usize,
    written: *mut i64,
    err: *mut *mut c_char,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    let bytes = std::slice::from_raw_parts(data as *const u8, data_len);
    match std::fs::write(&path, bytes) {
        Ok(()) => {
            *written = data_len as i64;
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_fs_ls(
    _user: *mut c_void,
    dir: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int {
    let dir = CStr::from_ptr(dir).to_string_lossy().into_owned();
    let read = match std::fs::read_dir(&dir) {
        Ok(read) => read,
        Err(e) => {
            put_err(err, &format!("{}", e));
            return 1;
        }
    };
    let mut buf: Vec<u8> = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        buf.extend_from_slice(name.as_bytes());
        buf.push(0);
    }
    put_bytes(out, out_len, &buf);
    0
}

unsafe extern "C" fn cli_fs_stat(
    _user: *mut c_void,
    path: *const c_char,
    exists: *mut c_int,
    is_dir: *mut c_int,
    is_file: *mut c_int,
    size: *mut i64,
    _err: *mut *mut c_char,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    match std::fs::metadata(&path) {
        Ok(meta) => {
            *exists = 1;
            *is_dir = if meta.is_dir() { 1 } else { 0 };
            *is_file = if meta.is_file() { 1 } else { 0 };
            *size = meta.len() as i64;
        }
        Err(_) => {
            *exists = 0;
            *is_dir = 0;
            *is_file = 0;
            *size = 0;
        }
    }
    0
}

unsafe extern "C" fn cli_fs_mkdir(
    _user: *mut c_void,
    path: *const c_char,
    err: *mut *mut c_char,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    match std::fs::create_dir_all(&path) {
        Ok(()) => 0,
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_fs_canonicalize(
    _user: *mut c_void,
    path: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int {
    let path = CStr::from_ptr(path).to_string_lossy().into_owned();
    match std::fs::canonicalize(&path) {
        Ok(abs) => {
            let text = abs.to_string_lossy();
            put_bytes(out, out_len, text.as_bytes());
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_proc_exec(
    _user: *mut c_void,
    prog: *const c_char,
    argv: *const *const c_char,
    argc: usize,
    code: *mut i64,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err_out: *mut *mut c_char,
    err_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int {
    let prog = CStr::from_ptr(prog).to_string_lossy().into_owned();
    let mut cmd = std::process::Command::new(&prog);
    if argc > 0 && !argv.is_null() {
        let pointers = std::slice::from_raw_parts(argv, argc);
        for pointer in pointers {
            let arg = CStr::from_ptr(*pointer).to_string_lossy().into_owned();
            cmd.arg(arg);
        }
    }
    match cmd.output() {
        Ok(output) => {
            *code = output.status.code().unwrap_or(-1) as i64;
            put_bytes(out, out_len, &output.stdout);
            put_bytes(err_out, err_len, &output.stderr);
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_time_now(_user: *mut c_void, secs: *mut i64) -> c_int {
    *secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    0
}

unsafe extern "C" fn cli_rand_next(_user: *mut c_void, state: *mut u64, value: *mut f64) -> c_int {
    // Same xorshift64* step as the historical native path: deterministic for
    // the same initial seed whether the host is in-process or virtual.
    let mut x = (*state) | 1;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    *value = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64;
    0
}

unsafe extern "C" fn cli_env_get(
    _user: *mut c_void,
    key: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    found: *mut c_int,
    _err: *mut *mut c_char,
) -> c_int {
    let key = CStr::from_ptr(key).to_string_lossy().into_owned();
    match std::env::var(&key) {
        Ok(value) => {
            put_bytes(out, out_len, value.as_bytes());
            *found = 1;
        }
        Err(_) => {
            *out = null_mut();
            *out_len = 0;
            *found = 0;
        }
    }
    0
}

unsafe extern "C" fn cli_net_connect(
    _user: *mut c_void,
    host: *const c_char,
    port: i32,
    timeout_ms: i32,
    fd: *mut i64,
    err: *mut *mut c_char,
) -> c_int {
    let host = CStr::from_ptr(host).to_string_lossy().into_owned();
    let timeout = if timeout_ms > 0 {
        timeout_ms as u64
    } else {
        5000
    };
    let duration = Duration::from_millis(timeout);
    let addrs = match (host.as_str(), port as u16).to_socket_addrs() {
        Ok(addrs) => addrs.collect::<Vec<_>>(),
        Err(e) => {
            put_err(err, &format!("resolve {}:{}: {}", host, port, e));
            return 1;
        }
    };
    let mut last_err = format!("no addresses for {}:{}", host, port);
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, duration) {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(duration));
                let _ = stream.set_write_timeout(Some(duration));
                let mut state = lock_net();
                let id = state.0;
                state.0 += 1;
                state.1.insert(id, stream);
                *fd = id;
                return 0;
            }
            Err(e) => last_err = format!("connect {}: {}", addr, e),
        }
    }
    put_err(err, &last_err);
    1
}

unsafe extern "C" fn cli_net_send(
    _user: *mut c_void,
    fd: i64,
    data: *const c_char,
    len: usize,
    sent: *mut i64,
    err: *mut *mut c_char,
) -> c_int {
    let bytes = std::slice::from_raw_parts(data as *const u8, len);
    let mut state = lock_net();
    let Some(stream) = state.1.get_mut(&fd) else {
        put_err(err, &format!("unknown fd {}", fd));
        return 1;
    };
    match stream.write_all(bytes) {
        Ok(()) => {
            *sent = len as i64;
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_net_recv(
    _user: *mut c_void,
    fd: i64,
    max: usize,
    closed: *mut c_int,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int {
    let max = max.clamp(1, 1 << 20);
    let mut buf = vec![0u8; max];
    let mut state = lock_net();
    let Some(stream) = state.1.get_mut(&fd) else {
        put_err(err, &format!("unknown fd {}", fd));
        return 1;
    };
    match stream.read(&mut buf) {
        Ok(0) => {
            *closed = 1;
            *out = null_mut();
            *out_len = 0;
            0
        }
        Ok(n) => {
            put_bytes(out, out_len, &buf[..n]);
            *out_len = n;
            0
        }
        Err(e) => {
            put_err(err, &format!("{}", e));
            1
        }
    }
}

unsafe extern "C" fn cli_net_close(_user: *mut c_void, fd: i64, err: *mut *mut c_char) -> c_int {
    let mut state = lock_net();
    match state.1.remove(&fd) {
        Some(_stream) => 0,
        None => {
            put_err(err, &format!("unknown fd {}", fd));
            1
        }
    }
}

static CLI_VTABLE: HostVtable = HostVtable {
    release: Some(cli_release),
    fs_read: Some(cli_fs_read),
    fs_write: Some(cli_fs_write),
    fs_ls: Some(cli_fs_ls),
    fs_stat: Some(cli_fs_stat),
    fs_mkdir: Some(cli_fs_mkdir),
    fs_canonicalize: Some(cli_fs_canonicalize),
    proc_exec: Some(cli_proc_exec),
    time_now: Some(cli_time_now),
    rand_next: Some(cli_rand_next),
    env_get: Some(cli_env_get),
    net_connect: Some(cli_net_connect),
    net_send: Some(cli_net_send),
    net_recv: Some(cli_net_recv),
    net_close: Some(cli_net_close),
};

/// Host handle granting all capabilities (the program still declares
/// `caps(:x)` itself). Used by every CLI command that executes code.
pub fn native_host() -> HostHandle {
    HostHandle::new(&CLI_VTABLE as *const HostVtable, null_mut(), CAP_ALL)
}
