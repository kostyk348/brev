//! `brev test` — a tiny test framework in the language itself (W1-test).
//!
//! Two forms are recognised at statement level:
//!
//! ```text
//! test name() = expr.            # passes iff expr is truthy (assertTrue style)
//! test_got("name", got, want).   # passes iff got and want are equal
//! ```
//!
//! Grammar note: in `test f() = xs|map(g) = want.` the trailing comparison is
//! absorbed by the pipe stage — wrap the pipe in parentheses when comparing:
//! `test f() = (xs|map(g)) = want.`
//!
//! How it works without touching the parser: the runner rewrites the test
//! forms into plain uniquely-named bindings (`__brev_case_0 = expr.`), parses
//! the rewritten source with the regular parser, and keeps the bodies. The
//! file's definitions (clauses, records, macros, bindings, `caps(...)` and
//! top-level `load(...)`) are loaded once into a template image; every case
//! then runs in a *fresh* VM with a child environment, so one test can never
//! poison the image, fuel budget or caps of another. Fuel is per test
//! (default 10M steps, `--fuel N` overrides); a dead test fails its own case
//! only. Order of cases = order of registration, so the report is
//! deterministic.
//!
//! CLI contract (`brev test <file.brev>...`): exit 0 all green · 1 failed
//! cases or read/load error · 3 parse error. `--json` prints one report
//! object with per-case fields `name`, `ok`, `got`, `want`, `line`.
//!
//! Reserved: a source containing the binding prefix `__brev_` is rejected,
//! and `test`/`test_got` at statement start always introduce a test form.

use std::collections::HashMap;
use std::time::Instant;

use crate::error::{json_escape_into, ErrKind, Error};
use crate::eval::{eval, load, Vm};
use crate::parse::{parse, Item, Program};
use crate::value::{val_eq, Env, Scope, Val};

/// Reserved binding prefix: rewritten test forms become bindings with these
/// names, so user code must not use them.
const PFX: &str = "__brev_";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// `test name() = expr.`
    Assert,
    /// `test_got(name, got, want).`
    Got,
}

/// One collected test case, ready to run.
#[derive(Debug)]
pub struct CaseSpec {
    kind: Kind,
    /// Static name of an `Assert` case (`test add_works() = ...`).
    name_static: Option<String>,
    /// Name expression of a `Got` case (evaluated per run, must be a string).
    name_expr: Option<Val>,
    body: Option<Val>,
    got: Option<Val>,
    want: Option<Val>,
    pub line: u32,
}

/// The parsed program plus every registered case.
#[derive(Debug)]
pub struct Prepared {
    program: Program,
    cases: Vec<CaseSpec>,
}

