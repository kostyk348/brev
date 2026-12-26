//! Canonical printing (`brev fmt`) and image dumping (`brev dump`).
//!
//! Two properties are required and tested:
//! * **idempotent**: `fmt(fmt(x)) == fmt(x)`;
//! * **re-readable**: `parse(fmt(x))` produces the same program.
//!
//! Canonical form: one clause per line, no blank lines, minimal parentheses,
//! infix operators restored, `if … then … else`, `'data`, `\\(x) body`.

use std::rc::Rc;

use crate::parse::{Item, Program};
use crate::value::{Env, Val};

pub fn format_program(p: &Program) -> String {
    let mut out = String::new();
    for item in &p.items {
        match item {
            Item::Record { name, fields, .. } => {
                let names: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
                out.push_str(&format!("record {}({}).\n", name, names.join(" ")));
            }
            Item::Variant { name, ctors, .. } => {
                let parts: Vec<String> = ctors
                    .iter()
                    .map(|(ctor, params)| {
                        if params.is_empty() {
                            ctor.to_string()
                        } else {
                            let ps: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                            format!("{}({})", ctor, ps.join(" "))
                        }
                    })
                    .collect();
                out.push_str(&format!("variant {}({}).\n", name, parts.join(" ")));
            }
            Item::Macro {
                name,
                params,
                template,
                ..
            } => {
                let params: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                out.push_str(&format!("macro {}({}) = ", name, params.join(" ")));
                render_quasi(template, &mut out);
                out.push('.');
                out.push('\n');
            }
            Item::Clause(c) => {
                out.push_str(&c.name);
                pats_text(&c.pats, c.variadic, c.relaxed, &mut out);
                out.push_str(" = ");
                expr(&c.body, 0, &mut out);
                if let Some(g) = &c.guard {
                    out.push_str(" when ");
                    expr(g, 0, &mut out);
                }
                out.push_str(".\n");
            }
            Item::Export { names, .. } => {
                let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
                out.push_str(&format!("export {}.\n", names.join(" ")));
            }
            Item::Undef { names, .. } => {
                let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
                out.push_str(&format!("undef {}.\n", names.join(" ")));
            }
            Item::Contract {
                name,
                needs,
                ensures,
                ..
            } => {
                out.push_str("contract ");
                out.push_str(name);
                if let Some(n) = needs {
                    out.push_str(" needs ");
                    expr(n, 0, &mut out);
                }
                if let Some(e) = ensures {
                    out.push_str(" ensures ");
                    expr(e, 0, &mut out);
                }
                out.push_str(".\n");
            }
            Item::Binding { name, body, .. } => {
                out.push_str(name);
                out.push_str(" = ");
                expr(body, 0, &mut out);
                out.push_str(".\n");
            }
            Item::Expr(e) => {
                expr(e, 0, &mut out);
                out.push_str(".\n");
            }
        }
    }
    out
}

/// Canonical text of one expression — used by diagnostics that quote a guard,
/// a contract clause or an argument (`verify`/`effects`).
pub fn render_expr(v: &Val) -> String {
    let mut s = String::new();
    expr(v, 0, &mut s);
    s
}

/// Dump the live image as source. Sorted by name, so two runs are byte-identical.
/// Function values that are closures over a local scope cannot be rebuilt from
/// text; they are returned in `skipped` instead of being dumped silently wrong.
pub fn dump_image(env: &Env) -> (String, Vec<String>) {
    let scope = env.borrow();
    let mut keys: Vec<Rc<str>> = scope.vars.keys().cloned().collect();
    keys.sort();
    let mut out = String::new();
    let mut skipped = Vec::new();
    for k in keys {
        let v = match scope.vars.get(&k) {
            Some(v) => v,
            None => continue,
        };
        match v {
            Val::Builtin(_) => {}
            Val::Fn(c) => {
                if &*c.name == "<lambda>" {
                    skipped.push(k.to_string());
                    continue;
                }
                for cl in &c.clauses {
                    out.push_str(&c.name);
                    pats_text(&cl.pats, cl.variadic, false, &mut out);
                    out.push_str(" = ");
                    expr(&cl.body, 0, &mut out);
                    if let Some(g) = &cl.guard {
                        out.push_str(" when ");
                        expr(g, 0, &mut out);
                    }
                    out.push_str(".\n");
                }
            }
            data => {
                out.push_str(&k);
                out.push_str(" = ");
                value_expr(data, &mut out);
                out.push_str(".\n");
            }
        }
    }
    (out, skipped)
}

