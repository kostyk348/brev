//! Static checker: names, arity, declared effects. Not types — types are M2.
//!
//! Design rule: the checker never blocks execution. It returns diagnostics and
//! the caller (agent or human) decides. Every diagnostic names a fix.

use std::collections::HashMap;

use crate::builtins::{self, Cap};
use crate::error::json_escape_into;
use crate::parse::{Item, Program};
use crate::value::Val;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ar {
    Exact(usize),
    Variadic,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub code: &'static str,
    pub line: Option<u32>,
    pub msg: String,
    pub hint: String,
}

impl Diag {
    /// `{"code":"E-ARITY","line":4,"msg":"...","hint":"..."}`
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"code\":\"");
        s.push_str(self.code);
        s.push_str("\",\"line\":");
        match self.line {
            Some(l) => s.push_str(&l.to_string()),
            None => s.push_str("null"),
        }
        s.push_str(",\"msg\":\"");
        json_escape_into(&mut s, &self.msg);
        s.push_str("\",\"hint\":\"");
        json_escape_into(&mut s, &self.hint);
        s.push_str("\"}");
        s
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub diags: Vec<Diag>,
    pub caps: u32,
    pub defs: Vec<(String, Ar)>,
    /// Capabilities used but not declared — the one thing `check --fix` can add.
    pub missing_caps: Vec<&'static str>,
}

impl Report {
    pub fn is_ok(&self) -> bool {
        self.diags.is_empty()
    }

    pub fn to_json(&self, file: &str) -> String {
        let mut s = String::from("{\"file\":\"");
        json_escape_into(&mut s, file);
        s.push_str("\",\"ok\":");
        s.push_str(if self.is_ok() { "true" } else { "false" });
        s.push_str(",\"defs\":");
        s.push_str(&self.defs.len().to_string());
        s.push_str(",\"diags\":[");
        for (i, d) in self.diags.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&d.to_json());
        }
        s.push_str("]}");
        s
    }

    pub fn to_text(&self, file: &str) -> String {
        if self.diags.is_empty() {
            return format!("{}: ok ({} definition(s))", file, self.defs.len());
        }
        let mut out = String::new();
        for d in &self.diags {
            let at = match d.line {
                Some(l) => format!(":{}, ", l),
                None => String::new(),
            };
            out.push_str(&format!("{}{} {} — {}\n  hint: {}\n", d.code, at, file, d.msg, d.hint));
        }
        out.push_str(&format!(
            "{}: {} problem(s), {} definition(s)",
            file,
            self.diags.len(),
            self.defs.len()
        ));
        out
    }
}

pub fn check(program: &Program) -> Report {
    let mut report = Report::default();

    // Pass 1: module-level declarations and declared capabilities. Forward
    // references are legal, so declarations are collected before walking.
    for item in &program.items {
        match item {
            // Макрос: параметры известны, шаблон не исполняется — проверяем,
            // что имена внутри (`unquote` уходит в шаблон) не выглядят вызовами.
            Item::Macro { name, params, .. } => {
                report
                    .defs
                    .push((name.to_string(), Ar::Exact(params.len())));
            }
            Item::Record { name, fields, .. } => {
                report
                    .defs
                    .push((name.to_string(), Ar::Exact(fields.len())));
            }
            Item::Clause(c) => {
                let ar = if c.variadic {
                    Ar::Variadic
                } else {
                    Ar::Exact(c.params.len())
                };
                report.defs.push((c.name.to_string(), ar));
            }
            Item::Binding { name, .. } => report.defs.push((name.to_string(), Ar::Variadic)),
            Item::Expr(Val::List(items)) => {
                if let Some(Val::Sym(h)) = items.first() {
                    if &**h == "caps" {
                        for a in &items[1..] {
                            match a {
                                Val::Key(k) => match Cap::from_key(k) {
                                    Some(c) => report.caps |= c.bit(),
                                    None => report.diags.push(Diag {
                                        code: "E-CAP",
                                        line: None,
                                        msg: format!("unknown capability `:{}`", k),
                                        hint: "known: :fs :time :rand :env".to_string(),
                                    }),
                                },
                                other => report.diags.push(Diag {
                                    code: "E-TYPE",
                                    line: None,
                                    msg: format!("`caps` expects capability keywords, got {}", other),
                                    hint: "caps(:fs :time).".to_string(),
                                }),
                            }
                        }
                    }
                }
            }
            Item::Expr(_) => {}
        }
    }

    let module_scope: HashMap<String, Ar> = report.defs.iter().cloned().collect();
    let mut ck = Checker {
        scopes: vec![module_scope],
        diags: Vec::new(),
        caps: report.caps,
        missing_caps: Vec::new(),
    };
    for item in &program.items {
        match item {
            Item::Macro { .. } => {
                // шаблон — данные: имена внутри разрешаются в момент раскрытия
            }
            Item::Record { .. } => {}
            Item::Clause(c) => {
                let mut vars = HashMap::new();
                for p in &c.params {
                    vars.insert(p.to_string(), Ar::Variadic);
                }
                if c.variadic && c.params.is_empty() {
                    vars.insert("args".to_string(), Ar::Variadic);
                }
                ck.scopes.push(vars);
                if let Some(g) = &c.guard {
                    ck.walk(g, Some(c.line));
                }
                ck.walk(&c.body, Some(c.line));
                ck.scopes.pop();
            }
            Item::Binding { body, line, .. } => ck.walk(body, Some(*line)),
            Item::Expr(e) => ck.walk(e, None),
        }
    }
    report.diags.extend(ck.diags);
    report.missing_caps = ck.missing_caps;
    report
}