/// Scan, rewrite and parse a test source.
pub fn prepare(src: &str) -> Result<Prepared, Error> {
    if src.contains(PFX) {
        return Err(Error::new(
            ErrKind::Read,
            format!("the name prefix `{}` is reserved for the test runner", PFX),
        )
        .hint("rename your own bindings that start with __brev_"));
    }
    let stmts = split_statements(src);
    let mut rewritten = String::with_capacity(src.len() + 64);
    let mut raw: Vec<RawCase> = Vec::new();
    let mut last = 0usize;
    for st in &stmts {
        rewritten.push_str(&src[last..st.start]);
        let terminated = st.term < src.len();
        let stmt_text = if terminated {
            &src[st.start..=st.term]
        } else {
            &src[st.start..]
        };
        match classify(stmt_text, terminated, st.line)? {
            Form::Plain => rewritten.push_str(stmt_text),
            Form::Test { name, body } => {
                let k = raw.len();
                rewritten.push_str(&format!("{}case_{} = {}.", PFX, k, trim_inline(body)));
                raw.push(RawCase {
                    kind: Kind::Assert,
                    name: Some(name),
                    line: st.line,
                });
            }
            Form::Got { name, got, want } => {
                let k = raw.len();
                rewritten.push_str(&format!(
                    "{}name_{} = {}. {}got_{} = {}. {}want_{} = {}.",
                    PFX,
                    k,
                    trim_inline(&name),
                    PFX,
                    k,
                    trim_inline(&got),
                    PFX,
                    k,
                    trim_inline(&want)
                ));
                raw.push(RawCase {
                    kind: Kind::Got,
                    name: None,
                    line: st.line,
                });
            }
        }
        last = if terminated { st.term + 1 } else { src.len() };
    }
    rewritten.push_str(&src[last..]);

    let program = parse(&rewritten)?;
    let mut bodies: HashMap<String, Val> = HashMap::new();
    for item in &program.items {
        if let Item::Binding { name, body, .. } = item {
            if name.starts_with(PFX) {
                bodies.insert(name.to_string(), body.clone());
            }
        }
    }
    let mut cases = Vec::with_capacity(raw.len());
    for (k, rc) in raw.into_iter().enumerate() {
        let spec = match rc.kind {
            Kind::Assert => CaseSpec {
                kind: Kind::Assert,
                name_static: rc.name,
                name_expr: None,
                body: Some(take(&mut bodies, &format!("{}case_{}", PFX, k), rc.line)?),
                got: None,
                want: None,
                line: rc.line,
            },
            Kind::Got => CaseSpec {
                kind: Kind::Got,
                name_static: None,
                name_expr: Some(take(&mut bodies, &format!("{}name_{}", PFX, k), rc.line)?),
                body: None,
                got: Some(take(&mut bodies, &format!("{}got_{}", PFX, k), rc.line)?),
                want: Some(take(&mut bodies, &format!("{}want_{}", PFX, k), rc.line)?),
                line: rc.line,
            },
        };
        cases.push(spec);
    }
    Ok(Prepared { program, cases })
}

fn take(bodies: &mut HashMap<String, Val>, key: &str, line: u32) -> Result<Val, Error> {
    bodies.remove(key).ok_or_else(|| {
        Error::new(
            ErrKind::Read,
            format!("internal: missing generated binding `{}`", key),
        )
        .at(line)
    })
}

/// Trim spaces and tabs only: newlines must survive so the line numbers of a
/// multi-line test body stay where the user wrote them.
fn trim_inline(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t' || c == '\r')
}

struct RawCase {
    kind: Kind,
    name: Option<String>,
    line: u32,
}

// ---------------------------------------------------------------- scanner

/// One top-level statement: `text[start..=term]`, where `term` is the
/// terminating `.` (or `text.len()` for an unterminated tail).
struct Stmt {
    start: usize,
    term: usize,
    line: u32,
}

fn split_statements(src: &str) -> Vec<Stmt> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let n = chars.len();
    let mut out: Vec<Stmt> = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut in_comment = false;
    let mut line = 1u32;
    let mut start: Option<usize> = None;
    let mut stmt_line = 1u32;
    let mut prev_code: Option<char> = None;
    for k in 0..n {
        let (idx, c) = chars[k];
        if in_comment {
            if c == '\n' {
                in_comment = false;
                line += 1;
            }
            continue;
        }
        if in_str {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_str = false;
                prev_code = Some(c);
            }
            if c == '\n' {
                line += 1;
            }
            continue;
        }
        if c == '\n' {
            line += 1;
        }
        if c.is_whitespace() {
            continue;
        }
        if start.is_none() && c != '#' {
            start = Some(idx);
            stmt_line = line;
        }
        match c {
            '#' => in_comment = true,
            '"' => {
                in_str = true;
                prev_code = Some(c);
            }
            '(' => {
                depth += 1;
                prev_code = Some(c);
            }
            ')' => {
                depth -= 1;
                prev_code = Some(c);
            }
            '.' => {
                // `1.5` is a float, not a statement boundary: a `.` between two
                // digits belongs to the number, any other depth-0 `.` ends the
                // statement.
                let prev_digit = matches!(prev_code, Some(d) if d.is_ascii_digit());
                let mut next_digit = false;
                for j in k + 1..n {
                    let cj = chars[j].1;
                    if cj.is_whitespace() {
                        continue;
                    }
                    next_digit = cj.is_ascii_digit();
                    break;
                }
                if depth == 0 && !(prev_digit && next_digit) {
                    out.push(Stmt {
                        start: start.take().unwrap_or(idx),
                        term: idx,
                        line: stmt_line,
                    });
                    prev_code = None;
                    continue;
                }
                prev_code = Some(c);
            }
            other => prev_code = Some(other),
        }
    }
    if let Some(s) = start {
        out.push(Stmt {
            start: s,
            term: src.len(),
            line: stmt_line,
        });
    }
    out
}

