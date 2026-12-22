//! Локальная проверка типов (M2b, первый срез).
//!
//! Это **не** полный вывод типов Хиндли–Милнера: проверяются места, где тип
//! виден по построению — литералы и встроенные функции. Если тип неизвестен,
//! он остаётся `Any` и проверка молчит: ложных ошибок быть не должно.

use crate::check::Diag;
use crate::parse::{Item, Program};
use crate::value::Val;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    Int,
    Flt,
    Str,
    Bool,
    List,
    Dict,
    Nil,
    Any,
}

impl Ty {
    fn is_number(self) -> bool {
        matches!(self, Ty::Int | Ty::Flt)
    }
    fn known(self) -> bool {
        self != Ty::Any
    }
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "число",
            Ty::Flt => "дробное",
            Ty::Str => "строка",
            Ty::Bool => "логическое",
            Ty::List => "список",
            Ty::Dict => "словарь",
            Ty::Nil => "nil",
            Ty::Any => "любое",
        }
    }
}

/// Пройти программу и вернуть найденные несоответствия типов.
/// Реализация — в `crate::infer` (унификация с переменными).
pub fn typecheck(program: &Program) -> Vec<Diag> {
    crate::infer::typecheck(program)
}

/// Локальный проход: литералы и сигнатуры встроенных без унификации.
/// Оставлен, потому что он ловит ошибки внутри одной клаузы даже там, где
/// вывод типов молчит (например, при неизвестных типах параметров).
pub fn typecheck_local(program: &Program) -> Vec<Diag> {
    let mut diags = Vec::new();
    for item in &program.items {
        match item {
            Item::Clause(c) => {
                infer(&c.body, c.line, &mut diags);
                if let Some(guard) = &c.guard {
                    infer(guard, c.line, &mut diags);
                }
            }
            Item::Binding { body, line, .. } => {
                infer(body, *line, &mut diags);
            }
            Item::Expr(e) => {
                infer(e, 0, &mut diags);
            }
            Item::Macro { .. } | Item::Record { .. } => {}
        }
    }
    diags
}

fn diag(code: &'static str, line: u32, msg: String, hint: &str) -> Diag {
    Diag {
        code,
        line: Some(line),
        msg,
        hint: hint.to_string(),
    }
}

fn mismatch(what: &str, expected: &str, got: Ty, line: u32) -> Diag {
    diag(
        "E-TYPE",
        line,
        format!(
            "{}: требуется {}, а выражение имеет тип {}",
            what,
            expected,
            got.name()
        ),
        "проверяются только очевидные случаи: литералы и встроенные функции",
    )
}

fn arg_type(items: &[Val], index: usize, line: u32, diags: &mut Vec<Diag>) -> Ty {
    match items.get(index + 1) {
        Some(arg) => infer(arg, line, diags),
        None => Ty::Any,
    }
}

/// Требовать строку/число/список; вернуть тип для дальнейшего вывода.
fn expect(
    items: &[Val],
    index: usize,
    want: Ty,
    fname: &str,
    line: u32,
    diags: &mut Vec<Diag>,
) -> Ty {
    let got = arg_type(items, index, line, diags);
    if got.known() && got != want {
        diags.push(diag(
            "E-TYPE",
            line,
            format!(
                "`{}`: аргумент {} имеет тип {}, а требуется {}",
                fname,
                index + 1,
                got.name(),
                want.name()
            ),
            "типы видны только у литералов и встроенных функций; неизвестное — молчит",
        ));
    }
    got
}

