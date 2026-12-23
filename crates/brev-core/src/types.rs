//! Типы: тонкий фасад над `crate::infer` (W3).
//!
//! Второй, локальный проход `typecheck_local` удалён: сигнатуры встроенных
//! теперь живут в единой таблице `builtins::BUILTINS` (`Sig`), а строгая линза
//! по умолчанию — в `infer::typecheck`. Здесь остаётся публичный API для CLI,
//! LSP и сервера.

use crate::check::Diag;
use crate::parse::Program;

/// Строгая линза по умолчанию: `E-TYPE` + предупреждения `E-DYN` о дырах.
pub fn typecheck(program: &Program) -> Vec<Diag> {
    crate::infer::typecheck(program)
}

/// Relaxed-линза: только `E-TYPE`, без `E-DYN`.
pub fn typecheck_relaxed(program: &Program) -> Vec<Diag> {
    crate::infer::typecheck_relaxed(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn errors(source: &str) -> Vec<String> {
        let program = parse(source).expect("разбор");
        typecheck_relaxed(&program)
            .into_iter()
            .filter(|d| d.code == "E-TYPE")
            .map(|d| d.msg)
            .collect()
    }

    #[test]
    fn catches_obvious_mismatches() {
        let found =
            errors("a = \"текст\" + 5.\nb = upper(42).\nc = len(3).\nd = filter(1 list(1 2)).");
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