// ---------------------------------------------------------------- classify

enum Form<'a> {
    Plain,
    Test {
        name: String,
        body: &'a str,
    },
    Got {
        name: String,
        got: String,
        want: String,
    },
}

fn classify(stmt: &str, terminated: bool, line: u32) -> Result<Form<'_>, Error> {
    let mut c = Cur { s: stmt, i: 0 };
    c.ws();
    if let Some(after) = word_at(c.s, c.i, "test_got") {
        c.i = after;
        c.ws();
        return got_form(&mut c, terminated, line);
    }
    if let Some(after) = word_at(c.s, c.i, "test") {
        if c.s[after..].starts_with(|ch: char| ch.is_whitespace()) {
            c.i = after;
            c.ws();
            let name = c.name();
            if name.is_empty() {
                return Ok(Form::Plain);
            }
            c.ws();
            if c.peek() != Some('(') {
                return Ok(Form::Plain);
            }
            let params = c.balanced('(', ')').map_err(|e| e.at(line))?;
            if !trim_inline(&params).is_empty() {
                return Err(Error::new(
                    ErrKind::Read,
                    format!("test `{}` takes no parameters", name),
                )
                .at(line)
                .hint("write: test name() = expr."));
            }
            c.ws();
            if c.peek() != Some('=') {
                return Ok(Form::Plain);
            }
            c.bump();
            if !terminated {
                return Err(
                    Error::new(ErrKind::Read, "clause is not terminated: expected `.`")
                        .at(line)
                        .hint("end every test with `.`"),
                );
            }
            let body = &stmt[c.i..stmt.len() - 1];
            if trim_inline(body).is_empty() {
                return Err(
                    Error::new(ErrKind::Read, format!("test `{}` needs a body", name))
                        .at(line)
                        .hint("write: test name() = expr."),
                );
            }
            return Ok(Form::Test { name, body });
        }
    }
    Ok(Form::Plain)
}

fn got_form<'a>(c: &mut Cur<'a>, terminated: bool, line: u32) -> Result<Form<'a>, Error> {
    if c.peek() != Some('(') {
        return Err(Error::new(ErrKind::Read, "expected `(` after `test_got`")
            .at(line)
            .hint("write: test_got(\"name\", got, want)."));
    }
    let args = c.balanced('(', ')').map_err(|e| e.at(line))?;
    if !terminated {
        return Err(
            Error::new(ErrKind::Read, "clause is not terminated: expected `.`")
                .at(line)
                .hint("end every test with `.`"),
        );
    }
    let segs = split_args(&args);
    if segs.len() != 3 {
        return Err(Error::new(
            ErrKind::Read,
            format!(
                "test_got takes three arguments (name, got, want), got {}",
                segs.len()
            ),
        )
        .at(line)
        .hint("separate the three arguments with commas: test_got(\"name\", got, want)."));
    }
    Ok(Form::Got {
        name: segs[0].to_string(),
        got: segs[1].to_string(),
        want: segs[2].to_string(),
    })
}