fn infer(form: &Val, line: u32, diags: &mut Vec<Diag>) -> Ty {
    match form {
        Val::Int(_) => Ty::Int,
        Val::Flt(_) => Ty::Flt,
        Val::Str(_) => Ty::Str,
        Val::Bool(_) => Ty::Bool,
        Val::Nil => Ty::Nil,
        Val::Key(_) => Ty::Any,
        Val::Sym(_) => Ty::Any,
        Val::List(items) => {
            if items.is_empty() {
                return Ty::List;
            }
            let Val::Sym(head) = &items[0] else {
                return Ty::Any;
            };
            let name: &str = head;
            match name {
                "+" => {
                    let (left, right) = (
                        arg_type(items, 0, line, diags),
                        arg_type(items, 1, line, diags),
                    );
                    match (left, right) {
                        (Ty::Str, Ty::Str) => Ty::Str,
                        (Ty::Str, other) if other.known() && !other.is_number() => {
                            diags.push(mismatch("`+`", "строка или число", other, line));
                            Ty::Any
                        }
                        (other, Ty::Str) if other.known() && !other.is_number() => {
                            diags.push(mismatch("`+`", "строка или число", other, line));
                            Ty::Any
                        }
                        (a, b) if a.is_number() && b.is_number() => Ty::Int,
                        (a, b) if !a.known() || !b.known() => Ty::Any,
                        (a, b) if a.is_number() != b.is_number() => {
                            diags.push(mismatch("`+`", "два числа или две строки", b, line));
                            Ty::Any
                        }
                        _ => Ty::Any,
                    }
                }
                "-" | "*" | "/" | "%" => {
                    for index in 0..2 {
                        let got = arg_type(items, index, line, diags);
                        if got.known() && !got.is_number() {
                            diags.push(mismatch(&format!("`{}`", name), "число", got, line));
                        }
                    }
                    Ty::Int
                }
                "<" | "<=" | ">" | ">=" | "=" => {
                    let (left, right) = (
                        arg_type(items, 0, line, diags),
                        arg_type(items, 1, line, diags),
                    );
                    let left_cat = left.is_number();
                    let right_cat = right.is_number();
                    if left.known() && right.known() && left_cat != right_cat {
                        diags.push(diag(
                            "E-TYPE",
                            line,
                            format!(
                                "сравнение {} и {}: разные категории",
                                left.name(),
                                right.name()
                            ),
                            "числа сравниваются с числами, строки со строками",
                        ));
                    }
                    Ty::Bool
                }
                "if" => {
                    if let Some(cond) = items.get(1) {
                        let cond_ty = infer(cond, line, diags);
                        if cond_ty.known() && !matches!(cond_ty, Ty::Bool | Ty::Nil) {
                            diags.push(mismatch(
                                "условие `if`",
                                "логическое значение",
                                cond_ty,
                                line,
                            ));
                        }
                    }
                    let a = items
                        .get(2)
                        .map(|v| infer(v, line, diags))
                        .unwrap_or(Ty::Any);
                    let b = items
                        .get(3)
                        .map(|v| infer(v, line, diags))
                        .unwrap_or(Ty::Any);
                    if a == b {
                        a
                    } else {
                        Ty::Any
                    }
                }
                "and" | "or" => Ty::Bool,
                "list" => {
                    for item in &items[1..] {
                        infer(item, line, diags);
                    }
                    Ty::List
                }
                "dict" => Ty::Dict,
                "len" => {
                    let got = arg_type(items, 0, line, diags);
                    if got.known() && !matches!(got, Ty::Str | Ty::List | Ty::Dict) {
                        diags.push(diag(
                            "E-TYPE",
                            line,
                            format!("`len`: {} не имеет длины", got.name()),
                            "len работает со строками, списками и словарями",
                        ));
                    }
                    Ty::Int
                }
                "upper" | "lower" | "trim" | "basename" | "dirname" | "json_print" => {
                    if matches!(name, "upper" | "lower" | "trim") {
                        expect(items, 0, Ty::Str, name, line, diags);
                    }
                    Ty::Str
                }
                "split" | "keys" | "vals" | "glob" | "ls" | "find_all" | "sort" | "range" => {
                    if name == "split" {
                        expect(items, 0, Ty::Str, name, line, diags);
                    }
                    if matches!(name, "sort" | "find_all") {
                        arg_type(items, 0, line, diags);
                    }
                    Ty::List
                }
                "join" | "find" | "replace" | "format" | "repeat" | "path_join" => {
                    if matches!(name, "join" | "find" | "replace" | "format" | "repeat") {
                        expect(items, 0, Ty::Str, name, line, diags);
                    }
                    Ty::Str
                }
                "matches?" | "contains?" | "starts?" | "ends?" | "exists?" | "is_dir?"
                | "is_file?" => Ty::Bool,
                "abs" | "round" | "floor" | "ceil" | "min" | "max" => {
                    let got = arg_type(items, 0, line, diags);
                    if got.known() && !got.is_number() && got != Ty::List {
                        diags.push(mismatch(&format!("`{}`", name), "число", got, line));
                    }
                    Ty::Int
                }
                // `nth(список i)` — контейнер первым; `get(ключ словарь)` — значение
                // последним (правило конвейера), поэтому у `get` словарь второй.
                "nth" => {
                    expect(items, 0, Ty::List, name, line, diags);
                    Ty::Any
                }
                "get" | "has?" => {
                    let dict = arg_type(items, 1, line, diags);
                    if dict.known() && dict != Ty::Dict {
                        diags.push(mismatch(
                            &format!("`{}`", name),
                            "словарь последним аргументом",
                            dict,
                            line,
                        ));
                    }
                    if name == "has?" {
                        Ty::Bool
                    } else {
                        Ty::Any
                    }
                }
                "map" | "filter" | "push" => {
                    expect(items, 0, Ty::List, name, line, diags);
                    Ty::List
                }
                "reduce" | "fold" | "sum" | "mean" => Ty::Any,
                _ => {
                    // Неизвестная функция: проверяем аргументы, результат — Any.
                    for index in 0..items.len().saturating_sub(1) {
                        arg_type(items, index, line, diags);
                    }
                    Ty::Any
                }
            }
        }
        _ => Ty::Any,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn errors(source: &str) -> Vec<String> {
        let program = parse(source).expect("разбор");
        typecheck_local(&program)
            .into_iter()
            .map(|d| d.msg)
            .collect()
    }

    #[test]
    fn catches_obvious_mismatches() {
        let found = errors("a = \"текст\" + 5.\nb = upper(42).\nc = len(3).\nd = map(1 \\(x) x).");
        assert_eq!(found.len(), 4, "нашли: {:?}", found);
        assert!(found.iter().any(|m| m.contains("`upper`")));
        assert!(found.iter().any(|m| m.contains("`len`")));
    }

    #[test]
    fn stays_silent_when_types_are_unknown_or_correct() {
        // ни одного ложного срабатывания: неизвестные типы молчат
        assert!(errors(
            "f(x) = x + 1.\ng(y) = upper(y).\na = \"a\" + \"b\".\nb = len(list(1 2)).\nc = min(list(4 2)).\nd = get(\"k\" dict())."
        )
        .is_empty());
    }

    #[test]
    fn get_takes_the_dict_last() {
        assert!(errors("d = get(\"k\" dict()).").is_empty());
        assert_eq!(errors("d = get(\"k\" \"not a dict\").").len(), 1);
    }
}