fn pats_text(pats: &[crate::parse::Pat], variadic: bool, relaxed: bool, out: &mut String) {
    out.push('(');
    for (i, p) in pats.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&p.to_string());
        if relaxed && i == 0 {
            out.push_str(" :any");
        }
    }
    if relaxed && pats.is_empty() {
        out.push_str(":any");
    }
    if variadic {
        if !pats.is_empty() {
            out.push(' ');
        }
        out.push_str("...");
    }
    out.push(')');
}

/// Binding power of infix forms; higher binds tighter.
fn op_prec(op: &str) -> Option<u8> {
    Some(match op {
        "or" => 1,
        "and" => 2,
        "=" | "<" | "<=" | ">" | ">=" => 3,
        "+" | "-" => 4,
        "*" | "/" | "%" => 5,
        _ => return None,
    })
}

/// Heads whose two-argument form is idiomatic as a pipe: `xs|filter(p)` is
/// the project's style (all examples, README), so the canonical form keeps
/// it instead of expanding to `filter(p xs)`. Single-argument calls and
/// non-pipe heads (constructors, `get`, `format`, user functions) always
/// print in prefix form.
fn pipe_head(name: &str) -> bool {
    matches!(name, "map" | "filter" | "reduce" | "join" | "split")
}

/// The last argument of a piped call is the *subject* — a bare name or
/// another piped call (a chain like `xs|filter(p)|map(f)` is subject-shaped
/// all the way down). Anything else (literals, `if`, infix, constructors)
/// prints in prefix form.
fn subject_shaped(v: &Val) -> bool {
    match v {
        Val::Sym(_) => true,
        Val::List(items) => {
            items.len() >= 3
                && matches!(&items[0], Val::Sym(h) if pipe_head(&**h))
                && subject_shaped(items.last().unwrap())
        }
        _ => false,
    }
}

fn expr(v: &Val, min: u8, out: &mut String) {
    let (s, prec) = render(v);
    if prec < min {
        out.push('(');
        out.push_str(&s);
        out.push(')');
    } else {
        out.push_str(&s);
    }
}

/// An argument keeps its boundary only if it cannot swallow the next one, so a
/// non-final infix argument is parenthesised. The final argument needs no
/// parentheses: the head's arity closes the list.
fn arg_text(v: &Val, is_last: bool) -> String {
    if !is_last {
        if let Val::List(items) = v {
            if let Some(Val::Sym(h)) = items.first() {
                let is_infix = op_prec(h).is_some() && items.len() == 3;
                let is_prefix = (&**h == "-" || &**h == "not") && items.len() == 2;
                if is_infix || is_prefix {
                    let mut s = String::new();
                    expr(v, 0, &mut s);
                    return format!("({})", s);
                }
            }
        }
    }
    let mut s = String::new();
    expr(v, 0, &mut s);
    s
}

/// Печать шаблона макроса: списки в скобках, `unquote` — как `,имя`.
/// Инфиксный печататель тут не годится: `,x + ,x` не читается обратно,
/// а `(+ ,x ,x)` — читается.
fn render_quasi(template: &Val, out: &mut String) {
    fn text(v: &Val) -> String {
        match v {
            Val::List(items) if !items.is_empty() => {
                if let Val::Sym(head) = &items[0] {
                    if &**head == "unquote" && items.len() == 2 {
                        return format!(",{}", text(&items[1]));
                    }
                }
                let parts: Vec<String> = items.iter().map(text).collect();
                format!("({})", parts.join(" "))
            }
            other => other.to_string(),
        }
    }
    out.push('`');
    out.push_str(&text(template));
}