/// Split `name, got, want` on top-level commas only: a comma inside a nested
/// call (`dict("a" 1, "b" 2)`) or a string is part of the argument.
fn split_args(args: &str) -> Vec<&str> {
    let b = args.as_bytes();
    let mut segs: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut start = 0usize;
    for (i, ch) in b.iter().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if *ch == b'\\' {
                escape = true;
            } else if *ch == b'"' {
                in_str = false;
            }
            continue;
        }
        match *ch {
            b'"' => in_str = true,
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                segs.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    segs.push(&args[start..]);
    segs
}

/// `s[i..]` starts with the word `w` and the next character is not part of a
/// name (so `test_got` is not a `test` and `testing` is neither).
fn word_at(s: &str, i: usize, w: &str) -> Option<usize> {
    if !s[i..].starts_with(w) {
        return None;
    }
    let end = i + w.len();
    match s[end..].chars().next() {
        Some(c) if c.is_alphanumeric() || c == '_' || c == '?' || c == '!' => None,
        _ => Some(end),
    }
}

struct Cur<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Cur<'a> {
    fn ws(&mut self) {
        let rest = &self.s[self.i..];
        self.i += rest.len() - rest.trim_start().len();
    }

    fn peek(&self) -> Option<char> {
        self.s[self.i..].chars().next()
    }

    fn bump(&mut self) {
        if let Some(c) = self.peek() {
            self.i += c.len_utf8();
        }
    }

    fn name(&mut self) -> String {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_alphanumeric() || c == '_' || c == '?' || c == '!' {
                self.i += c.len_utf8();
            } else {
                break;
            }
        }
        self.s[start..self.i].to_string()
    }

    /// Read from the `open` at the cursor to its matching `close`, tracking
    /// nesting, strings and comments; the cursor ends after `close`.
    fn balanced(&mut self, open: char, close: char) -> Result<String, Error> {
        let s = self.s;
        let start = self.i;
        self.i += open.len_utf8();
        let mut depth = 1i32;
        let mut in_str = false;
        let mut escape = false;
        while self.i < s.len() {
            let ch = s[self.i..].chars().next().unwrap();
            if in_str {
                if escape {
                    escape = false;
                } else if ch == '\\' {
                    escape = true;
                } else if ch == '"' {
                    in_str = false;
                }
                self.i += ch.len_utf8();
                continue;
            }
            match ch {
                '"' => in_str = true,
                '#' => match s[self.i..].find('\n') {
                    Some(k) => self.i += k,
                    None => self.i = s.len(),
                },
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        let inner = s[start + open.len_utf8()..self.i].to_string();
                        self.i += close.len_utf8();
                        return Ok(inner);
                    }
                }
                _ => {}
            }
            self.i += ch.len_utf8();
        }
        Err(Error::new(
            ErrKind::Read,
            format!("unclosed `{}`: the argument list is not balanced", open),
        )
        .hint("close it with `)`"))
    }
}

// ---------------------------------------------------------------- runner

#[derive(Debug)]
pub struct CaseResult {
    pub file: String,
    pub name: String,
    pub ok: bool,
    pub line: u32,
    pub got: Option<Val>,
    pub want: Option<Val>,
    pub error: Option<String>,
    pub ms: f64,
}

impl CaseResult {
    pub fn human_line(&self) -> String {
        let tail = format!(" (line {})", self.line);
        if let Some(e) = &self.error {
            format!("FAIL {} — {}{}", self.name, e, tail)
        } else if let (Some(g), Some(w)) = (&self.got, &self.want) {
            format!("FAIL {} — expected {}, got {}{}", self.name, w, g, tail)
        } else if let Some(g) = &self.got {
            format!(
                "FAIL {} — expected a truthy value, got {}{}",
                self.name, g, tail
            )
        } else {
            format!("FAIL {}{}", self.name, tail)
        }
    }

