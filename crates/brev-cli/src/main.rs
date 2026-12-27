//! `brev` — language tooling for agents first, humans second.
//!
//! Subcommands: run, eval, repl, watch, check, tokens, caps.
//! Exit codes: 0 ok · 1 execution/read error · 2 usage · 3 static problems found.

use std::io::{self, BufRead, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use brev_core::check;
use brev_core::eval::load;
use brev_core::parse::{self, count_lexemes, Item};
use brev_core::value::{Scope, Val};
use brev_core::{Env, ErrKind, Error, Vm};

mod host;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() {
    println!(
        "brev {v} — clause syntax, agent-native, hot reload\n\
         \n\
         USAGE\n\
         \x20 brev run <file.brev> [--fuel N] [--max-depth N] [--max-alloc N] [--trace] [--print] [--json] [--assert[=pre|post|all]] [-- args...]\n\
         \x20 brev eval \"<source>\"          source may omit the final `.`\n\
         \x20 brev repl                     live image: clauses redefined in place\n\
         \x20 brev watch <file.brev>         reload on save, keep the image\n\
         \x20 brev fmt <file> [--write|--check]  canonical form (idempotent)\n\
         \x20 brev dump <file> [--out img]   live image back to source\n\
         \x20 brev check <file.brev> [--json] [--fix] [--totality] [--contracts] static diagnostics + per-def profiles\n\
         \x20 brev test <file.brev>... [--json] [--fuel N]  in-language test suite\n\
         \x20 brev tokens <file...> [--json] [--lex]  token budget or lexeme stream (JSON)\n\
         \x20 brev ast <file.brev>          canonical s-expr AST (W9 selfhost subset)\n\
         \x20 brev pack <ENTRY.brev> [-o OUT.brev]  strict bundle: inline load(...), errors on cycle/missing\n\
         \x20 brev build <ENTRY.brev> [-o OUT.brev]  lenient bundle (cycles cut silently)\n\
         \x20 brev caps                     list capabilities\n\
         \n\
         SYNTAX (the only closing symbol is `.`)\n\
         \x20 fact(n) = 1 when n <= 1.\n\
         \x20 fact(n) = n * fact(n - 1).\n\
         \x20 main = prn(\"6! =\", fact(6)).\n\
         \n\
         EXIT CODES  0 ok · 1 runtime/read error · 2 usage · 3 static problems\
         \n\
         \x20 brev test: 0 all green · 1 failed cases · 3 parse error\n",
        v = VERSION
    );
}

struct Opts {
    fuel: Option<u64>,
    max_depth: Option<u32>,
    max_alloc: Option<u64>,
    trace: bool,
    print: bool,
    json: bool,
    write: bool,
    check_only: bool,
    fix: bool,
    types: bool,
    relaxed: bool,
    no_vm: bool,
    totality: bool,
    contracts: bool,
    lex: bool,
    assert_mode: Option<u8>,
    out: Option<String>,
    positional: Vec<String>,
    passthrough: Vec<String>,
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        fuel: None,
        max_depth: None,
        max_alloc: None,
        trace: false,
        print: false,
        json: false,
        write: false,
        check_only: false,
        fix: false,
        types: false,
        relaxed: false,
        no_vm: false,
        totality: false,
        contracts: false,
        lex: false,
        assert_mode: None,
        out: None,
        positional: Vec::new(),
        passthrough: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                o.passthrough.extend(args[i + 1..].iter().cloned());
                break;
            }
            "--fuel" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                    o.fuel = Some(v);
                    i += 1;
                }
            }
            "--max-depth" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u32>().ok()) {
                    o.max_depth = Some(v);
                    i += 1;
                }
            }
            "--max-alloc" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                    o.max_alloc = Some(v);
                    i += 1;
                }
            }
            "--stack-mb" => {
                // размер стека уже применён в `main`; здесь только пропускаем значение
                i += 1;
            }
            "--out" | "-o" => {
                o.out = args.get(i + 1).cloned();
                i += 1;
            }
            "--trace" => o.trace = true,
            "--print" => o.print = true,
            "--json" => o.json = true,
            "--write" => o.write = true,
            "--check" => o.check_only = true,
            "--fix" => o.fix = true,
            "--types" => o.types = true,
            "--relaxed" => o.relaxed = true,
            "--no-vm" => o.no_vm = true,
            "--totality" => o.totality = true,
            "--contracts" => o.contracts = true,
            "--lex" => o.lex = true,
            "--assert" => o.assert_mode = Some(3),
            other if other.starts_with("--assert=") => {
                let v = &other["--assert=".len()..];
                o.assert_mode = Some(match v {
                    "pre" | "needs" | "require" => 1,
                    "post" | "ensures" | "ensure" => 2,
                    "all" | "on" | "yes" => 3,
                    "off" | "none" | "no" => 0,
                    _ => 3,
                });
            }
            other => o.positional.push(other.to_string()),
        }
        i += 1;
    }
    o
}