/// Print a subject (the piped value) without wrapping parentheses: a bare
/// name, or a chain of pipe heads which parses left-associatively
/// (`xs|filter(p)|map(f)`). Only subject-shaped values reach this, so no
/// infix can appear here.
fn render_subject(v: &Val, out: &mut String) {
    match v {
        Val::Sym(s) => out.push_str(s),
        Val::List(items)
            if items.len() >= 3
                && matches!(&items[0], Val::Sym(h) if pipe_head(&**h))
                && subject_shaped(items.last().unwrap()) =>
        {
            let name = match &items[0] {
                Val::Sym(h) => &**h,
                _ => unreachable!(),
            };
            render_subject(items.last().unwrap(), out);
            out.push('|');
            out.push_str(name);
            out.push('(');
            for (i, a) in items[1..items.len() - 1].iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push_str(&arg_text(a, false));
            }
            out.push(')');
        }
        // subject_shaped guarantees the two arms above; kept total for safety
        other => expr(other, 0, out),
    }
}

fn render(v: &Val) -> (String, u8) {
    if let Val::List(items) = v {
        if items.is_empty() {
            return ("()".to_string(), 7);
        }
        if let Val::Sym(h) = &items[0] {
            let name: &str = h;
            if name == "cond" && items.len() >= 2 {
                // cond c1 then v1 … else v — парное количество аргументов,
                // непарный хвост это `else`.
                let mut out = String::from("cond");
                let mut index = 1;
                while index + 1 < items.len() {
                    out.push(' ');
                    expr(&items[index], 0, &mut out);
                    out.push_str(" then ");
                    expr(&items[index + 1], 0, &mut out);
                    index += 2;
                }
                if index < items.len() {
                    out.push_str(" else ");
                    expr(&items[index], 0, &mut out);
                }
                return (out, 0);
            }
            if name == "if" && items.len() == 4 {
                let mut s = String::from("if ");
                expr(&items[1], 0, &mut s);
                s.push_str(" then ");
                expr(&items[2], 0, &mut s);
                s.push_str(" else ");
                expr(&items[3], 0, &mut s);
                return (s, 0);
            }
            if name == "case" && items.len() >= 3 {
                let mut s = String::from("case ");
                expr(&items[1], 0, &mut s);
                for branch in &items[2..] {
                    if let Val::List(parts) = branch {
                        if let Some(Val::Sym(kind)) = parts.first() {
                            if &**kind == "when" && parts.len() == 3 {
                                s.push_str(" when ");
                                expr(&parts[1], 0, &mut s);
                                s.push_str(" then ");
                                expr(&parts[2], 0, &mut s);
                                continue;
                            }
                            if &**kind == "else" && parts.len() == 2 {
                                s.push_str(" else ");
                                expr(&parts[1], 0, &mut s);
                                continue;
                            }
                        }
                    }
                }
                return (s, 0);
            }
            if name == "quote" && items.len() == 2 {
                let mut s = String::from("'");
                data(&items[1], &mut s);
                return (s, 7);
            }
            if name == "lambda" && items.len() == 3 {
                let params = items[1].as_list().unwrap_or(&[]);
                let mut s = String::from("\\(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        s.push(' ');
                    }
                    s.push_str(&p.to_string());
                }
                s.push_str(") ");
                expr(&items[2], 0, &mut s);
                return (s, 7);
            }
            // `x is int` — the surface form of `is(x :int)`. Printing the call
            // form would not re-parse: `n :int` is parsed as field access.
            if name == "is" && items.len() == 3 {
                if let Val::Key(k) = &items[2] {
                    let mut s = String::new();
                    expr(&items[1], 3, &mut s);
                    s.push_str(" is ");
                    s.push_str(k);
                    return (s, 3);
                }
            }
            if let Some(p) = op_prec(name) {
                if items.len() == 3 {
                    let mut s = String::new();
                    expr(&items[1], p, &mut s);
                    s.push(' ');
                    s.push_str(name);
                    s.push(' ');
                    expr(&items[2], p + 1, &mut s);
                    return (s, p);
                }
            }
            if (name == "-" || name == "not") && items.len() == 2 {
                let mut s = String::new();
                if name == "not" {
                    s.push_str("not ");
                } else {
                    s.push('-');
                }
                expr(&items[1], 7, &mut s);
                return (s, 6);
            }
            // Canonical keeps the pipe idiom: `xs|filter(even?)|map(sq)`
            // instead of `map(sq filter(even? xs))`. The piped value parses
            // back to the same call (the pipe appends the subject as the
            // last argument), so this is a pure printing choice.
            if items.len() >= 3 && pipe_head(name) && subject_shaped(items.last().unwrap()) {
                let mut s = String::new();
                render_subject(&items[items.len() - 1], &mut s);
                s.push('|');
                s.push_str(name);
                s.push('(');
                for (i, a) in items[1..items.len() - 1].iter().enumerate() {
                    if i > 0 {
                        s.push(' ');
                    }
                    // These are no longer the final argument, so an infix
                    // one keeps its boundary like any non-final argument.
                    s.push_str(&arg_text(a, false));
                }
                s.push(')');
                return (s, 1);
            }
            let mut s = String::from(name);
            s.push('(');
            let argc = items.len() - 1;
            for (i, a) in items[1..].iter().enumerate() {
                if i > 0 {
                    s.push(' ');
                }
                s.push_str(&arg_text(a, i + 1 == argc));
            }
            s.push(')');
            return (s, 7);
        }
        // head is not a name, e.g. an applied lambda: print the list in full
        let mut s = String::from("(");
        for (i, it) in items.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            expr(it, 0, &mut s);
        }
        s.push(')');
        return (s, 7);
    }
    (v.to_string(), 7)
}

