//! Байткод-VM (M2b): быстрый путь для тел функций.
//!
//! Идея: тело клаузы компилируется в плоский список инструкций, если в нём нет
//! форм, которым нужен интерпретатор (лямбды, `try`, `exec`, `caps`, макросы).
//! Всё остальное считается деревом, как раньше, — VM никогда не меняет смысл
//! программы. Семантика операций не дублируется: `CallBuiltin` вызывает ту же
//! реализацию, что и интерпретатор, поэтому расхождения невозможны по построению,
//! а не «мы аккуратно переписали арифметику».

use crate::error::{ErrKind, Error};
use crate::eval::{apply, Vm};
use crate::value::{self, Val};

#[derive(Debug, Clone)]
pub enum Instr {
    /// Положить константу.
    Const(Val),
    /// Параметр по индексу кадра.
    Local(u16),
    /// Свободная переменная из окружения.
    Global(String),
    /// Вызов встроенной функции (индекс в таблице) с N аргументами.
    Builtin(usize, u16),
    /// Вызов функции из образа. `site` — номер места вызова в `Vm::call_ics`
    /// (монофонический inline-кеш, docs/PERF.md §3); `NO_SITE` — динамический
    /// головной символ (параметр), резолвится на каждый вызов без кеша.
    Call(String, u16, u32),
    /// Прыжок, если на вершине ложь (значение снимается).
    JumpIfFalse(usize),
    /// Короткое замыкание `and`: снять значение; ложно — вернуть его на стек
    /// (оно и есть результат) и прыгнуть. Истинно — просто продолжить.
    JumpIfFalseKeep(usize),
    /// Короткое замыкание `or`: снять значение; истинно — вернуть на стек
    /// (результат) и прыгнуть. Ложно — продолжить.
    JumpIfTrueKeep(usize),
    Jump(usize),
    /// Снять значение с вершины.
    Pop,
    // ——— суперинструкции горячего пути (PERF §6.3): бинаритметика над двумя
    // операндами одной инструкцией — минус два диспетча и split_off ———
    /// `builtin[op](local, imm)` — локаль первым операндом (`n - 1`, `x % 2`).
    LocalImm(u16, usize, Val),
    /// `builtin[op](imm, local)` — константа первым операндом (`2 * x`).
    ImmLocal(usize, Val, u16),
    /// `builtin[op](args[a], args[b])` — две локали (`a * b`, `a > b`).
    LocalLocal(u16, u16, usize),
    /// Снять результат предыдущей инструкции, применить
    /// `builtin[op](popped, args[local])` (`sum(n - 1) + n`, `g(x) * y`).
    /// Первый операнд вычисляется предыдущей инструкцией как раньше.
    PopLocal(usize, u16),
    /// Построить список из N значений.
    MakeList(u16),
    Return,
}

/// Почему клауза не компилируется — нужно только для диагностики и тестов.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported(pub String);

/// Динамический головной символ (параметр) — вызов без inline-кеша.
pub const NO_SITE: u32 = u32::MAX;

/// Слить `X op Y` (третья инструкция — `Builtin(op, 2)`) в одну суперинструкцию,
/// если второй операнд — `Local`/`Const`. Семантика не дублируется: любая
/// суперинструкция зовёт ту же реализацию `call_builtin`, что и `Builtin`.
fn try_fuse(code: &mut Vec<Instr>, op: usize) -> bool {
    enum Pat {
        LocalConst(u16, Val),
        ConstLocal(Val, u16),
        LocalLocal(u16, u16),
        OtherLocal(u16),
        No,
    }
    let n = code.len();
    let pat = match (n.checked_sub(2).and_then(|i| code.get(i)), code.last()) {
        (Some(Instr::Local(a)), Some(Instr::Const(v))) => Pat::LocalConst(*a, v.clone()),
        (Some(Instr::Const(v)), Some(Instr::Local(a))) => Pat::ConstLocal(v.clone(), *a),
        (Some(Instr::Local(a)), Some(Instr::Local(b))) => Pat::LocalLocal(*a, *b),
        (Some(_), Some(Instr::Local(b))) => Pat::OtherLocal(*b),
        _ => Pat::No,
    };
    match pat {
        Pat::LocalConst(a, imm) => {
            code.truncate(n - 2);
            code.push(Instr::LocalImm(a, op, imm));
            true
        }
        Pat::ConstLocal(imm, a) => {
            code.truncate(n - 2);
            code.push(Instr::ImmLocal(op, imm, a));
            true
        }
        Pat::LocalLocal(a, b) => {
            code.truncate(n - 2);
            code.push(Instr::LocalLocal(a, b, op));
            true
        }
        // Первый операнд вычисляет предыдущая инструкция — её не трогаем,
        // снимаем её результат со стека во время исполнения.
        Pat::OtherLocal(b) => {
            code.truncate(n - 1);
            code.push(Instr::PopLocal(op, b));
            true
        }
        Pat::No => false,
    }
}