fn make_vm(o: &Opts) -> Vm {
    let mut vm = Vm::new();
    vm.host = Some(host::native_host());
    if let Some(f) = o.fuel {
        vm.fuel = f;
    }
    if let Some(a) = o.max_alloc {
        vm.max_alloc = a;
    }
    if o.no_vm {
        vm.vm_disabled = true;
    }
    if let Some(d) = o.max_depth {
        if d > vm.stack_ceiling {
            eprintln!(
                "Warning: --max-depth {} is above the stack ceiling {} for this stack size; \
                 raise it with --stack-mb (currently {} MB).",
                d,
                vm.stack_ceiling,
                std::env::var("BREV_STACK_MB_EFFECTIVE").unwrap_or_default()
            );
        }
        vm.max_depth = d;
    }
    vm.trace = o.trace;
    vm.args = o.passthrough.clone();
    if let Some(m) = o.assert_mode {
        vm.assert_mode = m;
    }
    vm
}

fn fail(err: &Error, json: bool) -> i32 {
    if json {
        eprintln!("{{\"error\":{}}}", err.to_json());
    } else {
        eprintln!("{}", err);
    }
    1
}

fn read_file(path: &str) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|e| {
        Error::new(ErrKind::Io, format!("cannot read {:?}: {}", path, e))
            .hint("pass a path to a .brev file")
    })
}

fn cmd_run(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("run: missing <file.brev>");
            return 2;
        }
    };
    let src = match read_file(&path) {
        Ok(s) => s,
        Err(e) => return fail(&e, o.json),
    };
    let mut vm = make_vm(&o);
    let env: Env = Scope::child(None);
    match brev_core::run_source(&mut vm, &src, &env) {
        Ok(v) => {
            if o.print {
                println!("{}", v);
            }
            0
        }
        Err(e) => fail(&e, o.json),
    }
}

fn cmd_eval(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let mut src = o.positional.join(" ");
    if src.trim().is_empty() {
        eprintln!("eval: empty source");
        return 2;
    }
    if !src.trim_end().ends_with('.') {
        src.push('.');
    }
    let mut vm = make_vm(&o);
    let env: Env = Scope::child(None);
    match brev_core::run_source(&mut vm, &src, &env) {
        Ok(v) => {
            if !matches!(v, Val::Nil) {
                println!("{}", v);
            }
            0
        }
        Err(e) => fail(&e, o.json),
    }
}

/// A buffer is runnable when parentheses are balanced, no string is open, and
/// exactly one top-level clause terminator `.` is present — or, with `force`,
/// when at least one is (blank line submits a pasted multi-clause group).
fn complete(src: &str, force: bool) -> bool {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut in_comment = false;
    let mut dots = 0usize;
    for c in src.chars() {
        if in_comment {
            if c == '\n' {
                in_comment = false;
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
            }
            continue;
        }
        match c {
            '#' => in_comment = true,
            '"' => in_str = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            '.' if depth <= 0 => dots += 1,
            _ => {}
        }
    }
    !in_str && depth <= 0 && dots >= 1 && (dots == 1 || force)
}

/// A submission made only of clause definitions is held back until a blank
/// line: that is how a multi-clause function is entered in one piece, so the
/// group is redefined atomically instead of clause-by-clause.
fn needs_blank(src: &str) -> bool {
    match parse::parse(src) {
        Ok(p) => !p.items.is_empty() && p.items.iter().all(|it| matches!(it, Item::Clause(_))),
        Err(_) => false,
    }
}

/// `range(0 5)|map(_ * 3)` at the prompt is evaluated as if it ended with `.`:
/// the terminator is required by the grammar, not by the human.
fn can_auto_dot(src: &str) -> bool {
    match src.trim_end().chars().last() {
        Some(c) => c.is_alphanumeric() || c == ')' || c == '"' || c == '_' || c == '?',
        None => false,
    }
}

/// One REPL submission: report parse/static/type/eval errors and **never**
/// drop the session — the live image keeps every prior definition, the fuel
/// budget is restored on failure, and the caller prompts again.
fn repl_submit(vm: &mut Vm, env: &Env, src: &str) {
    let fuel = vm.fuel;
    let alloc_used = vm.alloc_used;
    let program = match parse::parse(src) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", e);
            vm.fuel = fuel;
            vm.alloc_used = alloc_used;
            return;
        }
    };
    // W6 diagnostics: the checker never blocks execution (rule of the house);
    // errors are printed as diagnostics, then the image still evaluates.
    let mut report = check::check_with_opts(&program, None, brev_core::effects::Opts::default());
    report.diags.extend(brev_core::types::typecheck(&program));
    for d in &report.diags {
        let at = d.line.map(|l| format!(":{}", l)).unwrap_or_default();
        eprintln!("[check {}{}] repl — {}", d.code, at, d.msg);
    }
    match load(vm, &program, env) {
        Ok(v) => {
            if !matches!(v, Val::Nil) {
                println!("{}", v);
            }
        }
        Err(e) => {
            eprintln!("{}", e);
            vm.fuel = fuel; // one exhausted budget must not poison the session
            vm.alloc_used = alloc_used;
        }
    }
}

