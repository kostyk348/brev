//! W5: host effect vtable — the bridge from the interpreter to a host that is
//! not the desktop OS (eikon bare-metal kernel, sandbox, test double).
//!
//! Contract (C ABI, zero dependencies, `#[repr(C)]`):
//!
//! * Every fallible hook returns `c_int`: `0` = success, non-zero = failure.
//!   On failure the hook writes a NUL-terminated UTF-8 message into `err`
//!   (allocated by the host); the core copies it and releases it via
//!   `vtable.release(user, err, 0)`.
//! * Data buffers come back as `(ptr, out_len)` bytes; the core copies them and
//!   calls `vtable.release(user, ptr, out_len)`. A NULL `ptr` means an empty
//!   buffer. Lists (`fs_ls`) are NUL-separated entries in one buffer.
//! * A NULL hook means "the host does not provide this effect": the runtime
//!   refuses with `E-CAP` (uncatchable by `attempt`/`try`), **before** any data
//!   or side effect is touched.
//! * `release` may be NULL only if no hook ever returns an allocated pointer.
//!
//! The capability gate is checked twice: the program must declare `caps(:x)`
//! **and** the host context's `caps` mask must include bit `CAP_*` for `:x`.
//! Without a host context (plain `brev_eval` / `Vm::new()`) the native OS path
//! is used for `:fs :proc :time :rand :env`; `:net` has no native path in the
//! core (the CLI installs its own host vtable backed by `std::net`).

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::null_mut;

pub const CAP_FS: u32 = 1 << 0;
pub const CAP_TIME: u32 = 1 << 1;
pub const CAP_RAND: u32 = 1 << 2;
pub const CAP_ENV: u32 = 1 << 3;
pub const CAP_PROC: u32 = 1 << 4;
pub const CAP_NET: u32 = 1 << 5;
/// Every capability bit (the mask a friendly host grants, the program still
/// has to declare `caps(:x)` itself for each effect it calls).
pub const CAP_ALL: u32 = CAP_FS | CAP_TIME | CAP_RAND | CAP_ENV | CAP_PROC | CAP_NET;

pub type ReleaseFn = unsafe extern "C" fn(user: *mut c_void, ptr: *mut c_void, len: usize);

