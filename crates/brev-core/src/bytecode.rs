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
    /// Вызов функции из образа.
    Call(String, u16),
    /// Прыжок, если на вершине ложь (значение снимается).
    JumpIfFalse(usize),
    Jump(usize),
    /// Снять значение с вершины.
    Pop,
    /// Построить список из N значений.
    MakeList(u16),
    Return,
}

/// Почему клауза не компилируется — нужно только для диагностики и тестов.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsupported(pub String);

/// Скомпилировать тело клаузы. `Err` — форма требует интерпретатора.
pub fn compile(
    body: &Val,
    params: &[String],
    macros: &[String],
) -> Result<Vec<Instr>, Unsupported> {
    let mut code = Vec::new();
    emit(body, params, macros, &mut code)?;
    code.push(Instr::Return);
    Ok(code)
}

fn emit(
    form: &Val,
    params: &[String],
    macros: &[String],
    code: &mut Vec<Instr>,
) -> Result<(), Unsupported> {
    match form {
        Val::Int(_) | Val::Flt(_) | Val::Str(_) | Val::Bool(_) | Val::Nil => {
            code.push(Instr::Const(form.clone()));
            Ok(())
        }
        Val::Sym(name) => {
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
                    emit(&args[0], params, macros, code)?;
                    let jump_false = code.len();
                    code.push(Instr::JumpIfFalse(0));
                    emit(&args[1], params, macros, code)?;
                    let jump_end = code.len();
                    code.push(Instr::Jump(0));
                    let else_at = code.len();
                    emit(&args[2], params, macros, code)?;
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
                        emit(&args[index], params, macros, code)?;
                        let jump_false = code.len();
                        code.push(Instr::JumpIfFalse(0));
                        emit(&args[index + 1], params, macros, code)?;
                        jumps_to_end.push(code.len());
                        code.push(Instr::Jump(0));
                        code[jump_false] = Instr::JumpIfFalse(code.len());
                        index += 2;
                    }
                    if index < args.len() {
                        emit(&args[index], params, macros, code)?;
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
                    // короткое замыкание прыжками, как в интерпретаторе
                    let mut jumps: Vec<usize> = Vec::new();
                    for (position, arg) in args.iter().enumerate() {
                        emit(arg, params, macros, code)?;
                        if position + 1 < args.len() {
                            let at = code.len();
                            code.push(if name == "and" {
                                Instr::JumpIfFalse(0)
                            } else {
                                Instr::Jump(0)
                            });
                            if name == "and" {
                                // and: ложь заканчивает вычисление
                                jumps.push(at);
                            } else {
                                // or: истина заканчивает вычисление
                                let skip = code.len();
                                code.push(Instr::JumpIfFalse(code.len() + 2));
                                code[at] = Instr::Jump(code.len() + 1);
                                code[skip] = Instr::JumpIfFalse(code.len() + 1);
                                jumps.push(skip);
                            }
                        }
                    }
                    let end_at = code.len();
                    for position in jumps {
                        match &code[position] {
                            Instr::JumpIfFalse(target) if *target == 0 => {
                                code[position] = Instr::JumpIfFalse(end_at)
                            }
                            Instr::Jump(target) if *target == 0 => code[position] = Instr::Jump(end_at),
                            _ => {}
                        }
                    }
                    Ok(())
                }
                "list" => {
                    for arg in args {
                        emit(arg, params, macros, code)?;
                    }
                    code.push(Instr::MakeList(args.len() as u16));
                    Ok(())
                }
                _ => {
                    for arg in args {
                        emit(arg, params, macros, code)?;
                    }
                    // Макрос раскрывается по ФОРМАМ — байткод этого не умеет.
                    if macros.iter().any(|m| m == name) {
                        return Err(Unsupported(format!("вызов макроса `{name}`")));
                    }
                    match crate::builtins::index_of(name) {
                        Some(index) => {
                            code.push(Instr::Builtin(index, args.len() as u16));
                            Ok(())
                        }
                        None => {
                            if is_interpreter_only(name) {
                                return Err(Unsupported(format!("форма `{name}` — только в интерпретаторе")));
                            }
                            code.push(Instr::Call(name.to_string(), args.len() as u16));
                            Ok(())
                        }
                    }
                }
            }
        }
        other => Err(Unsupported(format!("значение {:?} не компилируется", other))),
    }
}