fn cmd_repl(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let mut vm = make_vm(&o);
    let env: Env = Scope::child(None);
    println!(
        "brev {} — live image. Clauses end with `.`; a blank line submits a multi-clause paste.",
        VERSION
    );
    let mut buf = String::new();
    loop {
        let prompt = if buf.trim().is_empty() {
            "brev> "
        } else {
            "  ...> "
        };
        print!("{}", prompt);
        let _ = io::stdout().flush();
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("stdin: {}", e);
                break;
            }
        }
        let blank = line.trim().is_empty();
        if buf.trim().is_empty() {
            match line.trim() {
                "(quit)" | ":q" | "quit" | "exit" => break,
                "(help)" | ":h" | "help" => {
                    println!(
                        "  fact(n) = 1 when n <= 1.      clause with a guard\n\
                         \x20 fact(n) = n * fact(n - 1).    second clause, same arity\n\
                         \x20 caps(:fs :time).              grant capabilities\n\
                         \x20 xs|map(_ * 2).                pipe, `_` makes a lambda\n\
                         \x20 undef fact.                   drop a name from the image\n\
                         \x20 (quit)                        exit"
                    );
                    continue;
                }
                "" => continue,
                _ => {}
            }
        }
        if blank {
            if buf.trim().is_empty() {
                continue;
            }
            // submit whatever is buffered
            repl_submit(&mut vm, &env, &buf);
            buf.clear();
            continue;
        }
        buf.push_str(&line);
        if !complete(&buf, false) && !needs_blank(&buf) && can_auto_dot(&buf) {
            buf.push('.');
        }
        if !complete(&buf, false) || needs_blank(&buf) {
            continue;
        }
        repl_submit(&mut vm, &env, &buf);
        buf.clear();
    }
    // EOF with a pending multi-clause paste: run it (or report its error)
    // instead of silently discarding the user's last input.
    if !buf.trim().is_empty() {
        repl_submit(&mut vm, &env, &buf);
    }
    0
}

fn now_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn mtime(path: &str) -> Option<u128> {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
}

fn cmd_watch(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("watch: missing <file.brev>");
            return 2;
        }
    };
    let mut vm = make_vm(&o);
    let env: Env = Scope::child(None);

    let load_file = |vm: &mut Vm, env: &Env| -> (Vec<String>, Result<Val, Error>) {
        let src = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => return (Vec::new(), Err(Error::new(ErrKind::Io, format!("{}", e)))),
        };
        let program = match parse::parse(&src) {
            Ok(p) => p,
            Err(e) => return (Vec::new(), Err(e)),
        };
        // W3 hot reload: перепроверка типов на каждой загрузке со свежими
        // переменными (typecheck — чистый whole-program вызов, stale-унификаций нет).
        let mut report = check::check_with_base(&program, std::path::Path::new(&path).parent());
        report.diags.extend(brev_core::types::typecheck(&program));
        for d in &report.diags {
            let at = d.line.map(|l| format!(":{}", l)).unwrap_or_default();
            eprintln!("[check {}{}] {} — {}", d.code, at, path, d.msg);
        }
        let names = program.top_names();
        (names, load(vm, &program, env))
    };

    let (mut names, first) = load_file(&mut vm, &env);
    match &first {
        Ok(_) => println!(
            "[start] {} — {} definition(s), image is live",
            path,
            names.len()
        ),
        Err(e) => eprintln!("[start] {}", e),
    }
    let mut stamp = mtime(&path);
    println!("[watch] saving the file re-defines in place (Ctrl-C to stop)");
    let _ = io::stdout().flush();

    loop {
        std::thread::sleep(Duration::from_millis(200));
        let s = mtime(&path);
        if s == stamp {
            continue;
        }
        stamp = s;
        vm.fuel = 10_000_000; // fresh budget per reload
        vm.alloc_used = 0;
        let (new_names, r) = load_file(&mut vm, &env);
        match r {
            Ok(_) => {
                let changed: Vec<&String> =
                    new_names.iter().filter(|n| !names.contains(n)).collect();
                let reloaded = if changed.is_empty() {
                    new_names.len()
                } else {
                    changed.len()
                };
                println!(
                    "[reload {}] {} definition(s) re-emitted{}",
                    now_hms(),
                    reloaded,
                    if changed.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " ({})",
                            changed
                                .iter()
                                .map(|s| s.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                );
                names = new_names;
            }
            Err(e) => {
                eprintln!("[reload {}] rejected: {}", now_hms(), e);
                eprintln!("[reload] image keeps the previous definitions");
            }
        }
        let _ = io::stdout().flush();
    }
}