    /// One case as a JSON object: `name`, `ok`, `line`, and — on failure —
    /// `got`, `want` (JSON values) and `error`.
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"file\":");
        write_json_str(&mut s, &self.file);
        s.push_str(",\"name\":");
        write_json_str(&mut s, &self.name);
        s.push_str(&format!(",\"ok\":{},\"line\":{}", self.ok, self.line));
        if let Some(g) = &self.got {
            s.push_str(",\"got\":");
            s.push_str(&crate::json::print(g));
        }
        if let Some(w) = &self.want {
            s.push_str(",\"want\":");
            s.push_str(&crate::json::print(w));
        }
        if let Some(e) = &self.error {
            s.push_str(",\"error\":");
            write_json_str(&mut s, e);
        }
        s.push('}');
        s
    }
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    json_escape_into(out, s);
    out.push('"');
}

/// `{"files":N,"passed":P,"failed":F,"cases":[...]}` — the whole run as one
/// machine-readable object.
pub fn summary_json(results: &[CaseResult], files: usize) -> String {
    let passed = results.iter().filter(|r| r.ok).count();
    let failed = results.len() - passed;
    let mut s = String::from("{");
    s.push_str(&format!(
        "\"files\":{},\"passed\":{},\"failed\":{},\"cases\":[",
        files, passed, failed
    ));
    for (i, r) in results.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&r.to_json());
    }
    s.push_str("]}");
    s
}

/// Per-run options for the runner.
#[derive(Debug, Default, Clone, Copy)]
pub struct RunOpts {
    /// Per-case fuel override (default: the interpreter default of 10M steps).
    pub fuel: Option<u64>,
    /// Per-case recursion depth override (library callers on small native
    /// stacks, e.g. cargo test threads, should cap it).
    pub max_depth: Option<u32>,
    /// W7: per-case allocation budget override (default: VM default, 64 MiB).
    pub max_alloc: Option<u64>,
    /// W5: host effect vtable for tests that exercise effects (`:net` etc.).
    pub host: Option<crate::host::HostHandle>,
}

/// Run every test case of one source: fresh VM + child environment per case,
/// definitions loaded once into a template image.
pub fn run_source(file: &str, src: &str, opts: RunOpts) -> Result<Vec<CaseResult>, Error> {
    let prepared = prepare(src)?;
    let mut defs: Vec<Item> = Vec::new();
    for item in prepared.program.items {
        match item {
            Item::Binding { name, .. } if name.starts_with(PFX) => {}
            other => defs.push(other),
        }
    }
    let mut template_vm = Vm::new();
    template_vm.host = opts.host;
    let template_env: Env = Scope::child(None);
    if let Err(e) = load(&mut template_vm, &Program { items: defs }, &template_env) {
        // A file that cannot be loaded gets one aggregated failed case; the
        // remaining cases are skipped.
        return Ok(vec![CaseResult {
            file: file.to_string(),
            name: "load_error".to_string(),
            ok: false,
            line: e.line.unwrap_or(0),
            got: None,
            want: None,
            error: Some(format!("{}: {}", e.kind.code(), e.msg)),
            ms: 0.0,
        }]);
    }
    let caps = template_vm.caps;
    let mut out = Vec::new();
    for spec in &prepared.cases {
        let t0 = Instant::now();
        let mut vm = Vm::new();
        vm.host = opts.host;
        if let Some(f) = opts.fuel {
            vm.fuel = f;
        }
        if let Some(d) = opts.max_depth {
            vm.max_depth = d;
        }
        if let Some(a) = opts.max_alloc {
            vm.max_alloc = a;
        }
        // The template image contributes what a fresh VM cannot inherit from
        // the environment: capabilities, macros and records.
        vm.caps = caps;
        vm.macros = template_vm.macros.clone();
        vm.records = template_vm.records.clone();
        vm.variants = template_vm.variants.clone();
        let env: Env = Scope::child(Some(template_env.clone()));
        let (name, ok, got, want, error) = run_case(&mut vm, &env, spec);
        out.push(CaseResult {
            file: file.to_string(),
            name,
            ok,
            line: spec.line,
            got,
            want,
            error,
            ms: t0.elapsed().as_secs_f64() * 1000.0,
        });
    }
    Ok(out)
}