/// Формы, которым нужен интерпретатор: эффекты, лямбды, макросы, данные.
fn is_interpreter_only(name: &str) -> bool {
    matches!(
        name,
        "lambda" | "caps" | "dbg" | "try" | "quote" | "quasiquote" | "unquote"
    )
}

/// Исполнить скомпилированный код. Параметры уже привязаны вызывающей стороной.
pub fn run(vm: &mut Vm, code: &[Instr], args: &[Val], env: &value::Env) -> Result<Val, Error> {
    let mut stack: Vec<Val> = Vec::with_capacity(8);
    let mut ip = 0usize;
    while ip < code.len() {
        vm.tick()?;
        match &code[ip] {
            Instr::Const(value) => stack.push(value.clone()),
            Instr::Local(index) => match args.get(*index as usize) {
                Some(value) => stack.push(value.clone()),
                None => {
                    return Err(Error::new(
                        ErrKind::Unbound,
                        format!("кадр: нет параметра #{}", index),
                    ))
                }
            },
            Instr::Global(name) => match value::lookup(env, name) {
                Some(value) => stack.push(value),
                None => match crate::builtins::index_of(name) {
                    // Как в интерпретаторе: имя без привязки может быть встроенной
                    // функцией, переданной как значение (`reduce(add 0 xs)`).
                    Some(index) => stack.push(Val::Builtin(index)),
                    None => {
                        return Err(
                            Error::new(ErrKind::Unbound, format!("unbound name `{}`", name))
                                .hint(format!("define it first: {} = ... .", name)),
                        )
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
            Instr::Call(name, argc) => {
                let argc = *argc as usize;
                let at = stack.len() - argc;
                let call_args: Vec<Val> = stack.split_off(at);
                // Порядок как в интерпретаторе: окружение, конструктор записи,
                // встроенная функция. Иначе VM и дерево разойдутся на записях.
                let callee = match value::lookup(env, name) {
                    Some(value) => Some(value),
                    None => match vm.records.iter().position(|(r, _)| r == name) {
                        Some(index) => {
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
                            stack.push(Val::Map(std::rc::Rc::new(pairs)));
                            None
                        }
                        None => match crate::builtins::index_of(name) {
                            Some(index) => Some(Val::Builtin(index)),
                            None => {
                                return Err(Error::new(
                                    ErrKind::Unbound,
                                    format!("unbound name `{}`", name),
                                )
                                .hint(format!("define it first: {} = ... .", name)))
                            }
                        },
                    },
                };
                if let Some(callee) = callee {
                    let result = apply(vm, callee, call_args, env)?;
                    stack.push(result);
                }
            }
            Instr::JumpIfFalse(target) => {
                let value = stack.pop().unwrap_or(Val::Nil);
                if !value.truthy() {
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
        let code = compile(&clause.body, &p, &[]).expect("компиляция");
        assert!(matches!(code[0], Instr::Local(0)));
        assert!(code.iter().any(|i| matches!(i, Instr::Builtin(_, 2))));
        assert!(matches!(code.last(), Some(Instr::Return)));
    }

    #[test]
    fn lambdas_and_effects_are_not_compiled() {
        let p = params(&["x"]);
        let lambda = Val::list(vec![
            Val::sym("lambda"),
            Val::list(vec![Val::sym("y")]),
            Val::sym("y"),
        ]);
        assert!(compile(&lambda, &p, &[]).is_err());

        let quoted = Val::list(vec![Val::sym("quote"), Val::list(vec![Val::sym("x")])]);
        let compiled = compile(&quoted, &p, &[]);
        assert!(compiled.is_err(), "ожидалась ошибка, получили {:?}", compiled);
    }

    #[test]
    fn cond_compiles_with_lazy_branches() {
        let form = crate::parse::parse("f(n) = cond n > 0 then 1 else 2.").expect("разбор");
        let crate::parse::Item::Clause(clause) = &form.items[0] else {
            panic!("ожидалась клауза")
        };
        let code = compile(&clause.body, &params(&["n"]), &[]).expect("компиляция");
        assert!(code.iter().any(|i| matches!(i, Instr::JumpIfFalse(_))));
    }
}