/// Normalized source for `--check`: drop pure `#` comment lines (which also
/// covers the `#!` shebang), blank lines and CR — comments are not part of
/// the canonical form, so a file with a header comment is still canonical.
fn normalize_for_check(src: &str) -> String {
    let mut out = String::new();
    for line in src.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Coarse canonical-spacing gate. Legacy files in the repo use the comma
/// noise, `p:x` sugar and multiline argument lists (all parse to the same
/// AST as the canonical form), so `--check` accepts AST-equivalent text —
/// but it still rejects obvious non-canonical spacing such as `x=1.`.
fn looks_canonical_spacing(src: &str) -> bool {
    for line in src.lines() {
        let body = line.trim_start();
        if body.is_empty() {
            continue;
        }
        let chars: Vec<char> = body.chars().collect();
        let mut in_string = false;
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            if in_string {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if c == '"' {
                    in_string = false;
                }
                i += 1;
                continue;
            }
            match c {
                '"' => in_string = true,
                '\t' => return false,
                '(' => {
                    if chars.get(i + 1) == Some(&' ') {
                        return false;
                    }
                }
                ')' => {
                    if i > 0 && chars[i - 1] == ' ' {
                        return false;
                    }
                }
                '=' => {
                    let prev_ok = i > 0 && chars[i - 1].is_whitespace();
                    let next_ok = chars.get(i + 1).map(|x| x.is_whitespace()).unwrap_or(true);
                    // `<=`/`>=` are two-char tokens: `=` need not have a space
                    // before it, but still needs one after.
                    if !next_ok || (!prev_ok && i > 0 && !matches!(chars[i - 1], '<' | '>')) {
                        return false;
                    }
                }
                '.' => {
                    if i > 0 && chars[i - 1] == ' ' {
                        return false;
                    }
                }
                '+' | '*' | '/' | '%' => {
                    let prev_ok = i > 0 && (chars[i - 1].is_whitespace() || chars[i - 1] == '(');
                    let next_ok = chars.get(i + 1).map(|x| x.is_whitespace()).unwrap_or(true);
                    if !prev_ok || !next_ok {
                        return false;
                    }
                }
                '<' | '>' => {
                    let prev_ok = i > 0 && chars[i - 1].is_whitespace();
                    let next = chars.get(i + 1).copied();
                    let next_ok = match next {
                        Some('=') => chars.get(i + 2).map(|x| x.is_whitespace()).unwrap_or(true),
                        Some(c) => c.is_whitespace(),
                        None => true,
                    };
                    if !prev_ok || !next_ok {
                        return false;
                    }
                }
                ' ' => {
                    if i > 0 && chars[i - 1] == ' ' {
                        return false;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    true
}

/// True when `normalized` parses to the same program the canonical text
/// prints — i.e. the only differences are legacy spellings (commas, `p:x`,
/// redundant parentheses, multiline argument lists) that are not semantic.
fn label_equivalent(normalized: &str, formatted: &str) -> bool {
    match parse::parse(normalized) {
        Ok(p) => brev_core::fmt::format_program(&p) == formatted,
        Err(_) => false,
    }
}

fn cmd_fmt(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("fmt: missing <file>");
            return 2;
        }
    };
    let src = match read_file(&path) {
        Ok(s) => s,
        Err(e) => return fail(&e, o.json),
    };
    let program = match parse::parse(&src) {
        Ok(p) => p,
        Err(e) => return fail(&e, o.json),
    };
    let formatted = brev_core::fmt::format_program(&program);
    if o.check_only {
        let normalized = normalize_for_check(&src);
        let same = formatted == normalized
            || (looks_canonical_spacing(&normalized) && label_equivalent(&normalized, &formatted));
        if same {
            return 0;
        }
        eprintln!("fmt: {} is not in canonical form", path);
        return 3;
    }
    if o.write {
        if formatted != src {
            if let Err(e) = std::fs::write(&path, &formatted) {
                eprintln!("fmt: cannot write {:?}: {}", path, e);
                return 1;
            }
            println!("fmt: rewrote {} ({} bytes)", path, formatted.len());
        }
        return 0;
    }
    print!("{}", formatted);
    0
}

fn cmd_dump(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("dump: missing <file>");
            return 2;
        }
    };
    let src = match read_file(&path) {
        Ok(s) => s,
        Err(e) => return fail(&e, o.json),
    };
    let mut vm = make_vm(&o);
    let env: Env = Scope::child(None);
    if let Err(e) = brev_core::run_source(&mut vm, &src, &env) {
        return fail(&e, o.json);
    }
    let (text, skipped) = brev_core::fmt::dump_image(&env);
    for name in &skipped {
        eprintln!(
            "dump: skipped `{}` — a closure over a local scope cannot be rebuilt from text",
            name
        );
    }
    match &o.out {
        Some(p) => {
            if let Err(e) = std::fs::write(p, &text) {
                eprintln!("dump: cannot write {:?}: {}", p, e);
                return 1;
            }
            println!("dump: {} binding(s) written to {}", text.lines().count(), p);
        }
        None => print!("{}", text),
    }
    0
}

fn cmd_check(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("check: missing <file.brev>");
            return 2;
        }
    };
    let src = match read_file(&path) {
        Ok(s) => s,
        Err(e) => return fail(&e, o.json),
    };
    let program = match parse::parse(&src) {
        Ok(p) => p,
        Err(e) => {
            if o.json {
                eprintln!(
                    "{{\"file\":\"{}\",\"ok\":false,\"diags\":[{}]}}",
                    path,
                    e.to_json()
                );
            } else {
                eprintln!("{}", e);
            }
            return 1;
        }
    };
    let mut report = check::check_with_opts(
        &program,
        std::path::Path::new(&path).parent(),
        brev_core::effects::Opts {
            totality: o.totality,
            contracts: o.contracts,
        },
    );
    // W3: строгая линза типов по умолчанию (E-TYPE + E-DYN); relaxed — флаг.
    let type_diags = if o.relaxed {
        brev_core::types::typecheck_relaxed(&program)
    } else {
        brev_core::types::typecheck(&program)
    };
    report.diags.extend(type_diags);
    if o.fix && !report.missing_caps.is_empty() {
        let mut line = String::from("caps(");
        for (i, c) in report.missing_caps.iter().enumerate() {
            if i > 0 {
                line.push(' ');
            }
            line.push(':');
            line.push_str(c);
        }
        line.push_str(").\n");
        let fixed = insert_after_header(&src, &line);
        if let Err(e) = std::fs::write(&path, &fixed) {
            eprintln!("fix: cannot write {:?}: {}", path, e);
            return 1;
        }
        match parse::parse(&fixed) {
            Ok(p2) => {
                report = check::check_with_opts(
                    &p2,
                    std::path::Path::new(&path).parent(),
                    brev_core::effects::Opts {
                        totality: o.totality,
                        contracts: o.contracts,
                    },
                );
                println!("fix: added {}", line.trim_end());
            }
            Err(e) => {
                eprintln!("fix: the file did not re-parse after the edit: {}", e);
                return 1;
            }
        }
    }
    if o.json {
        println!("{}", report.to_json(&path));
    } else {
        println!("{}", report.to_text(&path));
    }
    if report.is_ok() {
        0
    } else {
        3
    }
}