type Outcome = (String, bool, Option<Val>, Option<Val>, Option<String>);

fn run_case(vm: &mut Vm, env: &Env, spec: &CaseSpec) -> Outcome {
    match spec.kind {
        Kind::Assert => {
            let name = spec.name_static.clone().unwrap_or_default();
            let Some(body) = spec.body.as_ref() else {
                return (
                    name,
                    false,
                    None,
                    None,
                    Some("internal: missing test body".to_string()),
                );
            };
            match eval(vm, body, env) {
                Ok(v) if v.truthy() => (name, true, None, None, None),
                Ok(v) => {
                    // A failed top-level comparison reports got/want instead
                    // of just `false`: that is what the agent fixes from.
                    let (got, want) = match comparison_parts(vm, env, body) {
                        Some((g, w)) => (Some(g), Some(w)),
                        None => (Some(v), None),
                    };
                    (name, false, got, want, None)
                }
                Err(e) => (
                    name,
                    false,
                    None,
                    None,
                    Some(format!("{}: {}", e.kind.code(), e.msg)),
                ),
            }
        }
        Kind::Got => {
            let name_expr = spec.name_expr.as_ref().expect("got name form");
            let fallback = format!("test_got (line {})", spec.line);
            let nv = match eval(vm, name_expr, env) {
                Ok(v) => v,
                Err(e) => {
                    return (
                        fallback,
                        false,
                        None,
                        None,
                        Some(format!("{}: {}", e.kind.code(), e.msg)),
                    )
                }
            };
            let name = match nv.as_str() {
                Some(s) => s.to_string(),
                None => {
                    return (
                        fallback,
                        false,
                        None,
                        None,
                        Some(format!(
                            "E-TYPE: test_got name must be a string, got {}",
                            nv
                        )),
                    )
                }
            };
            let got_form = spec.got.as_ref().expect("got form");
            let want_form = spec.want.as_ref().expect("want form");
            let g = match eval(vm, got_form, env) {
                Ok(v) => v,
                Err(e) => {
                    return (
                        name,
                        false,
                        None,
                        None,
                        Some(format!("{}: {}", e.kind.code(), e.msg)),
                    )
                }
            };
            let w = match eval(vm, want_form, env) {
                Ok(v) => v,
                Err(e) => {
                    return (
                        name,
                        false,
                        None,
                        None,
                        Some(format!("{}: {}", e.kind.code(), e.msg)),
                    )
                }
            };
            if val_eq(&g, &w) {
                (name, true, None, None, None)
            } else {
                (name, false, Some(g), Some(w), None)
            }
        }
    }
}