/// Скомпилировать тело клаузы. `Err` — форма требует интерпретатора.
///
/// `vm` нужен только для выделения номеров мест вызовов (inline-кеш,
/// `Vm::call_ics`); на смысл кода он не влияет.
pub fn compile(
    body: &Val,
    params: &[String],
    macros: &[String],
    vm: &mut crate::eval::Vm,
) -> Result<Vec<Instr>, Unsupported> {
    let mut code = Vec::new();
    emit(body, params, macros, vm, &mut code)?;
    code.push(Instr::Return);
    Ok(code)
}

fn emit(
    form: &Val,
    params: &[String],
    macros: &[String],
    vm: &mut crate::eval::Vm,
    code: &mut Vec<Instr>,
) -> Result<(), Unsupported> {
    match form {
        Val::Int(_) | Val::Flt(_) | Val::Str(_) | Val::Bool(_) | Val::Nil => {
            code.push(Instr::Const(form.clone()));
            Ok(())
        }
        Val::Sym(name) => {
            if vm.variant_ctor(name).is_some() {
                return Err(Unsupported(format!("вариант `{name}`")));
            }
            if let Some(index) = params.iter().position(|p| p == &**name) {
                code.push(Instr::Local(index as u16));
                Ok(())
            } else {
                code.push(Instr::Global(name.to_string()));
                Ok(())
            }
        }
        Val::List(items) => {
            if items.is_empty() {
                code.push(Instr::MakeList(0));
                return Ok(());
            }
            let Val::Sym(head) = &items[0] else {
                return Err(Unsupported("вызов не по имени".to_string()));
            };
            let name: &str = head;
            let args = &items[1..];
            match name {
                "if" => {
                    if args.len() != 3 {
                        return Err(Unsupported("if с неверным числом веток".to_string()));
                    }
                    emit(&args[0], params, macros, vm, code)?;
                    let jump_false = code.len();
                    code.push(Instr::JumpIfFalse(0));
                    emit(&args[1], params, macros, vm, code)?;
                    let jump_end = code.len();
                    code.push(Instr::Jump(0));
                    let else_at = code.len();
                    emit(&args[2], params, macros, vm, code)?;
                    let end_at = code.len();
                    code[jump_false] = Instr::JumpIfFalse(else_at);
                    code[jump_end] = Instr::Jump(end_at);
                    Ok(())
                }
                "cond" => {
                    // пары «условие значение» плюс необязательный хвост-else
                    let mut index = 0;
                    let mut jumps_to_end: Vec<usize> = Vec::new();
                    while index + 1 < args.len() {
                        emit(&args[index], params, macros, vm, code)?;
                        let jump_false = code.len();
                        code.push(Instr::JumpIfFalse(0));
                        emit(&args[index + 1], params, macros, vm, code)?;
                        jumps_to_end.push(code.len());
                        code.push(Instr::Jump(0));
                        code[jump_false] = Instr::JumpIfFalse(code.len());
                        index += 2;
                    }
                    if index < args.len() {
                        emit(&args[index], params, macros, vm, code)?;
                    } else {
                        code.push(Instr::Const(Val::Nil));
                    }
                    let end_at = code.len();
                    for position in jumps_to_end {
                        code[position] = Instr::Jump(end_at);
                    }
                    Ok(())
                }
                "and" | "or" => {
                    // Короткое замыкание с СОХРАНЕНИЕМ значения: дерево возвращает
                    // сам falsy-операнд (`and`) / первый истинный (`or`), поэтому
                    // прыжок обязан вернуть снятое значение на стек (JumpIf*Keep).
                    // `and` проверяет все операнды, кроме последнего (значение
                    // последнего — результат); `or` — все, плюс хвост `false`,
                    // если ни один не истинен.
                    let mut jumps: Vec<usize> = Vec::new();
                    for (position, arg) in args.iter().enumerate() {
                        emit(arg, params, macros, vm, code)?;
                        let short_circuit = position + 1 < args.len() || name == "or";
                        if short_circuit {
                            let at = code.len();
                            code.push(if name == "and" {
                                Instr::JumpIfFalseKeep(0)
                            } else {
                                Instr::JumpIfTrueKeep(0)
                            });
                            jumps.push(at);
                        }
                    }
                    if name == "or" || args.is_empty() {
                        // or: ни один операнд не истинен → `false`;
                        // and без операндов → `true`. Как в дереве.
                        code.push(Instr::Const(Val::Bool(name == "and")));
                    }
                    let end_at = code.len();
                    for position in jumps {
                        code[position] = if name == "and" {
                            Instr::JumpIfFalseKeep(end_at)
                        } else {
                            Instr::JumpIfTrueKeep(end_at)
                        };
                    }
                    Ok(())
                }
                "list" => {
                    for arg in args {
                        emit(arg, params, macros, vm, code)?;
                    }
                    code.push(Instr::MakeList(args.len() as u16));
                    Ok(())
                }
                _ => {
                    for arg in args {
                        emit(arg, params, macros, vm, code)?;
                    }
                    // Макрос раскрывается по ФОРМАМ — байткод этого не умеет.
                    if macros.iter().any(|m| m == name) {
                        return Err(Unsupported(format!("вызов макроса `{name}`")));
                    }
                    if vm.variant_ctor(name).is_some() {
                        return Err(Unsupported(format!("конструктор варианта `{name}`")));
                    }
                    match crate::eval::builtin_index(name) {
                        Some(index) => {
                            // Суперинструкция: два операнда уже лежат стеком,
                            // сверху — второй; слить три инструкции в одну.
                            if args.len() == 2 && try_fuse(code, index) {
                                return Ok(());
                            }
                            code.push(Instr::Builtin(index, args.len() as u16));
                            Ok(())
                        }
                        None => {
                            if is_interpreter_only(name) {
                                return Err(Unsupported(format!(
                                    "форма `{name}` — только в интерпретаторе"
                                )));
                            }
                            // Головной символ-параметр резолвится заново на каждый
                            // вызов (значение меняется) — без inline-кеша.
                            let site = if params.iter().any(|p| p.as_str() == name) {
                                NO_SITE
                            } else {
                                crate::eval::alloc_call_site(vm)
                            };
                            code.push(Instr::Call(name.to_string(), args.len() as u16, site));
                            Ok(())
                        }
                    }
                }
            }
        }
        other => Err(Unsupported(format!(
            "значение {:?} не компилируется",
            other
        ))),
    }
}