/// Insert `line` before the first non-comment, non-blank line, so a module
/// header comment stays on top.
fn insert_after_header(src: &str, line: &str) -> String {
    let mut offset = 0usize;
    for l in src.split_inclusive('\n') {
        let t = l.trim_start();
        if t.starts_with('#') || t.trim().is_empty() {
            offset += l.len();
        } else {
            break;
        }
    }
    format!("{}{}{}", &src[..offset], line, &src[offset..])
}

/// `brev test <file.brev>... [--json] [--fuel N]` — the in-language test
/// framework. Exit codes: 0 all green · 1 failed cases / read error ·
/// 3 parse error. See `brev_core::test` for the semantics: fresh VM + fuel
/// per case, isolation between cases, deterministic order.
fn cmd_test(args: &[String]) -> i32 {
    let o = parse_opts(args);
    if o.positional.is_empty() {
        eprintln!("test: missing <file.brev>...");
        return 2;
    }
    let mut results: Vec<brev_core::test::CaseResult> = Vec::new();
    let mut parse_errors = 0usize;
    let mut io_errors = 0usize;
    for path in &o.positional {
        let src = match read_file(path) {
            Ok(s) => s,
            Err(e) => {
                let _ = fail(&e, o.json);
                io_errors += 1;
                continue;
            }
        };
        match brev_core::test::run_source(
            path,
            &src,
            brev_core::test::RunOpts {
                fuel: o.fuel,
                max_depth: o.max_depth,
                max_alloc: o.max_alloc,
                host: Some(host::native_host()),
            },
        ) {
            Ok(mut rs) => results.append(&mut rs),
            Err(e) => {
                parse_errors += 1;
                if o.json {
                    eprintln!("{{\"file\":{},\"error\":{}}}", json_str(path), e.to_json());
                } else {
                    eprintln!("{}: {}", path, e);
                }
            }
        }
    }
    if o.json {
        println!(
            "{}",
            brev_core::test::summary_json(&results, o.positional.len())
        );
    } else {
        for r in results.iter().filter(|r| !r.ok) {
            println!("{}", r.human_line());
        }
        for path in &o.positional {
            let rs: Vec<&brev_core::test::CaseResult> =
                results.iter().filter(|x| &x.file == path).collect();
            if rs.is_empty() {
                println!("{}: no test forms found", path);
                continue;
            }
            let passed = rs.iter().filter(|x| x.ok).count();
            let ms: f64 = rs.iter().map(|x| x.ms).sum();
            println!(
                "{}: {} passed, {} failed ({:.1} ms)",
                path,
                passed,
                rs.len() - passed,
                ms
            );
        }
        let passed = results.iter().filter(|r| r.ok).count();
        println!(
            "total: {} passed, {} failed ({} file(s))",
            passed,
            results.len() - passed,
            o.positional.len()
        );
    }
    if parse_errors > 0 {
        3
    } else if results.iter().any(|r| !r.ok) || io_errors > 0 {
        1
    } else {
        0
    }
}