/// If the assertion body is a top-level comparison, its operands are
/// re-evaluated for the failure report (tests are pure by convention).
fn comparison_parts(vm: &mut Vm, env: &Env, body: &Val) -> Option<(Val, Val)> {
    let Val::List(items) = body else {
        return None;
    };
    if items.len() != 3 {
        return None;
    }
    let ops = ["=", "<", ">", "<=", ">="];
    let Val::Sym(op) = &items[0] else {
        return None;
    };
    if !ops.contains(&&**op) {
        return None;
    }
    let got = eval(vm, &items[1], env).ok()?;
    let want = eval(vm, &items[2], env).ok()?;
    Some((got, want))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_form_is_collected() {
        let p = prepare("test add_works() = 1 + 1 = 2.").expect("prepare");
        assert_eq!(p.cases.len(), 1);
        let c = &p.cases[0];
        assert_eq!(c.kind, Kind::Assert);
        assert_eq!(c.name_static.as_deref(), Some("add_works"));
        assert_eq!(c.line, 1);
        assert_eq!(c.body.as_ref().unwrap().to_string(), "(= (+ 1 1) 2)");
    }

    #[test]
    fn test_got_form_is_collected() {
        let p = prepare("test_got(\"two\", 2 + 2, 4).").expect("prepare");
        assert_eq!(p.cases.len(), 1);
        let c = &p.cases[0];
        assert_eq!(c.kind, Kind::Got);
        assert_eq!(c.name_expr.as_ref().unwrap().to_string(), "\"two\"");
        assert_eq!(c.got.as_ref().unwrap().to_string(), "(+ 2 2)");
        assert_eq!(c.want.as_ref().unwrap().to_string(), "4");
    }

    #[test]
    fn commas_inside_nested_calls_are_not_separators() {
        let p = prepare("test_got(\"d\", dict(\"a\" 1, \"b\" 2), 2).").expect("prepare");
        assert_eq!(p.cases.len(), 1);
        assert_eq!(
            p.cases[0].got.as_ref().unwrap().to_string(),
            "dict(\"a\" 1 \"b\" 2)"
        );
    }

    #[test]
    fn plain_code_is_left_alone() {
        let p = prepare("x = 1.\nf(a b) = a + b.\nf(1 2).").expect("prepare");
        assert_eq!(p.cases.len(), 0);
    }

    #[test]
    fn runner_reports_pass_and_failure_with_got_want() {
        let rs = run_source(
            "t.brev",
            "test a() = 2 + 2 = 5. test_got(\"b\", 7, 7).",
            RunOpts::default(),
        )
        .expect("runner");
        assert_eq!(rs.len(), 2);
        assert!(!rs[0].ok);
        assert_eq!(rs[0].got.as_ref().unwrap().to_string(), "4");
        assert_eq!(rs[0].want.as_ref().unwrap().to_string(), "5");
        assert_eq!(rs[0].line, 1);
        assert!(rs[1].ok);
        assert_eq!(rs[1].name, "b");
    }

    #[test]
    fn truthy_values_pass_without_comparison() {
        let rs = run_source(
            "t.brev",
            "test a() = len(list(1 2)) > 1.",
            RunOpts::default(),
        )
        .unwrap();
        assert!(rs[0].ok);
    }

    #[test]
    fn runtime_error_fails_the_case_without_killing_the_file() {
        let src = "boom(x) = x / 0.\ntest crash() = boom(1).\ntest_got(\"after\", 1, 1).";
        let rs = run_source("t.brev", src, RunOpts::default()).unwrap();
        assert_eq!(rs.len(), 2);
        assert!(!rs[0].ok);
        assert!(
            rs[0].error.as_deref().unwrap().contains("E-RUNTIME"),
            "{:?}",
            rs[0].error
        );
        assert!(rs[1].ok, "a failed case must not stop the file");
    }

    #[test]
    fn fuel_death_does_not_starve_the_next_test() {
        // The case dies by depth, not by fuel: the bytecode fast path does not
        // account fuel on every fused instruction (upstream W1-perf domain),
        // and cargo test threads carry a small native stack, so the depth cap
        // keeps the failure clean. What matters here is that a dying case
        // cannot starve the next one.
        let src = "spin(n) = spin(n + 1).\ntest loops() = spin(0).\ntest_got(\"after\", 1, 1).";
        let rs = run_source(
            "t.brev",
            src,
            RunOpts {
                fuel: Some(10_000_000),
                max_depth: Some(64),
                ..RunOpts::default()
            },
        )
        .unwrap();
        assert_eq!(rs.len(), 2);
        assert!(!rs[0].ok);
        let why = rs[0].error.as_deref().unwrap_or_default();
        assert!(why.contains("E-FUEL") || why.contains("E-DEPTH"), "{}", why);
        assert!(rs[1].ok, "the next test must run in a fresh VM");
    }

    #[test]
    fn caps_come_from_the_file_header() {
        let denied = run_source("t.brev", "test t() = now() > 0.", RunOpts::default()).unwrap();
        assert!(!denied[0].ok);
        assert!(
            denied[0].error.as_deref().unwrap().contains("E-CAP"),
            "{:?}",
            denied[0].error
        );
        let granted = run_source(
            "t.brev",
            "caps(:time).\ntest t() = now() > 0.",
            RunOpts::default(),
        )
        .unwrap();
        assert!(granted[0].ok);
    }

    #[test]
    fn load_error_becomes_one_failed_case() {
        let rs = run_source(
            "t.brev",
            "caps(:bogus).\ntest t() = true.",
            RunOpts::default(),
        )
        .unwrap();
        assert_eq!(rs.len(), 1);
        assert_eq!(rs[0].name, "load_error");
        assert!(!rs[0].ok);
    }

    #[test]
    fn reserved_prefix_is_rejected() {
        let e = prepare("x = 1.\ny = \"__brev_case_0\".").expect_err("reserved");
        assert!(e.msg.contains("reserved"), "{}", e.msg);
    }

    #[test]
    fn test_with_parameters_is_rejected() {
        let e = prepare("test bad(x) = x.").expect_err("params");
        assert!(e.msg.contains("takes no parameters"), "{}", e.msg);
    }

    #[test]
    fn test_got_needs_exactly_three_arguments() {
        let e = prepare("test_got(\"a\", 1).").expect_err("args");
        assert!(e.msg.contains("three arguments"), "{}", e.msg);
    }

    #[test]
    fn unterminated_test_is_an_error() {
        let e = prepare("test bad() = 1 + 1").expect_err("unterminated");
        assert!(e.msg.contains("not terminated"), "{}", e.msg);
    }

    #[test]
    fn line_numbers_survive_multiline_tests() {
        let src = "# header comment\nx = 1.\n\ntest multi() =\n  1 +\n  2\n  = 3.\n\ntest_got(\"later\", 1, 1).\n";
        let rs = run_source("t.brev", src, RunOpts::default()).unwrap();
        assert_eq!(rs[0].line, 4, "{:?}", rs[0]);
        assert_eq!(rs[1].line, 9, "{:?}", rs[1]);
        assert!(
            rs.iter().all(|r| r.ok),
            "{:?}",
            rs.iter().map(|r| (&r.name, &r.error)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn json_report_has_the_contract_fields() {
        let rs = run_source("t.brev", "test a() = 2 + 2 = 5.", RunOpts::default()).unwrap();
        let j = rs[0].to_json();
        assert!(j.contains("\"name\":\"a\""), "{}", j);
        assert!(j.contains("\"ok\":false"), "{}", j);
        assert!(j.contains("\"got\":4"), "{}", j);
        assert!(j.contains("\"want\":5"), "{}", j);
        assert!(j.contains("\"line\":1"), "{}", j);
        let s = summary_json(&rs, 1);
        assert!(s.contains("\"files\":1"), "{}", s);
        assert!(s.contains("\"failed\":1"), "{}", s);
    }

    #[test]
    fn examples_suite_is_green() {
        let base = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        let dir = format!("{}/../../examples/tests", base);
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .expect("examples/tests directory")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|x| x == "brev").unwrap_or(false))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        files.sort();
        assert!(
            files.len() >= 2,
            "expected the example suites, found {:?}",
            files
        );
        for f in &files {
            let src = std::fs::read_to_string(f).expect("read example");
            // `load()` resolves relative to the working directory; the test
            // suite may run from anywhere, so point it at the absolute path.
            let src = src.replace(
                "examples/lib/stats.brev",
                &format!("{}/../../examples/lib/stats.brev", base),
            );
            let rs = run_source(f, &src, RunOpts::default()).expect("runner");
            assert!(!rs.is_empty(), "{}: no test forms found", f);
            for r in &rs {
                assert!(r.ok, "{}: {}", f, r.human_line());
            }
        }
    }
}
