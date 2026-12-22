//! Вывод типов (M2b): унификация с переменными вместо локальных догадок.
//!
//! Это рабочая часть Хиндли–Милнера без обобщения (no let-polymorphism):
//! параметры клауз получают переменные, вызовы унифицируют аргументы с
//! сигнатурой функции, а конфликт печатается как `E-TYPE`. Всё, что вывести
//! нельзя (словари, эффекты, лямбды), остаётся `Any` — проверка молчит, а не
//! выдумывает ошибку.

use std::collections::HashMap;

use crate::check::Diag;
use crate::parse::{Item, Program};
use crate::value::Val;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Var(u32),
    Int,
    Flt,
    Str,
    Bool,
    Num,
    List(Box<Ty>),
    Dict,
    Record(String),
    Nil,
    Any,
}

impl Ty {
    fn name(&self) -> String {
        match self {
            Ty::Var(_) => "любой".to_string(),
            Ty::Int => "число".into(),
            Ty::Flt => "дробное".into(),
            Ty::Str => "строка".into(),
            Ty::Bool => "логическое".into(),
            Ty::Num => "число".into(),
            Ty::List(inner) => format!("список {}", inner.name()),
            Ty::Dict => "словарь".into(),
            Ty::Record(name) => format!("запись {}", name),
            Ty::Nil => "nil".into(),
            Ty::Any => "любое".into(),
        }
    }
}

struct Infer {
    next: u32,
    subst: HashMap<u32, Ty>,
    /// имя функции → (типы параметров, тип результата)
    sigs: HashMap<String, (Vec<Ty>, Ty)>,
    /// имя записи → поля
    records: HashMap<String, Vec<String>>,
    /// имя функции → переменные, которые остались свободными после вывода тела.
    /// Их разрешено инстанцировать заново на каждом вызове (let-полиморфизм).
    generic: HashMap<String, Vec<u32>>,
    diags: Vec<Diag>,
    line: u32,
}

impl Infer {
    fn fresh(&mut self) -> Ty {
        let id = self.next;
        self.next += 1;
        Ty::Var(id)
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        let mut current = ty.clone();
        let mut steps = 0;
        while let Ty::Var(id) = current {
            match self.subst.get(&id) {
                Some(bound) => current = bound.clone(),
                None => break,
            }
            steps += 1;
            if steps > 100 {
                break; // защита от цикла; конфликт всё равно всплывёт
            }
        }
        current
    }