fn json_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// BPE-free proxy: one unit per alphanumeric run and per punctuation char.
/// Labelled as a proxy everywhere it is reported — it is not a model tokenizer.
fn approx_subtokens(src: &str) -> usize {
    let mut n = 0usize;
    let mut in_word = false;
    for c in src.chars() {
        if c.is_alphanumeric() || c == '_' {
            if !in_word {
                n += 1;
                in_word = true;
            }
        } else if c.is_whitespace() {
            in_word = false;
        } else {
            n += 1;
            in_word = false;
        }
    }
    n
}

/// `brev ast <FILE>` — W9 canonical s-expr AST for the selfhost subset.
/// Outside-subset files exit 1 with `E-AST: FILE: outside AST subset: ...`;
/// tests/selfhost_parser_diff.py counts those as explained skips.
fn cmd_ast(args: &[String]) -> i32 {
    let o = parse_opts(args);
    if o.positional.len() != 1 {
        eprintln!("ast: missing <file.brev>");
        return 2;
    }
    let path = &o.positional[0];
    let src = match read_file(path) {
        Ok(s) => s,
        Err(e) => return fail(&e, o.json),
    };
    match parse::ast_dump(&src) {
        Ok(text) => {
            println!("{}", text);
            0
        }
        Err(e) => {
            eprintln!("E-AST: {}: {}", path, e.msg);
            1
        }
    }
}

fn cmd_tokens(args: &[String]) -> i32 {
    let o = parse_opts(args);
    if o.positional.is_empty() {
        eprintln!("tokens: missing <file...>");
        return 2;
    }
    if o.lex {
        // W8: поток лексем в JSON (один объект на файл) — эталон для
        // `examples/selfhost/tokenizer.brev`, сверяется tests/selfhost_diff.py.
        for p in &o.positional {
            let src = match read_file(p) {
                Ok(s) => s,
                Err(e) => return fail(&e, o.json),
            };
            match brev_core::parse::lex_json(&src) {
                Ok(tokens) => {
                    println!("{{\"file\":{},\"tokens\":{}}}", json_str(p), tokens);
                }
                Err(e) => {
                    eprintln!("E-READ: {}: {}", p, e.msg);
                    return 1;
                }
            }
        }
        return 0;
    }
    let mut rows = Vec::new();
    for p in &o.positional {
        let src = match read_file(p) {
            Ok(s) => s,
            Err(e) => return fail(&e, o.json),
        };
        let chars = src.chars().count();
        let lines = src.lines().count();
        let lex = count_lexemes(&src);
        let sub = approx_subtokens(&src);
        rows.push((p.clone(), chars, lines, lex, sub));
    }
    if o.json {
        let mut s = String::from("{\"files\":[");
        for (i, (p, c, l, lex, sub)) in rows.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{\"file\":\"{}\",\"chars\":{},\"lines\":{},\"lexemes\":{},\"subtokens_approx\":{}}}",
                p.replace('\\', "\\\\").replace('"', "\\\""),
                c,
                l,
                lex,
                sub
            ));
        }
        s.push_str("]}");
        println!("{}", s);
    } else {
        println!(
            "{:<28} {:>8} {:>6} {:>9} {:>18}",
            "file", "chars", "lines", "lexemes", "subtokens~"
        );
        println!("{}", "-".repeat(74));
        for (p, c, l, lex, sub) in &rows {
            println!("{:<28} {:>8} {:>6} {:>9} {:>18}", p, c, l, lex, sub);
        }
        println!("\nsubtokens~ = alphanumeric runs + punctuation (proxy, not a model tokenizer)");
    }
    0
}