/// Runtime value as source. A runtime list is *data*, never a call, so it is
/// always printed quoted: `nums = '(0 1 2).` re-reads as the same list.
fn value_expr(v: &Val, out: &mut String) {
    match v {
        Val::List(_) => {
            out.push('\'');
            data(v, out);
        }
        Val::Map(pairs) => {
            out.push_str("dict(");
            for (i, (k, v)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                value_expr(k, out);
                out.push(' ');
                value_expr(v, out);
            }
            out.push(')');
        }
        Val::Fn(_) | Val::Builtin(_) => out.push_str("nil"),
        other => out.push_str(&other.to_string()),
    }
}

/// Quoted data always prints in parenthesised list form, which the reader
/// accepts back as data (`'(a b)`, `'(fact 21)`).
fn data(v: &Val, out: &mut String) {
    match v {
        Val::List(items) => {
            out.push('(');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                data(it, out);
            }
            out.push(')');
        }
        other => out.push_str(&other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn fmt(src: &str) -> String {
        format_program(&parse(src).expect("parse"))
    }

    #[test]
    fn canonical_form_is_stable() {
        let once = fmt("fact(n)=1 when n<=1.\nfact(n) = n*fact(n-1).\n");
        assert_eq!(
            once,
            "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\n"
        );
        // idempotent
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn parens_are_minimal_but_preserve_meaning() {
        assert_eq!(fmt("x = (1 + 2) * 3.\n"), "x = (1 + 2) * 3.\n");
        assert_eq!(fmt("x = 1 + 2 * 3.\n"), "x = 1 + 2 * 3.\n");
        assert_eq!(fmt("x = 1 - (2 - 3).\n"), "x = 1 - (2 - 3).\n");
    }

    #[test]
    fn arguments_are_parenthesised_when_they_would_swallow_the_next() {
        // infix inside an argument list keeps its boundary
        assert_eq!(
            fmt("f(a b) = a + b.\nx = f(1 + 2 3).\n"),
            "f(a b) = a + b.\nx = f((1 + 2) 3).\n"
        );
    }

    #[test]
    fn pipes_are_canonical_and_idempotent() {
        // W1: `fmt --check` must accept the pipe style the project writes
        // in, so the canonical form keeps it. The expanded form maps to the
        // same canonical text, because both parse to the same AST.
        let once = fmt("r = xs|filter(even?)|map(sq).\n");
        assert_eq!(once, "r = xs|filter(even?)|map(sq).\n");
        assert_eq!(fmt("r = map(sq filter(even? xs)).\n"), once);
        assert_eq!(fmt(&once), once);
        // chains render without nesting parentheses
        assert_eq!(
            fmt("r = reduce(add 0 map(sq filter(even? nums))).\n"),
            "r = nums|filter(even?)|map(sq)|reduce(add 0).\n"
        );
    }

    #[test]
    fn non_pipe_heads_stay_prefix() {
        assert_eq!(fmt("r = len(xs).\n"), "r = len(xs).\n");
        assert_eq!(fmt("r = get(\"a\" d).\n"), "r = get(\"a\" d).\n");
        assert_eq!(
            fmt("r = join(\", \" list(1 2)).\n"),
            "r = join(\", \" list(1 2)).\n"
        );
        assert_eq!(fmt("p = Point(3 4).\n"), "p = Point(3 4).\n");
        // a literal or constructed last argument is not a subject
        assert_eq!(fmt("r = map(f list(1 2)).\n"), "r = map(f list(1 2)).\n");
        assert_eq!(fmt("r = map(f 1).\n"), "r = map(f 1).\n");
    }

    #[test]
    fn pipe_in_infix_operand_keeps_its_boundary() {
        // `|` binds looser than `/`, so the operand gets parentheses; the
        // result re-parses and re-prints identically.
        let once = fmt("m = reduce(add 0 xs) / len(xs).\n");
        assert_eq!(once, "m = (xs|reduce(add 0)) / len(xs).\n");
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn quote_and_lambda_round_trip() {
        let once = fmt("r = 'fact(21).\nq = \\(x y) x + y.\n");
        assert_eq!(once, "r = '(fact 21).\nq = \\(x y) x + y.\n");
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn if_expression_round_trips() {
        let once = fmt("f(x) = if x > 0 then x else -x.\n");
        assert_eq!(once, "f(x) = if x > 0 then x else -x.\n");
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn variadic_head_round_trips() {
        let once = fmt("sum(...) = reduce(add 0 args).\n");
        assert_eq!(once, "sum(...) = args|reduce(add 0).\n");
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn patterns_round_trip_and_are_idempotent() {
        let src = "fact(0) = 1.\n\
                   fact(n) = n * fact(n - 1).\n\
                   len2([]) = 0.\n\
                   len2([_ | rest]) = 1 + len2(rest).\n\
                   kind(0|1) = \"reset\".\n\
                   kind(_) = \"other\".\n\
                   pair(x x) = true.\n\
                   pair(_ _) = false.\n\
                   area({x y}) = x * y.\n\
                   nested([[a | as] | rest]) = a.\n";
        let once = fmt(src);
        let want = "fact(0) = 1.\n\
                    fact(n) = n * fact(n - 1).\n\
                    len2([]) = 0.\n\
                    len2([_ | rest]) = 1 + len2(rest).\n\
                    kind(0 | 1) = \"reset\".\n\
                    kind(_) = \"other\".\n\
                    pair(x x) = true.\n\
                    pair(_ _) = false.\n\
                    area({x y}) = x * y.\n\
                    nested([[a | as] | rest]) = a.\n";
        assert_eq!(once, want);
        assert_eq!(fmt(&once), once);
    }

    #[test]
    fn dump_image_prints_patterns_back() {
        use crate::eval::{load, Vm};
        use crate::value::Scope;
        let mut vm = Vm::new();
        let env = Scope::child(None);
        let p = parse("fact(0) = 1.\nfact(n) = n * fact(n - 1).\n").unwrap();
        load(&mut vm, &p, &env).unwrap();
        let (text, skipped) = dump_image(&env);
        assert!(skipped.is_empty());
        assert_eq!(text, "fact(0) = 1.\nfact(n) = n * fact(n - 1).\n");
        assert!(parse(&text).is_ok());
    }

    #[test]
    fn runtime_lists_dump_as_quoted_data() {
        use crate::eval::{load, Vm};
        use crate::value::Scope;
        let mut vm = Vm::new();
        let env = Scope::child(None);
        let p = parse("nums = range(0 3).\nf(x) = x * 2.\n").unwrap();
        load(&mut vm, &p, &env).unwrap();
        let (text, skipped) = dump_image(&env);
        assert!(skipped.is_empty());
        assert_eq!(text, "f(x) = x * 2.\nnums = '(0 1 2).\n");
        // the dump is a program: loading it reproduces the same image
        let p2 = parse(&text).unwrap();
        let mut vm2 = Vm::new();
        let env2 = Scope::child(None);
        load(&mut vm2, &p2, &env2).unwrap();
        let (again, _) = dump_image(&env2);
        assert_eq!(again, text);
    }
}