/// Формы, которым нужен интерпретатор: эффекты, лямбды, макросы, данные.
fn is_interpreter_only(name: &str) -> bool {
    matches!(
        name,
        "lambda" | "caps" | "dbg" | "try" | "quote" | "quasiquote" | "unquote" | "case"
    )
}

/// Монофонический inline-кеш места вызова (PERF §3): попадание — одно
/// сравнение эпохи, без хеша строки и прохода по цепочке окружения.
/// Перезапись имени в образе поднимает эпоху загрузки, кеш сам
/// пере-резолвится (hot reload безопасен по построению). Код с номерами мест
/// может пережить создавшую его VM (fresh VM поверх живого образа): чужой или
/// пустой стол мест — это просто вызов без кеша, не паника.
fn call_target(vm: &mut Vm, site: u32, name: &str, env: &value::Env) -> Option<Val> {
    if site != NO_SITE {
        let hit = vm.call_ics.get(&site).and_then(|ic| {
            if ic.epoch == vm.def_epoch {
                ic.target.clone()
            } else {
                None
            }
        });
        if hit.is_some() {
            return hit;
        }
        let resolved = value::lookup(env, name);
        if let Some(ic) = vm.call_ics.get_mut(&site) {
            ic.epoch = vm.def_epoch;
            ic.target = resolved.clone();
        } else if vm.call_ics.len() < crate::eval::IC_CAP {
            vm.call_ics.insert(
                site,
                crate::eval::CallIC {
                    epoch: vm.def_epoch,
                    target: resolved.clone(),
                },
            );
        }
        return resolved;
    }
    value::lookup(env, name)
}

/// Конструктор записи по имени (`Point(1 2)`): словарь с полями по порядку.
/// `None` — имя не является записью, вызов продолжает резолв в builtins.
fn record_ctor(vm: &mut Vm, name: &str, call_args: Vec<Val>) -> Result<Option<Val>, Error> {
    let Some(index) = vm.records.iter().position(|(r, _)| r == name) else {
        return Ok(None);
    };
    let fields = vm.records[index].1.clone();
    if fields.len() != call_args.len() {
        return Err(Error::new(
            ErrKind::Arity,
            format!(
                "record `{}` expects {} field(s), got {}",
                name,
                fields.len(),
                call_args.len()
            ),
        )
        .hint("record Point(x y). → Point(1 2)"));
    }
    let pairs: Vec<(Val, Val)> = fields
        .iter()
        .zip(call_args.iter())
        .map(|(field, value)| (Val::key(field), value.clone()))
        .collect();
    let map = Val::Map(std::rc::Rc::new(pairs));
    vm.charge_value(&map)?;
    Ok(Some(map))
}