/// `brev serve [--port N] [--host H] [--once]` — сетевой live-образ.
/// Эффекты (`:fs`, `:proc`, `:env`) в сервере запрещены: см. `serve.rs`.
fn cmd_serve(args: &[String]) -> i32 {
    let mut port = 7878u16;
    let mut host = String::from("127.0.0.1");
    let mut once = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--port" => {
                if let Some(value) = args.get(index + 1).and_then(|v| v.parse().ok()) {
                    port = value;
                    index += 1;
                }
            }
            "--host" => {
                if let Some(value) = args.get(index + 1) {
                    host = value.clone();
                    index += 1;
                }
            }
            "--once" => once = true,
            _ => {}
        }
        index += 1;
    }
    let address = format!("{host}:{port}");
    let listener = match std::net::TcpListener::bind(&address) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("E-IO: не удалось занять {address}: {error}");
            return 1;
        }
    };
    println!("brev serve: http://{address}/ — эффекты (:fs :proc :env) запрещены");
    match brev_core::serve::serve(listener, if once { Some(1) } else { None }) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("E-IO: {error}");
            1
        }
    }
}

/// `brev build <file> [-o out]` — программа с `load(...)` в один файл.
fn cmd_build(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("build: missing <file.brev>");
            return 2;
        }
    };
    let entry = std::path::PathBuf::from(&path);
    let mut loader = |name: &str| -> Result<String, String> {
        std::fs::read_to_string(name).map_err(|e| format!("{}: {}", name, e))
    };
    let bundled = match brev_core::parse::bundle(&entry, &mut loader) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("E-READ: {error}");
            return 1;
        }
    };
    let output = match &o.out {
        Some(target) => {
            if let Err(error) = std::fs::write(target, &bundled) {
                eprintln!("E-IO: {target}: {error}");
                return 1;
            }
            target.clone()
        }
        None => String::from("-"),
    };
    if output == "-" {
        println!("{bundled}");
    } else {
        let lines = bundled.lines().count();
        println!("built {output}: {lines} line(s), no load(...) left");
    }
    0
}

/// `brev pack <ENTRY.brev> -o <OUT.brev>` — программа с `load(...)` в один
/// файл (W8). Строгий вариант `build`: цикл, нелитеральный `load` и
/// отсутствующий модуль — ошибки с диагностикой, а не молчаливый разрез.
fn cmd_pack(args: &[String]) -> i32 {
    let o = parse_opts(args);
    let path = match o.positional.first() {
        Some(p) => p.clone(),
        None => {
            eprintln!("pack: missing <ENTRY.brev>");
            return 2;
        }
    };
    let entry = std::path::PathBuf::from(&path);
    let mut loader = |name: &str| -> Result<String, String> {
        std::fs::read_to_string(name).map_err(|e| format!("{}", e))
    };
    let packed = match brev_core::parse::pack(&entry, &mut loader) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("E-PACK: {error}");
            return 1;
        }
    };
    let output = match &o.out {
        Some(target) => {
            if let Err(error) = std::fs::write(target, &packed) {
                eprintln!("E-IO: {target}: {error}");
                return 1;
            }
            target.clone()
        }
        None => String::from("-"),
    };
    if output == "-" {
        println!("{packed}");
    } else {
        let lines = packed.lines().count();
        println!("packed {output}: {lines} line(s), no load(...) left");
    }
    0
}

/// `brev lsp` — language server для редакторов: диагностика на открытии и правке.
fn cmd_lsp() -> i32 {
    use std::io::{Read, Write};
    let mut server = brev_core::lsp::Server::new();
    let mut input = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // Заголовки: Content-Length, затем ровно столько байт тела.
        let header_end = loop {
            if let Some(position) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break position;
            }
            match input.read(&mut chunk) {
                Ok(0) => return 0,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(_) => return 1,
            }
        };
        let header = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let length: usize = header
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length:"))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0);
        let body_start = header_end + 4;
        while buffer.len() < body_start + length {
            match input.read(&mut chunk) {
                Ok(0) => return 0,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(_) => return 1,
            }
        }
        let body = String::from_utf8_lossy(&buffer[body_start..body_start + length]).to_string();
        buffer.drain(..body_start + length);
        let outgoing = server.handle(&body);
        for message in outgoing {
            let framed = brev_core::lsp::frame(&message);
            if stdout.write_all(framed.as_bytes()).is_err() {
                return 0;
            }
            let _ = stdout.flush();
        }
        if body.contains("\"exit\"") {
            return 0;
        }
    }
}