    /// Свободные переменные типа (после разрешения подстановок).
    fn free_vars(&self, ty: &Ty, out: &mut Vec<u32>) {
        match self.resolve(ty) {
            Ty::Var(id) => {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            Ty::List(inner) => self.free_vars(&inner, out),
            _ => {}
        }
    }

    /// Копия типа, где обобщаемые переменные заменены свежими.
    fn instantiate(&mut self, ty: &Ty, mapping: &mut HashMap<u32, Ty>) -> Ty {
        match self.resolve(ty) {
            Ty::Var(id) => {
                if self.generic.values().any(|vars| vars.contains(&id)) {
                    mapping.entry(id).or_insert_with(|| self.fresh()).clone()
                } else {
                    Ty::Var(id)
                }
            }
            Ty::List(inner) => {
                let inner = self.instantiate(&inner, mapping);
                Ty::List(Box::new(inner))
            }
            other => other,
        }
    }

    fn occurs(&self, id: u32, ty: &Ty) -> bool {
        match self.resolve(ty) {
            Ty::Var(other) => other == id,
            Ty::List(inner) => self.occurs(id, &inner),
            _ => false,
        }
    }

    fn unify(&mut self, left: &Ty, right: &Ty) -> Result<(), String> {
        let a = self.resolve(left);
        let b = self.resolve(right);
        match (&a, &b) {
            (Ty::Any, _) | (_, Ty::Any) => Ok(()),
            // `nil` — «нет значения»: опций в языке нет, поэтому он совместим с любым
            // типом (`cond b = 0 then nil else a / b` — нормальный код).
            (Ty::Nil, _) | (_, Ty::Nil) => Ok(()),
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            (Ty::Var(x), other) => {
                if self.occurs(*x, other) {
                    return Err("тип ссылается сам на себя".to_string());
                }
                self.subst.insert(*x, other.clone());
                Ok(())
            }
            (other, Ty::Var(y)) => {
                if self.occurs(*y, other) {
                    return Err("тип ссылается сам на себя".to_string());
                }
                self.subst.insert(*y, other.clone());
                Ok(())
            }
            (Ty::Num, Ty::Num) | (Ty::Num, Ty::Int) | (Ty::Int, Ty::Num) => Ok(()),
            (Ty::Num, Ty::Flt) | (Ty::Flt, Ty::Num) => Ok(()),
            (Ty::Int, Ty::Int) | (Ty::Flt, Ty::Flt) => Ok(()),
            (Ty::Str, Ty::Str) | (Ty::Bool, Ty::Bool) | (Ty::Dict, Ty::Dict) => Ok(()),
            (Ty::Nil, Ty::Nil) => Ok(()),
            (Ty::Record(a), Ty::Record(b)) if a == b => Ok(()),
            (Ty::Record(_), Ty::Dict) | (Ty::Dict, Ty::Record(_)) => Ok(()),
            (Ty::List(a), Ty::List(b)) => self.unify(a, b),
            _ => Err(format!("{} против {}", a.name(), b.name())),
        }
    }

    fn fail(&mut self, what: &str, detail: String) {
        self.diags.push(Diag {
            code: "E-TYPE",
            line: Some(self.line),
            msg: format!("{what}: {detail}"),
            hint: "вывод типов: унификация параметров и вызовов; неизвестное остаётся «любое»"
                .to_string(),
        });
    }

    fn unify_or_report(&mut self, what: &str, left: &Ty, right: &Ty) {
        if let Err(detail) = self.unify(left, right) {
            self.fail(what, detail);
        }
    }

    fn infer(&mut self, form: &Val, scope: &HashMap<String, Ty>) -> Ty {
        match form {
            Val::Int(_) => Ty::Int,
            Val::Flt(_) => Ty::Flt,
            Val::Str(_) => Ty::Str,
            Val::Bool(_) => Ty::Bool,
            Val::Nil => Ty::Nil,
            Val::Key(_) => Ty::Any,
            Val::Sym(name) => scope
                .get(&**name)
                .cloned()
                // имя без привязки может быть функцией: её тип — её сигнатура
                .or_else(|| self.sigs.get(&**name).map(|(_, result)| result.clone()))
                .unwrap_or(Ty::Any),
            Val::List(items) => {
                if items.is_empty() {
                    return Ty::List(Box::new(Ty::Any));
                }
                let Val::Sym(head) = &items[0] else {
                    return Ty::Any;
                };
                let name: &str = head;
                let args = &items[1..];
                match name {
                    "+" => {
                        let left = args
                            .first()
                            .map(|a| self.infer(a, scope))
                            .unwrap_or(Ty::Any);
                        let right = args.get(1).map(|a| self.infer(a, scope)).unwrap_or(Ty::Any);
                        let left = self.resolve(&left);
                        let right = self.resolve(&right);
                        if left == Ty::Str || right == Ty::Str {
                            self.unify_or_report("`+`", &Ty::Str, &left);
                            self.unify_or_report("`+`", &Ty::Str, &right);
                            return Ty::Str;
                        }
                        self.unify_or_report("`+`", &Ty::Num, &left);
                        self.unify_or_report("`+`", &Ty::Num, &right);
                        if left == Ty::Flt || right == Ty::Flt {
                            Ty::Flt
                        } else {
                            Ty::Int
                        }
                    }
                    "-" | "*" | "/" | "%" => {
                        for arg in args {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report(&format!("`{}`", name), &Ty::Num, &ty);
                        }
                        Ty::Int
                    }
                    "<" | "<=" | ">" | ">=" => {
                        let left = args
                            .first()
                            .map(|a| self.infer(a, scope))
                            .unwrap_or(Ty::Any);
                        let right = args.get(1).map(|a| self.infer(a, scope)).unwrap_or(Ty::Any);
                        self.unify_or_report(&format!("сравнение `{}`", name), &left, &right);
                        Ty::Bool
                    }
                    "=" => {
                        let left = args
                            .first()
                            .map(|a| self.infer(a, scope))
                            .unwrap_or(Ty::Any);
                        let right = args.get(1).map(|a| self.infer(a, scope)).unwrap_or(Ty::Any);
                        self.unify_or_report("сравнение `=`", &left, &right);
                        Ty::Bool
                    }
                    "if" => {
                        if let Some(cond) = args.first() {
                            let ty = self.infer(cond, scope);
                            self.unify_or_report("условие `if`", &Ty::Bool, &ty);
                        }
                        let a = args.get(1).map(|v| self.infer(v, scope)).unwrap_or(Ty::Any);
                        let b = args.get(2).map(|v| self.infer(v, scope)).unwrap_or(Ty::Any);
                        self.unify_or_report("ветви `if`", &a, &b);
                        a
                    }
                    "cond" => {
                        // пары «условие значение»: условия — логические,
                        // значения — один общий тип
                        let result = self.fresh();
                        let mut index = 0;
                        while index + 1 < args.len() {
                            let condition = self.infer(&args[index], scope);
                            self.unify_or_report("условие `cond`", &Ty::Bool, &condition);
                            let value = self.infer(&args[index + 1], scope);
                            self.unify_or_report("ветви `cond`", &result, &value);
                            index += 2;
                        }
                        if index < args.len() {
                            let tail = self.infer(&args[index], scope);
                            self.unify_or_report("ветви `cond`", &result, &tail);
                        }
                        result
                    }
                    "and" | "or" => {
                        for arg in args {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report(&format!("`{}`", name), &Ty::Bool, &ty);
                        }
                        Ty::Bool
                    }
                    "lambda" => Ty::Any,
                    "list" => {
                        let element = self.fresh();
                        for arg in args {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report("элементы списка", &element, &ty);
                        }
                        Ty::List(Box::new(element))
                    }
                    "dict" => Ty::Dict,
                    "len" => {
                        if let Some(arg) = args.first() {
                            let ty = self.infer(arg, scope);
                            let ok = match self.resolve(&ty) {
                                Ty::Str | Ty::Dict | Ty::List(_) | Ty::Any | Ty::Var(_) => true,
                                _ => false,
                            };
                            if !ok {
                                self.fail(
                                    "`len`",
                                    format!("{} не имеет длины", self.resolve(&ty).name()),
                                );
                            }
                        }
                        Ty::Int
                    }
                    "upper" | "lower" | "trim" => {
                        if let Some(arg) = args.first() {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report(&format!("`{}`", name), &Ty::Str, &ty);
                        }
                        Ty::Str
                    }
                    "split" => {
                        if let Some(arg) = args.first() {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report("`split`", &Ty::Str, &ty);
                        }
                        Ty::List(Box::new(Ty::Str))
                    }
                    "join" => Ty::Str,
                    "map" | "filter" | "reduce" | "fold" => {
                        let element = self.fresh();
                        // список — последний аргумент (значение последним)
                        for (index, arg) in args.iter().enumerate() {
                            let ty = self.infer(arg, scope);
                            if index + 1 == args.len() {
                                self.unify_or_report(
                                    &format!("`{}`", name),
                                    &Ty::List(Box::new(element.clone())),
                                    &ty,
                                );
                            }
                        }
                        // reduce/fold отдают элемент, map/filter — список
                        if name == "reduce" || name == "fold" {
                            Ty::Any
                        } else {
                            Ty::List(Box::new(Ty::Any))
                        }
                    }
                    "get" => {
                        // get(ключ словарь) — словарь последним
                        let dict = args.get(1).map(|a| self.infer(a, scope)).unwrap_or(Ty::Any);
                        self.unify_or_report("`get`", &Ty::Dict, &dict);
                        Ty::Any
                    }
                    "nth" => Ty::Any,
                    "abs" | "round" | "floor" | "ceil" => {
                        if let Some(arg) = args.first() {
                            let ty = self.infer(arg, scope);
                            self.unify_or_report(&format!("`{}`", name), &Ty::Num, &ty);
                        }
                        Ty::Int
                    }
                    _ => {
                        let inferred: Vec<Ty> = args.iter().map(|a| self.infer(a, scope)).collect();
                        // конструктор записи
                        if let Some(fields) = self.records.get(name).cloned() {
                            for (field, ty) in fields.iter().zip(inferred.iter()) {
                                let _ = field;
                                let _ = ty;
                            }
                            return Ty::Record(name.to_string());
                        }
                        // вызов функции из образа: сигнатура инстанцируется заново,
                        // поэтому полиморфная функция (`id(x) = x`) годится для
                        // разных типов, а `x + 1` остаётся числом
                        if let Some((params, result)) = self.sigs.get(name).cloned() {
                            let mut mapping: HashMap<u32, Ty> = HashMap::new();
                            let params: Vec<Ty> = params
                                .iter()
                                .map(|param| self.instantiate(param, &mut mapping))
                                .collect();
                            let result = self.instantiate(&result, &mut mapping);
                            for (param, arg) in params.iter().zip(inferred.iter()) {
                                let param = param.clone();
                                self.unify_or_report(&format!("аргумент `{}`", name), &param, arg);
                            }
                            return result;
                        }
                        // встроенная функция: сигнатура неизвестна — молчим
                        Ty::Any
                    }
                }
            }
            _ => Ty::Any,
        }
    }
}

/// Пройти программу и вернуть найденные несоответствия типов.
pub fn typecheck(program: &Program) -> Vec<Diag> {
    let mut infer = Infer {
        next: 0,
        subst: HashMap::new(),
        sigs: HashMap::new(),
        records: HashMap::new(),
        generic: HashMap::new(),
        diags: Vec::new(),
        line: 0,
    };

    // 0) объявления записей
    for item in &program.items {
        if let Item::Record { name, fields, .. } = item {
            infer.records.insert(
                name.to_string(),
                fields.iter().map(|f| f.to_string()).collect(),
            );
        }
    }

    // 1) сигнатуры: параметры — свежие переменные, результат — тоже
    for item in &program.items {
        if let Item::Clause(c) = item {
            let params: Vec<Ty> = (0..c.params.len()).map(|_| infer.fresh()).collect();
            let result = infer.fresh();
            infer.sigs.insert(c.name.to_string(), (params, result));
        }
    }

    // 2a) первый проход по телам — только чтобы разрешить переменные (диагностику
    //     не собираем: до обобщения часть «ошибок» — это ещё не связанные типы).
    infer_bodies(&mut infer, program, true);
    infer.diags.clear();

    // 2b) свободные переменные сигнатур становятся обобщаемыми (let-полиморфизм)
    for (name, (params, result)) in infer.sigs.clone() {
        let mut free = Vec::new();
        for param in &params {
            infer.free_vars(param, &mut free);
        }
        infer.free_vars(&result, &mut free);
        infer.generic.insert(name, free);
    }

    // 2c) второй проход — уже с инстанциацией сигнатур на вызовах
    infer_bodies(&mut infer, program, false);

    infer.diags
}

/// `clauses_only` — первый проход: только тела клауз, без вызовов верхнего
/// уровня, иначе сигнатура «загрязнится» типом первого же вызова и перестанет
/// быть обобщаемой.
fn infer_bodies(infer: &mut Infer, program: &Program, clauses_only: bool) {
    for item in &program.items {
        match item {
            Item::Clause(c) => {
                infer.line = c.line;
                let (params, result) = match infer.sigs.get(&*c.name) {
                    Some(sig) => sig.clone(),
                    None => continue,
                };
                let mut scope: HashMap<String, Ty> = HashMap::new();
                for (param, ty) in c.params.iter().zip(params.iter()) {
                    scope.insert(param.to_string(), ty.clone());
                }
                if let Some(guard) = &c.guard {
                    let ty = infer.infer(guard, &scope);
                    infer.unify_or_report("охрана `when`", &Ty::Bool, &ty);
                }
                let body = infer.infer(&c.body, &scope);
                infer.unify_or_report("тело клаузы", &result, &body);
            }
            Item::Binding { name, body, line } if !clauses_only => {
                infer.line = *line;
                let ty = infer.infer(body, &HashMap::new());
                if let Some((_, result)) = infer.sigs.get(&**name).cloned() {
                    infer.unify_or_report("привязка", &result, &ty);
                }
            }
            Item::Expr(e) if !clauses_only => {
                infer.line = 0;
                infer.infer(e, &HashMap::new());
            }
            Item::Binding { .. } | Item::Expr(_) => {} // пропущены первым проходом
            Item::Macro { .. } | Item::Record { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn messages(source: &str) -> Vec<String> {
        let program = parse(source).expect("разбор");
        typecheck(&program).into_iter().map(|d| d.msg).collect()
    }

    #[test]
    fn catches_a_parameter_used_with_two_types() {
        // параметр зафиксирован числом в теле, а вызов передаёт строку
        let found = messages("f(x) = x + 1.\nf(\"a\").");
        assert!(!found.is_empty(), "ожидалась ошибка, получили {:?}", found);
        assert!(
            found[0].contains("число против строка"),
            "сообщение: {:?}",
            found
        );
    }

    #[test]
    fn catches_a_mismatch_between_clause_branches() {
        let found = messages("g(n) = cond n > 0 then n else \"ноль\".");
        assert!(!found.is_empty(), "ожидалась ошибка, получили {:?}", found);
    }

    #[test]
    fn stays_silent_on_well_typed_programs() {
        let clean = "sq(x) = x * x.\neven?(x) = x % 2 = 0.\nnums = range(0 10).\ntotal = nums|filter(even?)|map(sq)|reduce(add 0).\nlabel(n) = format(\"sq={}\", n).";
        assert!(messages(clean).is_empty(), "ложные: {:?}", messages(clean));
    }

    #[test]
    fn polymorphic_functions_are_instantiated_per_call() {
        // id(x) = x работает и с числом, и со строкой — это let-полиморфизм
        let found = messages("id(x) = x.\na = id(1).\nb = id(\"s\").");
        assert!(
            found.is_empty(),
            "ложные на полиморфной функции: {:?}",
            found
        );
    }

    #[test]
    fn monomorphic_functions_still_report_a_bad_call() {
        let found = messages("f(x) = x + 1.\nf(\"a\").");
        assert!(!found.is_empty(), "ожидалась ошибка");
        assert!(found[0].contains("число против строка"), "{:?}", found);
    }

    #[test]
    fn nil_is_compatible_with_a_value() {
        // `cond b = 0 then nil else a / b` — идиома «нет значения»
        let found = messages("safe(a b) = cond b = 0 then nil else a / b.");
        assert!(found.is_empty(), "ложные на nil-ветке: {:?}", found);
    }

    #[test]
    fn records_are_named_types() {
        let found = messages("record Point(x y).\np = Point(1 2).\nq = p:x + 1.");
        assert!(found.is_empty(), "ложные на записи: {:?}", found);
    }
}