struct Checker {
    scopes: Vec<HashMap<String, Ar>>,
    diags: Vec<Diag>,
    caps: u32,
    missing_caps: Vec<&'static str>,
}

impl Checker {
    fn resolve(&self, name: &str) -> Option<Ar> {
        for s in self.scopes.iter().rev() {
            if let Some(a) = s.get(name) {
                return Some(*a);
            }
        }
        builtins::def(name).map(|d| match d.arity {
            Some(n) => Ar::Exact(n as usize),
            None => Ar::Variadic,
        })
    }

    fn err(&mut self, code: &'static str, line: Option<u32>, msg: String, hint: String) {
        self.diags.push(Diag { code, line, msg, hint });
    }

    fn walk(&mut self, form: &Val, line: Option<u32>) {
        match form {
            Val::Sym(s) => {
                if self.resolve(s).is_none() {
                    self.err(
                        "E-UNBOUND",
                        line,
                        format!("unbound name `{}`", s),
                        format!("define it first: {} = ... .", s),
                    );
                }
            }
            Val::List(items) => {
                if items.is_empty() {
                    return;
                }
                let head = &items[0];
                if let Val::Sym(h) = head {
                    match &**h {
                        "quote" | "caps" => return,
                        "lambda" => {
                            let params = items.get(1).and_then(|p| p.as_list()).unwrap_or(&[]);
                            let mut vars = HashMap::new();
                            for p in params {
                                if let Val::Sym(s) = p {
                                    vars.insert(s.to_string(), Ar::Variadic);
                                }
                            }
                            self.scopes.push(vars);
                            if let Some(body) = items.get(2) {
                                self.walk(body, line);
                            }
                            self.scopes.pop();
                            return;
                        }
                        "if" | "and" | "or" | "dbg" | "cond" => {
                            for a in &items[1..] {
                                self.walk(a, line);
                            }
                            return;
                        }
                        _ => {}
                    }
                    match self.resolve(h) {
                        None => {
                            self.err(
                                "E-UNBOUND",
                                line,
                                format!("unknown function `{}`", h),
                                format!("define it first: {}(...) = ... .", h),
                            );
                        }
                        Some(Ar::Exact(n)) => {
                            let got = items.len() - 1;
                            if got != n {
                                self.err(
                                    "E-ARITY",
                                    line,
                                    format!("`{}` expects {} argument(s), got {}", h, n, got),
                                    "check the call site".to_string(),
                                );
                            }
                        }
                        Some(Ar::Variadic) => {}
                    }
                    if let Some(d) = builtins::def(h) {
                        if d.cap != Cap::Pure && (self.caps & d.cap.bit()) == 0 {
                            if !self.missing_caps.contains(&d.cap.key()) {
                                self.missing_caps.push(d.cap.key());
                            }
                            self.err(
                                "E-EFFECT",
                                line,
                                format!(
                                    "`{}` requires capability :{} but the module declares none",
                                    d.name,
                                    d.cap.key()
                                ),
                                format!("add caps(:{}) at the top of the module", d.cap.key()),
                            );
                        }
                    }
                    for a in &items[1..] {
                        self.walk(a, line);
                    }
                } else {
                    for a in items.iter() {
                        self.walk(a, line);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn codes(src: &str) -> Vec<&'static str> {
        let p = parse(src).expect("parse");
        check(&p).diags.into_iter().map(|d| d.code).collect()
    }

    #[test]
    fn clean_program_has_no_diagnostics() {
        assert!(codes("f(x) = x * 2.\nf(3).").is_empty());
    }

    #[test]
    fn unbound_name_is_reported() {
        assert_eq!(codes("f(1)."), vec!["E-UNBOUND"]);
    }

    #[test]
    fn arity_mismatch_is_caught_before_eval() {
        // The parser knows arities, so a wrong argument count is a parse error
        // (E-ARITY) and never reaches the checker or the evaluator.
        let e = crate::parse::parse("f(x y) = x + y.\nf(1).").unwrap_err();
        assert_eq!(e.kind, crate::ErrKind::Arity);
    }

    #[test]
    fn undeclared_effect_is_reported() {
        assert_eq!(codes("now()."), vec!["E-EFFECT"]);
        assert!(codes("caps(:time).\nnow().").is_empty());
    }

    #[test]
    fn lambda_params_are_locals() {
        assert!(codes("r = range(0 3)|map(_ * 2).").is_empty());
    }

    #[test]
    fn guards_are_checked_too() {
        assert_eq!(codes("f(x) = 1 when undefined_thing.\n"), vec!["E-UNBOUND"]);
    }

    #[test]
    fn defs_are_collected_for_forward_refs() {
        let p = parse("a(x) = b(x).\nb(y) = y.").unwrap();
        let r = check(&p);
        assert!(r.is_ok(), "{:?}", r.diags);
        assert_eq!(r.defs.len(), 2);
    }
}