pub type FsReadFn = unsafe extern "C" fn(
    user: *mut c_void,
    path: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int;

pub type FsWriteFn = unsafe extern "C" fn(
    user: *mut c_void,
    path: *const c_char,
    data: *const c_char,
    data_len: usize,
    written: *mut i64,
    err: *mut *mut c_char,
) -> c_int;

pub type FsLsFn = unsafe extern "C" fn(
    user: *mut c_void,
    dir: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int;

pub type FsStatFn = unsafe extern "C" fn(
    user: *mut c_void,
    path: *const c_char,
    exists: *mut c_int,
    is_dir: *mut c_int,
    is_file: *mut c_int,
    size: *mut i64,
    err: *mut *mut c_char,
) -> c_int;

pub type FsMkdirFn =
    unsafe extern "C" fn(user: *mut c_void, path: *const c_char, err: *mut *mut c_char) -> c_int;

pub type FsCanonicalizeFn = unsafe extern "C" fn(
    user: *mut c_void,
    path: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int;

pub type ProcExecFn = unsafe extern "C" fn(
    user: *mut c_void,
    prog: *const c_char,
    argv: *const *const c_char,
    argc: usize,
    code: *mut i64,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err_out: *mut *mut c_char,
    err_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int;

pub type TimeNowFn = unsafe extern "C" fn(user: *mut c_void, secs: *mut i64) -> c_int;
pub type RandNextFn =
    unsafe extern "C" fn(user: *mut c_void, state: *mut u64, value: *mut f64) -> c_int;

pub type EnvGetFn = unsafe extern "C" fn(
    user: *mut c_void,
    key: *const c_char,
    out: *mut *mut c_char,
    out_len: *mut usize,
    found: *mut c_int,
    err: *mut *mut c_char,
) -> c_int;

pub type NetConnectFn = unsafe extern "C" fn(
    user: *mut c_void,
    host: *const c_char,
    port: i32,
    timeout_ms: i32,
    fd: *mut i64,
    err: *mut *mut c_char,
) -> c_int;

pub type NetSendFn = unsafe extern "C" fn(
    user: *mut c_void,
    fd: i64,
    data: *const c_char,
    len: usize,
    sent: *mut i64,
    err: *mut *mut c_char,
) -> c_int;

pub type NetRecvFn = unsafe extern "C" fn(
    user: *mut c_void,
    fd: i64,
    max: usize,
    closed: *mut c_int,
    out: *mut *mut c_char,
    out_len: *mut usize,
    err: *mut *mut c_char,
) -> c_int;

pub type NetCloseFn =
    unsafe extern "C" fn(user: *mut c_void, fd: i64, err: *mut *mut c_char) -> c_int;

/// The C vtables every hook lives in. Field order is part of the ABI and
/// mirrors `crates/brev-embed/include/brev.h`; never reorder, only append.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HostVtable {
    pub release: Option<ReleaseFn>,

    pub fs_read: Option<FsReadFn>,
    pub fs_write: Option<FsWriteFn>,
    pub fs_ls: Option<FsLsFn>,
    pub fs_stat: Option<FsStatFn>,
    pub fs_mkdir: Option<FsMkdirFn>,
    pub fs_canonicalize: Option<FsCanonicalizeFn>,

    pub proc_exec: Option<ProcExecFn>,

    pub time_now: Option<TimeNowFn>,
    pub rand_next: Option<RandNextFn>,
    pub env_get: Option<EnvGetFn>,

    pub net_connect: Option<NetConnectFn>,
    pub net_send: Option<NetSendFn>,
    pub net_recv: Option<NetRecvFn>,
    pub net_close: Option<NetCloseFn>,
}

/// An all-NULL table: every effect is refused with `E-CAP`. `const` so hosts
/// can start from it in static initializers and fill only the hooks they own.
impl HostVtable {
    pub const fn empty() -> HostVtable {
        HostVtable {
            release: None,
            fs_read: None,
            fs_write: None,
            fs_ls: None,
            fs_stat: None,
            fs_mkdir: None,
            fs_canonicalize: None,
            proc_exec: None,
            time_now: None,
            rand_next: None,
            env_get: None,
            net_connect: None,
            net_send: None,
            net_recv: None,
            net_close: None,
        }
    }
}

/// What a hook call can fail with. `Missing` is a capability refusal (E-CAP,
/// not catchable); `Failed` is a host/IO error (E-IO / E-RUNTIME, catchable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    Missing(&'static str),
    Failed(String),
}

impl HookError {
    pub fn message(&self) -> String {
        match self {
            HookError::Missing(hook) => format!("host vtable has no `{}` hook", hook),
            HookError::Failed(msg) => msg.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stat {
    pub exists: bool,
    pub is_dir: bool,
    pub is_file: bool,
    pub size: i64,
}

#[derive(Debug, Clone)]
pub struct ProcOut {
    pub code: i64,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// Owned, copyable view of a host context. Pointer validity is the caller's
/// contract: the vtable and `user` data must outlive every evaluation that
/// uses this handle. `brev_eval_ctx` enforces this by joining its worker
/// thread before returning.
#[derive(Clone, Copy, Debug)]
pub struct HostHandle {
    pub vtable: *const HostVtable,
    pub user: *mut c_void,
    pub caps: u32,
}

// The handle is only a pair of raw pointers; sharing it with the interpreter
// worker thread is safe under the caller's lifetime contract above.
unsafe impl Send for HostHandle {}

impl HostHandle {
    pub const fn new(vtable: *const HostVtable, user: *mut c_void, caps: u32) -> Self {
        HostHandle { vtable, user, caps }
    }

    fn vt(&self) -> Option<&HostVtable> {
        if self.vtable.is_null() {
            None
        } else {
            Some(unsafe { &*self.vtable })
        }
    }

    fn release(&self, ptr: *mut c_char, len: usize) {
        if ptr.is_null() {
            return;
        }
        if let Some(vt) = self.vt() {
            if let Some(rel) = vt.release {
                unsafe { rel(self.user, ptr as *mut c_void, len) };
            }
        }
    }

    fn cpath(&self, hook: &'static str, text: &str) -> Result<CString, HookError> {
        CString::new(text).map_err(|_| HookError::Failed(format!("`{}`: path contains NUL", hook)))
    }

    unsafe fn take_buf(&self, out: *mut c_char, len: usize) -> Result<Vec<u8>, HookError> {
        if out.is_null() {
            if len == 0 {
                return Ok(Vec::new());
            }
            return Err(HookError::Failed(
                "host returned NULL buffer with non-zero length".to_string(),
            ));
        }
        let bytes = std::slice::from_raw_parts(out as *const u8, len).to_vec();
        self.release(out, len);
        Ok(bytes)
    }

    unsafe fn take_err(&self, err: *mut c_char) -> Option<String> {
        if err.is_null() {
            return None;
        }
        let text = CStr::from_ptr(err).to_string_lossy().into_owned();
        self.release(err, 0);
        Some(text)
    }

    unsafe fn failure(
        &self,
        hook: &'static str,
        err: *mut c_char,
        out: *mut c_char,
        out_len: usize,
    ) -> HookError {
        if !out.is_null() {
            self.release(out, out_len);
        }
        match self.take_err(err) {
            Some(text) if !text.is_empty() => HookError::Failed(text),
            _ => HookError::Failed(format!("host `{}` hook failed", hook)),
        }
    }

    fn missing(hook: &'static str) -> HookError {
        HookError::Missing(hook)
    }

    // ---- fs ----

    pub fn fs_read(&self, path: &str) -> Result<Vec<u8>, HookError> {
        let hook = "fs_read";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_read else {
            return Err(Self::missing(hook));
        };
        let cpath = self.cpath(hook, path)?;
        let (mut out, mut len, mut err) = (null_mut(), 0usize, null_mut());
        let rc = unsafe { f(self.user, cpath.as_ptr(), &mut out, &mut len, &mut err) };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, len) });
        }
        unsafe { self.take_buf(out, len) }
    }

    pub fn fs_write(&self, path: &str, data: &[u8]) -> Result<i64, HookError> {
        let hook = "fs_write";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_write else {
            return Err(Self::missing(hook));
        };
        let cpath = self.cpath(hook, path)?;
        let (mut written, mut err) = (0i64, null_mut());
        let rc = unsafe {
            f(
                self.user,
                cpath.as_ptr(),
                data.as_ptr() as *const c_char,
                data.len(),
                &mut written,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(written)
    }

    pub fn fs_ls(&self, dir: &str) -> Result<Vec<String>, HookError> {
        let hook = "fs_ls";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_ls else {
            return Err(Self::missing(hook));
        };
        let cdir = self.cpath(hook, dir)?;
        let (mut out, mut len, mut err) = (null_mut(), 0usize, null_mut());
        let rc = unsafe { f(self.user, cdir.as_ptr(), &mut out, &mut len, &mut err) };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, len) });
        }
        let bytes = unsafe { self.take_buf(out, len) }?;
        Ok(bytes
            .split(|b| *b == 0)
            .filter(|chunk| !chunk.is_empty())
            .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
            .collect())
    }

    pub fn fs_stat(&self, path: &str) -> Result<Stat, HookError> {
        let hook = "fs_stat";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_stat else {
            return Err(Self::missing(hook));
        };
        let cpath = self.cpath(hook, path)?;
        let (mut exists, mut is_dir, mut is_file, mut size) = (0, 0, 0, 0i64);
        let mut err = null_mut();
        let rc = unsafe {
            f(
                self.user,
                cpath.as_ptr(),
                &mut exists,
                &mut is_dir,
                &mut is_file,
                &mut size,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(Stat {
            exists: exists != 0,
            is_dir: is_dir != 0,
            is_file: is_file != 0,
            size,
        })
    }

    pub fn fs_mkdir(&self, path: &str) -> Result<(), HookError> {
        let hook = "fs_mkdir";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_mkdir else {
            return Err(Self::missing(hook));
        };
        let cpath = self.cpath(hook, path)?;
        let mut err = null_mut();
        let rc = unsafe { f(self.user, cpath.as_ptr(), &mut err) };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(())
    }

    pub fn fs_canonicalize(&self, path: &str) -> Result<String, HookError> {
        let hook = "fs_canonicalize";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.fs_canonicalize else {
            return Err(Self::missing(hook));
        };
        let cpath = self.cpath(hook, path)?;
        let (mut out, mut len, mut err) = (null_mut(), 0usize, null_mut());
        let rc = unsafe { f(self.user, cpath.as_ptr(), &mut out, &mut len, &mut err) };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, len) });
        }
        let bytes = unsafe { self.take_buf(out, len) }?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    // ---- proc ----

    pub fn proc_exec(&self, prog: &str, args: &[String]) -> Result<ProcOut, HookError> {
        let hook = "proc_exec";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.proc_exec else {
            return Err(Self::missing(hook));
        };
        let cprog = self.cpath(hook, prog)?;
        let mut cargs = Vec::with_capacity(args.len());
        for a in args {
            cargs.push(self.cpath(hook, a)?);
        }
        let ptrs: Vec<*const c_char> = cargs.iter().map(|a| a.as_ptr()).collect();
        let (mut code, mut out, mut out_len) = (0i64, null_mut(), 0usize);
        let (mut err_out, mut err_len) = (null_mut(), 0usize);
        let mut err = null_mut();
        let rc = unsafe {
            f(
                self.user,
                cprog.as_ptr(),
                if ptrs.is_empty() {
                    std::ptr::null()
                } else {
                    ptrs.as_ptr()
                },
                ptrs.len(),
                &mut code,
                &mut out,
                &mut out_len,
                &mut err_out,
                &mut err_len,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, out_len) });
        }
        let stdout = unsafe { self.take_buf(out, out_len) }?;
        let stderr = unsafe { self.take_buf(err_out, err_len) }?;
        Ok(ProcOut {
            code,
            out: stdout,
            err: stderr,
        })
    }

    // ---- time / rand / env ----

    pub fn time_now(&self) -> Result<i64, HookError> {
        let hook = "time_now";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.time_now else {
            return Err(Self::missing(hook));
        };
        let mut secs = 0i64;
        let rc = unsafe { f(self.user, &mut secs) };
        if rc != 0 {
            return Err(HookError::Failed("host `time_now` hook failed".to_string()));
        }
        Ok(secs)
    }

    pub fn rand_next(&self, state: &mut u64) -> Result<f64, HookError> {
        let hook = "rand_next";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.rand_next else {
            return Err(Self::missing(hook));
        };
        let mut value = 0.0f64;
        let rc = unsafe { f(self.user, state as *mut u64, &mut value) };
        if rc != 0 {
            return Err(HookError::Failed(
                "host `rand_next` hook failed".to_string(),
            ));
        }
        Ok(value)
    }

    pub fn env_get(&self, key: &str) -> Result<Option<Vec<u8>>, HookError> {
        let hook = "env_get";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.env_get else {
            return Err(Self::missing(hook));
        };
        let ckey = self.cpath(hook, key)?;
        let (mut out, mut len, mut found, mut err) = (null_mut(), 0usize, 0, null_mut());
        let rc = unsafe {
            f(
                self.user,
                ckey.as_ptr(),
                &mut out,
                &mut len,
                &mut found,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, len) });
        }
        if found == 0 {
            if !out.is_null() {
                self.release(out, len);
            }
            return Ok(None);
        }
        unsafe { self.take_buf(out, len) }.map(Some)
    }

    // ---- net (TCP only; HTTP is built on top in eval) ----

    pub fn net_connect(&self, host: &str, port: i32, timeout_ms: i32) -> Result<i64, HookError> {
        let hook = "net_connect";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.net_connect else {
            return Err(Self::missing(hook));
        };
        let chost = self.cpath(hook, host)?;
        let mut fd = 0i64;
        let mut err = null_mut();
        let rc = unsafe {
            f(
                self.user,
                chost.as_ptr(),
                port,
                timeout_ms,
                &mut fd,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(fd)
    }

    pub fn net_send(&self, fd: i64, data: &[u8]) -> Result<i64, HookError> {
        let hook = "net_send";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.net_send else {
            return Err(Self::missing(hook));
        };
        let mut sent = 0i64;
        let mut err = null_mut();
        let rc = unsafe {
            f(
                self.user,
                fd,
                data.as_ptr() as *const c_char,
                data.len(),
                &mut sent,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(sent)
    }

    pub fn net_recv(&self, fd: i64, max: usize) -> Result<(Vec<u8>, bool), HookError> {
        let hook = "net_recv";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.net_recv else {
            return Err(Self::missing(hook));
        };
        let (mut closed, mut out, mut out_len, mut err) = (0, null_mut(), 0usize, null_mut());
        let rc = unsafe {
            f(
                self.user,
                fd,
                max,
                &mut closed,
                &mut out,
                &mut out_len,
                &mut err,
            )
        };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, out, out_len) });
        }
        let bytes = unsafe { self.take_buf(out, out_len) }?;
        Ok((bytes, closed != 0))
    }

    pub fn net_close(&self, fd: i64) -> Result<(), HookError> {
        let hook = "net_close";
        let Some(vt) = self.vt() else {
            return Err(Self::missing(hook));
        };
        let Some(f) = vt.net_close else {
            return Err(Self::missing(hook));
        };
        let mut err = null_mut();
        let rc = unsafe { f(self.user, fd, &mut err) };
        if rc != 0 {
            return Err(unsafe { self.failure(hook, err, null_mut(), 0) });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::Cap;
    use crate::eval::{load, Vm};
    use crate::parse::parse;
    use crate::value::Scope;

    fn run_with(vm: &mut Vm, source: &str) -> Result<crate::value::Val, crate::error::Error> {
        let program = parse(source).expect("parse");
        let env = Scope::child(None);
        load(vm, &program, &env)
    }

    #[test]
    fn capability_bits_match_the_c_vtable_mask() {
        assert_eq!(Cap::Fs.bit(), CAP_FS);
        assert_eq!(Cap::Time.bit(), CAP_TIME);
        assert_eq!(Cap::Rand.bit(), CAP_RAND);
        assert_eq!(Cap::Env.bit(), CAP_ENV);
        assert_eq!(Cap::Proc.bit(), CAP_PROC);
        assert_eq!(Cap::Net.bit(), CAP_NET);
        assert_eq!(Cap::all().iter().fold(0, |m, c| m | c.bit()), CAP_ALL);
    }

    // ---- shared Rust test host: one virtual file + full TCP via std::net ----

    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    static READS: AtomicUsize = AtomicUsize::new(0);
    static NET: OnceLock<Mutex<(i64, HashMap<i64, TcpStream>)>> = OnceLock::new();

    fn net_state() -> &'static Mutex<(i64, HashMap<i64, TcpStream>)> {
        NET.get_or_init(|| Mutex::new((1, HashMap::new())))
    }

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

    fn put_bytes(data: &[u8]) -> *mut c_char {
        if data.is_empty() {
            return null_mut();
        }
        let boxed: Box<[u8]> = data.to_vec().into_boxed_slice();
        Box::into_raw(boxed) as *mut u8 as *mut c_char
    }

    fn put_err(err: *mut *mut c_char, msg: &str) {
        if err.is_null() {
            return;
        }
        let text = CString::new(msg.replace('\0', " ")).unwrap_or_default();
        unsafe { *err = text.into_raw() };
    }

    unsafe extern "C" fn test_fs_read(
        _user: *mut c_void,
        path: *const c_char,
        out: *mut *mut c_char,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> c_int {
        READS.fetch_add(1, Ordering::SeqCst);
        let path = CStr::from_ptr(path).to_string_lossy();
        if path == "/virtual" {
            let data = b"virtual hello";
            *out = put_bytes(data);
            *out_len = data.len();
            0
        } else {
            put_err(err, "no such virtual file");
            1
        }
    }

    unsafe extern "C" fn test_net_connect(
        _user: *mut c_void,
        host: *const c_char,
        port: i32,
        timeout_ms: i32,
        fd: *mut i64,
        err: *mut *mut c_char,
    ) -> c_int {
        let host = CStr::from_ptr(host).to_string_lossy().into_owned();
        let addr = format!("{}:{}", host, port);
        let timeout = std::time::Duration::from_millis(if timeout_ms > 0 {
            timeout_ms as u64
        } else {
            5000
        });
        let stream = match TcpStream::connect(&addr) {
            Ok(s) => s,
            Err(e) => {
                put_err(err, &format!("connect {}: {}", addr, e));
                return 1;
            }
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let mut state = net_state().lock().unwrap_or_else(|e| e.into_inner());
        let id = state.0;
        state.0 += 1;
        state.1.insert(id, stream);
        *fd = id;
        0
    }

    unsafe extern "C" fn test_net_send(
        _user: *mut c_void,
        fd: i64,
        data: *const c_char,
        len: usize,
        sent: *mut i64,
        err: *mut *mut c_char,
    ) -> c_int {
        let bytes = std::slice::from_raw_parts(data as *const u8, len);
        let mut state = net_state().lock().unwrap_or_else(|e| e.into_inner());
        let Some(stream) = state.1.get_mut(&fd) else {
            put_err(err, "bad fd");
            return 1;
        };
        match stream.write_all(bytes) {
            Ok(()) => {
                *sent = bytes.len() as i64;
                0
            }
            Err(e) => {
                put_err(err, &e.to_string());
                1
            }
        }
    }

    unsafe extern "C" fn test_net_recv(
        _user: *mut c_void,
        fd: i64,
        max: usize,
        closed: *mut c_int,
        out: *mut *mut c_char,
        out_len: *mut usize,
        err: *mut *mut c_char,
    ) -> c_int {
        let mut buf = vec![0u8; max.clamp(1, 1 << 20)];
        let mut state = net_state().lock().unwrap_or_else(|e| e.into_inner());
        let Some(stream) = state.1.get_mut(&fd) else {
            put_err(err, "bad fd");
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
                buf.truncate(n);
                *out = put_bytes(&buf);
                *out_len = n;
                0
            }
            Err(e) => {
                put_err(err, &e.to_string());
                1
            }
        }
    }

    unsafe extern "C" fn test_net_close(
        _user: *mut c_void,
        fd: i64,
        _err: *mut *mut c_char,
    ) -> c_int {
        let mut state = net_state().lock().unwrap_or_else(|e| e.into_inner());
        match state.1.remove(&fd) {
            Some(_) => 0,
            None => 1,
        }
    }

    const FS_VTABLE: HostVtable = HostVtable {
        release: Some(test_release),
        fs_read: Some(test_fs_read),
        fs_write: None,
        fs_ls: None,
        fs_stat: None,
        fs_mkdir: None,
        fs_canonicalize: None,
        proc_exec: None,
        time_now: None,
        rand_next: None,
        env_get: None,
        net_connect: Some(test_net_connect),
        net_send: Some(test_net_send),
        net_recv: Some(test_net_recv),
        net_close: Some(test_net_close),
    };

    fn host_with_fs() -> HostHandle {
        HostHandle::new(&FS_VTABLE as *const HostVtable, null_mut(), CAP_ALL)
    }

    #[test]
    fn host_vtable_reads_a_virtual_file() {
        let mut vm = Vm::new();
        vm.host = Some(host_with_fs());
        let value = run_with(&mut vm, "caps(:fs).\nread(\"/virtual\").").expect("virtual read");
        assert_eq!(value.render(), "virtual hello");
    }

    #[test]
    fn vm_and_tree_use_the_same_hook() {
        // A clause body is compiled to bytecode by default; force the tree
        // walker via `vm_disabled` and require the identical virtual answer.
        let source = "caps(:fs).\nget_it() = read(\"/virtual\").\nget_it().";
        let mut vms = Vm::new();
        vms.host = Some(host_with_fs());
        let from_vm = run_with(&mut vms, source).expect("vm");
        let mut tree = Vm::new();
        tree.host = Some(host_with_fs());
        tree.vm_disabled = true;
        let from_tree = run_with(&mut tree, source).expect("tree");
        assert_eq!(from_vm.render(), "virtual hello");
        assert_eq!(from_tree.render(), from_vm.render());
    }

    static GATE_NET_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn gate_net_connect(
        _user: *mut c_void,
        _host: *const c_char,
        _port: i32,
        _timeout_ms: i32,
        _fd: *mut i64,
        _err: *mut *mut c_char,
    ) -> c_int {
        GATE_NET_CALLS.fetch_add(1, Ordering::SeqCst);
        1
    }

    #[test]
    fn net_cap_gate_runs_before_the_net_hook() {
        let vtable = HostVtable {
            release: Some(test_release),
            net_connect: Some(gate_net_connect),
            ..HostVtable::empty()
        };
        let handle = HostHandle::new(&vtable as *const HostVtable, null_mut(), CAP_ALL);
        let before = GATE_NET_CALLS.load(Ordering::SeqCst);
        let mut vm = Vm::new();
        vm.host = Some(handle);
        let err = run_with(&mut vm, "http_get(\"http://127.0.0.1:1/\").")
            .expect_err("must be denied without caps(:net)");
        assert_eq!(err.kind, crate::error::ErrKind::Capability);
        assert_eq!(
            GATE_NET_CALLS.load(Ordering::SeqCst),
            before,
            "net_connect hook must not run without caps(:net)"
        );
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

    #[test]
    fn missing_declared_cap_is_denied_before_the_hook_runs() {
        let vtable = HostVtable {
            release: Some(test_release),
            fs_read: Some(gate_fs_read),
            ..HostVtable::empty()
        };
        let handle = HostHandle::new(&vtable as *const HostVtable, null_mut(), CAP_ALL);
        let before = GATE_CALLS.load(Ordering::SeqCst);
        let mut vm = Vm::new();
        vm.host = Some(handle);
        let err = run_with(&mut vm, "read(\"/virtual\").").expect_err("must be denied");
        assert_eq!(err.kind, crate::error::ErrKind::Capability);
        assert_eq!(
            GATE_CALLS.load(Ordering::SeqCst),
            before,
            "hook must not run without caps(:fs)"
        );
    }

    #[test]
    fn null_hook_is_an_uncatchable_capability_refusal() {
        let vtable = HostVtable {
            release: Some(test_release),
            ..HostVtable::empty()
        };
        let handle = HostHandle::new(&vtable as *const HostVtable, null_mut(), CAP_ALL);
        // `attempt` must NOT catch a missing host hook: it is a sandbox refusal.
        let mut vm = Vm::new();
        vm.host = Some(handle);
        let err = run_with(
            &mut vm,
            "caps(:fs).\nr = attempt(\\() read(\"/virtual\")).\nr.",
        )
        .expect_err("E-CAP must escape attempt");
        assert_eq!(err.kind, crate::error::ErrKind::Capability);
        assert!(err.msg.contains("fs_read"), "msg: {}", err.msg);
    }

    #[test]
    fn host_caps_mask_denies_an_effect_even_when_declared() {
        let handle = HostHandle::new(&FS_VTABLE as *const HostVtable, null_mut(), CAP_PROC);
        let mut vm = Vm::new();
        vm.host = Some(handle);
        let err = run_with(&mut vm, "caps(:fs).\nread(\"/virtual\").").expect_err("denied");
        assert_eq!(err.kind, crate::error::ErrKind::Capability);
        assert!(err.msg.contains("host context"), "msg: {}", err.msg);
    }

    fn spawn_http_server(body: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nX-Test: yes\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[test]
    fn http_get_goes_through_the_net_vtable_hooks() {
        let port = spawn_http_server("hello from host");
        let mut vm = Vm::new();
        vm.host = Some(host_with_fs());
        let source = format!(
            "caps(:net).\nr = http_get(\"http://127.0.0.1:{}/path\").\nstr(get(\"status\" r)) + \"|\" + get(\"body\" r) + \"|\" + get(\"x-test\" get(\"headers\" r)).",
            port
        );
        let value = run_with(&mut vm, &source).expect("http_get");
        assert_eq!(value.render(), "200|hello from host|yes");
    }

    #[test]
    fn http_get_stops_at_content_length_even_if_server_keeps_socket_open() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let response = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: keep-alive\r\n\r\nhelloEXTRA";
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                // Hold the connection open long enough that waiting for EOF
                // (or the 5 s timeout) would be observable.
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        let mut vm = Vm::new();
        vm.host = Some(host_with_fs());
        let source = format!(
            "caps(:net).\nr = http_get(\"http://127.0.0.1:{}/\", 1000).\nstr(get(\"status\" r)) + \"|\" + get(\"body\" r).",
            port
        );
        let started = std::time::Instant::now();
        let value = run_with(&mut vm, &source).expect("http_get");
        assert_eq!(value.render(), "200|hello");
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "http_get waited for EOF instead of Content-Length"
        );
        server.join().expect("server");
    }

    #[test]
    fn tcp_round_trip_and_close_without_leaks() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 4];
            stream.read_exact(&mut buf).expect("read");
            stream.write_all(&buf).expect("write");
        });
        let mut vm = Vm::new();
        vm.host = Some(host_with_fs());
        let source = format!(
            "caps(:net).\nfd = net_connect(\"127.0.0.1\" {}).\nsent = tcp_send(fd \"ping\").\ngot = tcp_recv(fd 4).\ntcp_close(fd).\nstr(fd) + \"|\" + str(sent) + \"|\" + got.",
            port
        );
        let value = run_with(&mut vm, &source).expect("tcp");
        server.join().expect("server");
        let rendered = value.render();
        let mut parts = rendered.split('|');
        let fd: i64 = parts.next().unwrap_or("").parse().expect("fd");
        assert_eq!(parts.collect::<Vec<_>>().join("|"), "4|ping");
        let state = net_state().lock().unwrap_or_else(|e| e.into_inner());
        assert!(!state.1.contains_key(&fd), "fd {} must be closed", fd);
    }

    #[test]
    fn http_get_transport_error_is_a_value_not_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener); // nobody listens here now
        let mut vm = Vm::new();
        vm.host = Some(host_with_fs());
        let source = format!(
            "caps(:net).\nr = http_get(\"http://127.0.0.1:{}/\", 200).\nstr(get(\"status\" r)) + \"|\" + str(has(\"error\" r)) + \"|\" + get(\"body\" r).",
            port
        );
        let value = run_with(&mut vm, &source).expect("value result");
        assert_eq!(value.render(), "0|true|");
    }

    #[test]
    fn net_without_a_host_is_a_capability_refusal() {
        let mut vm = Vm::new();
        let err = run_with(&mut vm, "caps(:net).\nhttp_get(\"http://127.0.0.1:1/\").")
            .expect_err("no native net");
        assert_eq!(err.kind, crate::error::ErrKind::Capability);
    }
}