/// `brev install` — язык становится скриптовым: `#!/usr/bin/env -S brev run`.
fn cmd_install(args: &[String]) -> i32 {
    let mut directory = std::env::var("HOME")
        .map(|home| format!("{home}/.local/bin"))
        .unwrap_or_else(|_| "/usr/local/bin".to_string());
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--dir" && index + 1 < args.len() {
            directory = args[index + 1].clone();
            index += 2;
        } else {
            index += 1;
        }
    }
    let target = std::path::Path::new(&directory).join("brev");
    let source = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("E-INSTALL: не удалось найти собственный бинарь: {error}");
            return 1;
        }
    };
    if let Err(error) = std::fs::create_dir_all(&directory) {
        eprintln!("E-INSTALL: каталог {}: {error}", directory);
        return 1;
    }
    if let Err(error) = std::fs::copy(&source, &target) {
        eprintln!("E-INSTALL: копирование в {}: {error}", target.display());
        return 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
    }
    println!("brev установлен: {}", target.display());
    let path = std::env::var("PATH").unwrap_or_default();
    if path.split(':').any(|entry| entry == directory) {
        println!("каталог уже в PATH — можно писать скрипты с shebang.");
    } else {
        println!("добавь в PATH: export PATH=\"{directory}:$PATH\"");
    }
    println!("#!/usr/bin/env -S brev run");
    0
}

fn cmd_caps() -> i32 {
    println!("capability   grants");
    println!("------------ ------------------------------------");
    println!(":fs          read(path) write(path data) ls glob exists? is_dir?");
    println!("             is_file? mkdir size load (plus path helpers)");
    println!(":proc        exec(\"prog\" \"arg\" ...) -> {{code out err}}");
    println!(":time        now()");
    println!(":rand        rand()");
    println!(":env         env(\"KEY\") args()");
    println!(":net         net_connect(host port [ms]) tcp_send(fd s)");
    println!("             tcp_recv(fd n) tcp_close(fd) http_get(url [ms])");
    println!("declare:     caps(:fs :proc).");
    println!("note:        cap denials are NOT catchable by try/attempt");
    println!("             (brev_eval_ctx host contexts can further restrict caps)");
    0
}

fn main() {
    // A closed stdout (`brev ... | head`) must end the process quietly, not with
    // a panic message: every other command line tool behaves that way.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = info.to_string();
        if text.contains("failed printing to stdout") || text.contains("Broken pipe") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
    // The interpreter recurses on the Rust stack (eval -> apply -> eval). A
    // 1 MB Windows main-thread stack would overflow long before the logical
    // depth limit, so the whole CLI runs on a 32 MB stack: depth 512 * ~8
    // frames * ~4 KB stays well inside it, and `--max-depth` remains the only
    // limit a program can hit.
    // `--stack-mb N` (или BREV_STACK_MB) увеличивает стек интерпретатора:
    // глубина рекурсии ограничена нативным стеком, и потолок растёт вместе с ним.
    let stack_mb = std::env::args()
        .collect::<Vec<String>>()
        .windows(2)
        .find(|pair| pair[0] == "--stack-mb")
        .and_then(|pair| pair[1].parse::<usize>().ok())
        .or_else(|| {
            std::env::var("BREV_STACK_MB")
                .ok()
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(32)
        .clamp(8, 1024);
    std::env::set_var("BREV_STACK_MB_EFFECTIVE", stack_mb.to_string());
    let worker = std::thread::Builder::new()
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn interpreter thread");
    let code = worker.join().unwrap_or(2);
    std::process::exit(code);
}

fn real_main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        usage();
        return 2;
    }
    match argv[0].as_str() {
        "run" => cmd_run(&argv[1..]),
        "eval" => cmd_eval(&argv[1..]),
        "repl" => cmd_repl(&argv[1..]),
        "watch" => cmd_watch(&argv[1..]),
        "fmt" => cmd_fmt(&argv[1..]),
        "dump" => cmd_dump(&argv[1..]),
        "check" => cmd_check(&argv[1..]),
        "test" => cmd_test(&argv[1..]),
        "tokens" => cmd_tokens(&argv[1..]),
        "ast" => cmd_ast(&argv[1..]),
        "caps" => cmd_caps(),
        "install" => cmd_install(&argv[1..]),
        "lsp" => cmd_lsp(),
        "build" => cmd_build(&argv[1..]),
        "pack" => cmd_pack(&argv[1..]),
        "serve" => cmd_serve(&argv[1..]),
        "-h" | "--help" | "help" => {
            usage();
            0
        }
        "-V" | "--version" | "version" => {
            println!("brev {}", VERSION);
            0
        }
        other => {
            eprintln!("brev: unknown command `{}`", other);
            usage();
            2
        }
    }
}