/// Значение параметра по индексу кадра.
fn local_value(args: &[Val], index: u16) -> Result<Val, Error> {
    args.get(index as usize)
        .cloned()
        .ok_or_else(|| Error::new(ErrKind::Unbound, format!("кадр: нет параметра #{}", index)))
}

/// Исполнить скомпилированный код. Параметры уже привязаны вызывающей стороной.
pub fn run(vm: &mut Vm, code: &[Instr], args: &[Val], env: &value::Env) -> Result<Val, Error> {
    let mut stack: Vec<Val> = Vec::with_capacity(8);
    let mut ip = 0usize;
    while ip < code.len() {
        vm.tick()?;
        match &code[ip] {
            Instr::Const(value) => stack.push(value.clone()),
            Instr::Local(index) => stack.push(local_value(args, *index)?),
            // ——— суперинструкции: та же реализация `call_builtin`, что у
            // `Builtin`, поэтому расхождений по построению быть не может ———
            Instr::LocalImm(local, op, imm) => {
                let a = local_value(args, *local)?;
                let r = crate::eval::call_builtin_pair(vm, *op, a, imm.clone(), env)?;
                stack.push(r);
            }
            Instr::ImmLocal(op, imm, local) => {
                let b = local_value(args, *local)?;
                let r = crate::eval::call_builtin_pair(vm, *op, imm.clone(), b, env)?;
                stack.push(r);
            }
            Instr::LocalLocal(a, b, op) => {
                let va = local_value(args, *a)?;
                let vb = local_value(args, *b)?;
                let r = crate::eval::call_builtin_pair(vm, *op, va, vb, env)?;
                stack.push(r);
            }
            Instr::PopLocal(op, local) => {
                let first = stack.pop().unwrap_or(Val::Nil);
                let second = local_value(args, *local)?;
                let r = crate::eval::call_builtin_pair(vm, *op, first, second, env)?;
                stack.push(r);
            }
            Instr::Global(name) => match value::lookup(env, name) {
                Some(value) => stack.push(value),
                None => match crate::eval::builtin_index(name) {
                    // Как в интерпретаторе: имя без привязки может быть встроенной
                    // функцией, переданной как значение (`reduce(add 0 xs)`).
                    Some(index) => stack.push(Val::Builtin(index)),
                    None => {
                        return Err(Error::new(
                            ErrKind::Unbound,
                            format!("unbound name `{}`", name),
                        )
                        .hint(format!("define it first: {} = ... .", name)))
                    }
                },
            },
            Instr::Builtin(index, argc) => {
                let argc = *argc as usize;
                let at = stack.len() - argc;
                let call_args: Vec<Val> = stack.split_off(at);
                let result = crate::eval::call_builtin_public(vm, *index, call_args, env)?;
                stack.push(result);
            }
            Instr::Call(name, argc, site) => {
                let argc = *argc as usize;
                let at = stack.len() - argc;
                let call_args: Vec<Val> = stack.split_off(at);
                // Порядок как в интерпретаторе: окружение (с inline-кешем места),
                // конструктор записи, встроенная функция. Иначе VM и дерево
                // разойдутся на записях.
                match call_target(vm, *site, name, env) {
                    Some(callee) => {
                        let result = apply(vm, callee, call_args, env)?;
                        stack.push(result);
                    }
                    None => match record_ctor(vm, name, call_args)? {
                        Some(map) => stack.push(map),
                        None => match crate::eval::builtin_index(name) {
                            Some(index) => stack.push(Val::Builtin(index)),
                            None => {
                                return Err(Error::new(
                                    ErrKind::Unbound,
                                    format!("unbound name `{}`", name),
                                )
                                .hint(format!("define it first: {} = ... .", name)))
                            }
                        },
                    },
                }
            }
            Instr::JumpIfFalse(target) => {
                let value = stack.pop().unwrap_or(Val::Nil);
                if !value.truthy() {
                    ip = *target;
                    continue;
                }
            }
            // ——— короткое замыкание and/or: falsy/истинный операнд и есть
            // результат, поэтому он возвращается на стек перед прыжком
            // (семантика дерева) ———
            Instr::JumpIfFalseKeep(target) => {
                let value = stack.pop().unwrap_or(Val::Nil);
                if !value.truthy() {
                    stack.push(value);
                    ip = *target;
                    continue;
                }
            }
            Instr::JumpIfTrueKeep(target) => {
                let value = stack.pop().unwrap_or(Val::Nil);
                if value.truthy() {
                    stack.push(value);
                    ip = *target;
                    continue;
                }
            }
            Instr::Jump(target) => {
                ip = *target;
                continue;
            }
            Instr::Pop => {
                stack.pop();
            }
            Instr::MakeList(count) => {
                let count = *count as usize;
                vm.charge((count as u64) * std::mem::size_of::<Val>() as u64)?;
                let at = stack.len() - count;
                let items = stack.split_off(at);
                stack.push(Val::list(items));
            }
            Instr::Return => {
                return Ok(stack.pop().unwrap_or(Val::Nil));
            }
        }
        ip += 1;
    }
    Ok(stack.pop().unwrap_or(Val::Nil))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn arithmetic_compiles_to_flat_code() {
        let form = crate::parse::parse("f(a b) = a * b + 1.").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let p = params(&["a", "b"]);
        let mut vm = crate::eval::Vm::new();
        let code = compile(&clause.body, &p, &[], &mut vm).expect("компиляция");
        // `a * b` слит в суперинструкцию (операнды берутся из кадра —
        // инструкция Local исчезает), `+ 1` остаётся обычным вызовом
        assert!(
            matches!(code[0], Instr::LocalLocal(0, 1, _)),
            "code: {:?}",
            code
        );
        assert!(code.iter().any(|i| matches!(i, Instr::Builtin(_, 2))));
        assert!(matches!(code.last(), Some(Instr::Return)));
    }

    #[test]
    fn two_operand_builtins_fuse_with_local_and_imm_operands() {
        let form = crate::parse::parse("f(n) = n - 1.").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let mut vm = crate::eval::Vm::new();
        let code = compile(&clause.body, &params(&["n"]), &[], &mut vm).expect("компиляция");
        assert!(
            matches!(
                code.as_slice(),
                [Instr::LocalImm(0, _, Val::Int(1)), Instr::Return]
            ),
            "ожидалось Local + LocalImm(n - 1), получено {:?}",
            code
        );
    }

    #[test]
    fn call_result_as_first_operand_fuses_into_poplocal() {
        // `g(n) + n`: результат вызова — первый операнд, локаль — второй
        let form = crate::parse::parse("f(n) = g(n) + n.").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let mut vm = crate::eval::Vm::new();
        let code = compile(&clause.body, &params(&["n"]), &[], &mut vm).expect("компиляция");
        assert!(matches!(code[1], Instr::Call(_, 1, _)), "code: {:?}", code);
        assert!(matches!(code[2], Instr::PopLocal(_, 0)), "code: {:?}", code);
    }

    #[test]
    fn call_site_with_parameter_head_has_no_inline_cache() {
        let form = crate::parse::parse("f(g) = g(1).").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let mut vm = crate::eval::Vm::new();
        let code = compile(&clause.body, &params(&["g"]), &[], &mut vm).expect("компиляция");
        assert!(
            matches!(code[1], Instr::Call(_, 1, NO_SITE)),
            "code: {:?}",
            code
        );
    }

    #[test]
    fn lambdas_and_effects_are_not_compiled() {
        let p = params(&["x"]);
        let mut vm = crate::eval::Vm::new();
        let lambda = Val::list(vec![
            Val::sym("lambda"),
            Val::list(vec![Val::sym("y")]),
            Val::sym("y"),
        ]);
        assert!(compile(&lambda, &p, &[], &mut vm).is_err());

        let quoted = Val::list(vec![Val::sym("quote"), Val::list(vec![Val::sym("x")])]);
        let compiled = compile(&quoted, &p, &[], &mut vm);
        assert!(
            compiled.is_err(),
            "ожидалась ошибка, получили {:?}",
            compiled
        );
    }

    #[test]
    fn cond_compiles_with_lazy_branches() {
        let form = crate::parse::parse("f(n) = cond n > 0 then 1 else 2.").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let mut vm = crate::eval::Vm::new();
        let code = compile(&clause.body, &params(&["n"]), &[], &mut vm).expect("компиляция");
        assert!(code.iter().any(|i| matches!(i, Instr::JumpIfFalse(_))));
    }
}
