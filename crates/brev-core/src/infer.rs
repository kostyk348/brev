//! Вывод типов (W3): унификация с переменными, структурные записи с row-var,
//! варианты + `case`, строгая линза по умолчанию.
//!
//! Один проход вывода (двухпроходная схема: сигнатуры → тела → обобщение →
//! повторная проверка с инстанциацией), поверх него — линза `strict`:
//! `Ty::Dyn(DynSrc)` помечает дыры источником, `strict=true` добавляет
//! предупреждения `E-DYN` о несвязанных дырах (метрика долга в `check --json`),
//! `strict=false` (relaxed) даёт ровно те же ошибки `E-TYPE`, но молчит про
//! дыры. `p :any` в голове клаузы — эскейп-хатч на уровне клаузы.

use std::collections::{HashMap, HashSet};

use crate::builtins::{self, Sig};
use crate::check::Diag;
use crate::parse::{Item, Pat, Program};
use crate::value::Val;

/// Источник динамической дыры (W3 §1.2). Тип остаётся «дырой», но агент
/// видит, откуда она пришла, и hint говорит, что с ней делать.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DynSrc {
    Json,
    Env,
    Exec,
    Lambda,
    Unknown,
}

impl DynSrc {
    pub fn key(self) -> &'static str {
        match self {
            DynSrc::Json => "json",
            DynSrc::Env => "env",
            DynSrc::Exec => "exec",
            DynSrc::Lambda => "lambda",
            DynSrc::Unknown => "unknown",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            DynSrc::Json => {
                "результат `json_parse` не сужен: проверь поля через `get` или приведи к типу"
            }
            DynSrc::Env => {
                "значение окружения (`env`/`args`) динамическое: сузь тип или добавь `:any`"
            }
            DynSrc::Exec => {
                "результат `exec` — динамический словарь: проверь поля или добавь `:any`"
            }
            DynSrc::Lambda => "тип функции не выводится: сузь через вызов или добавь `:any`",
            DynSrc::Unknown => "тип не выводится: уточни вызов или добавь `:any` к параметру",
        }
    }
}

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
    /// Структурная запись: упорядоченные поля + хвостовая row-переменная
    /// (`None` — закрытая запись, `Some(Var)` — открытый хвост; row-var — это
    /// обычный `Var`, но с kind `Row`).
    Rec(Vec<(String, Ty)>, Option<Box<Ty>>),
    /// Конструктор варианта: имя конструктора + (необязательный) тип поля.
    Variant(String, Option<Box<Ty>>),
    /// Тип суммы (значение-вариант любой из конструкции этой суммы).
    Sum(String),
    /// Объединение альтернатив: `len` принимает список/словарь/строку.
    Union(Vec<Ty>),
    /// Функциональный тип: лямбды, ссылки на функции и HOF-аргументы.
    Fun(Vec<Ty>, Box<Ty>),
    Nil,
    /// Типизированная дыра; источник известен в месте появления.
    Dyn(DynSrc),
}

impl Ty {
    pub fn name(&self) -> String {
        match self {
            Ty::Var(_) => "любой".to_string(),
            Ty::Int => "число".into(),
            Ty::Flt => "дробное".into(),
            Ty::Str => "строка".into(),
            Ty::Bool => "логическое".into(),
            Ty::Num => "число".into(),
            Ty::List(inner) => format!("список {}", inner.name()),
            Ty::Dict => "словарь".into(),
            Ty::Rec(fields, _) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(name, ty)| format!("{}: {}", name, ty.name()))
                    .collect();
                format!("запись {{{}}}", parts.join(" "))
            }
            Ty::Variant(name, _) => format!("вариант `{}`", name),
            Ty::Sum(name) => format!("сумма {}", name),
            Ty::Union(alts) => alts
                .iter()
                .map(|t| t.name())
                .collect::<Vec<_>>()
                .join(" | "),
            Ty::Fun(params, result) => format!(
                "функция ({}) → {}",
                params
                    .iter()
                    .map(|p| p.name())
                    .collect::<Vec<_>>()
                    .join(", "),
                result.name()
            ),
            Ty::Nil => "nil".into(),
            Ty::Dyn(src) => format!("любое ({})", src.key()),
        }
    }

    fn is_concrete(&self) -> bool {
        !matches!(self, Ty::Var(_) | Ty::Dyn(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VarKind {
    Type,
    Row,
}

struct Infer {
    next: u32,
    subst: HashMap<u32, Ty>,
    kinds: HashMap<u32, VarKind>,
    /// имя функции → (типы параметров, тип результата)
    sigs: HashMap<String, (Vec<Ty>, Ty)>,
    /// имя функции → переменные, обобщаемые на вызове
    generic: HashMap<String, Vec<u32>>,
    /// имя записи → поля (схема)
    records: HashMap<String, Vec<String>>,
    /// имя суммы → конструкторы (имя, арность)
    variants: HashMap<String, Vec<(String, usize)>>,
    /// конструктор → (сумма, арность)
    ctor_info: HashMap<String, (String, usize)>,
    /// имена клауз с эскейп-хатчем `p :any`
    relaxed_names: HashSet<String>,
    /// типы top-level привязок (в порядке вычисления)
    values: HashMap<String, Ty>,
    diags: Vec<Diag>,
    line: u32,
    /// true во время тела relaxed-клаузы: ошибки не печатаем
    relaxed: bool,
    /// true в первом проходе: диагностику всё равно сбросим
    silent: bool,
    /// строгая линза: добавлять ли E-DYN
    strict: bool,
}

pub const QVAR_BASE: u32 = 1_000_000;

impl Infer {
    fn fresh_kind(&mut self, kind: VarKind) -> Ty {
        let id = self.next;
        self.next += 1;
        self.kinds.insert(id, kind);
        Ty::Var(id)
    }

    fn fresh(&mut self) -> Ty {
        self.fresh_kind(VarKind::Type)
    }

    fn fresh_row(&mut self) -> Ty {
        self.fresh_kind(VarKind::Row)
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
            if steps > 200 {
                break;
            }
        }
        current
    }

    /// Свободные переменные типа (после разрешения подстановок). Ветки для
    /// `Rec` (поля + хвост), `Variant`/`Union`/`Fun` — row-var обходится как
    /// обычная `Var` с kind Row (W3 §2.1).
    fn free_vars(&self, ty: &Ty, out: &mut Vec<u32>) {
        match self.resolve(ty) {
            Ty::Var(id) => {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            Ty::List(inner) => self.free_vars(&inner, out),
            Ty::Rec(fields, tail) => {
                for (_, field) in &fields {
                    self.free_vars(field, out);
                }
                if let Some(tail) = &tail {
                    self.free_vars(tail, out);
                }
            }
            Ty::Variant(_, Some(payload)) => self.free_vars(&payload, out),
            Ty::Union(alts) => {
                for alt in &alts {
                    self.free_vars(alt, out);
                }
            }
            Ty::Fun(params, result) => {
                for param in &params {
                    self.free_vars(param, out);
                }
                self.free_vars(&result, out);
            }
            _ => {}
        }
    }

    /// Копия типа, где перечисленные в `qvars` переменные заменены свежими.
    fn instantiate(&mut self, ty: &Ty, qvars: &[u32], mapping: &mut HashMap<u32, Ty>) -> Ty {
        match self.resolve(ty) {
            Ty::Var(id) => {
                let key = if id >= QVAR_BASE { id - QVAR_BASE } else { id };
                if id < QVAR_BASE && self.kinds.get(&id) == Some(&VarKind::Row) {
                    // row-var сигнатуры не обобщается как типовой параметр
                    Ty::Var(id)
                } else if qvars.contains(&key) {
                    mapping.entry(key).or_insert_with(|| self.fresh()).clone()
                } else {
                    Ty::Var(id)
                }
            }
            Ty::List(inner) => {
                let inner = self.instantiate(&inner, qvars, mapping);
                Ty::List(Box::new(inner))
            }
            Ty::Rec(fields, tail) => {
                let fields = fields
                    .iter()
                    .map(|(name, ty)| (name.clone(), self.instantiate(ty, qvars, mapping)))
                    .collect();
                let tail = tail.map(|t| Box::new(self.instantiate(&t, qvars, mapping)));
                Ty::Rec(fields, tail)
            }
            Ty::Variant(name, payload) => {
                let payload = payload.map(|p| Box::new(self.instantiate(&p, qvars, mapping)));
                Ty::Variant(name, payload)
            }
            Ty::Union(alts) => Ty::Union(
                alts.iter()
                    .map(|a| self.instantiate(a, qvars, mapping))
                    .collect(),
            ),
            Ty::Fun(params, result) => {
                let params = params
                    .iter()
                    .map(|p| self.instantiate(p, qvars, mapping))
                    .collect();
                let result = Box::new(self.instantiate(&result, qvars, mapping));
                Ty::Fun(params, result)
            }
            other => other,
        }
    }

    fn occurs(&self, id: u32, ty: &Ty) -> bool {
        match self.resolve(ty) {
            Ty::Var(other) => other == id,
            Ty::List(inner) => self.occurs(id, &inner),
            Ty::Rec(fields, tail) => {
                fields.iter().any(|(_, ty)| self.occurs(id, ty))
                    || tail.as_ref().map(|t| self.occurs(id, t)).unwrap_or(false)
            }
            Ty::Variant(_, Some(payload)) => self.occurs(id, &payload),
            Ty::Union(alts) => alts.iter().any(|a| self.occurs(id, a)),
            Ty::Fun(params, result) => {
                params.iter().any(|p| self.occurs(id, p)) || self.occurs(id, &result)
            }
            _ => false,
        }
    }

    fn bind_var(&mut self, id: u32, ty: Ty) -> Result<(), String> {
        if self.occurs(id, &ty) {
            return Err("тип ссылается сам на себя".to_string());
        }
        self.subst.insert(id, ty);
        Ok(())
    }

    /// Расплющить запись: поля из хвостовых `Rec`, пока хвост не станет
    /// `Var` (открытый) или `None` (закрытый).
    fn flatten_rec(
        &self,
        fields: &[(String, Ty)],
        tail: &Option<Box<Ty>>,
    ) -> (Vec<(String, Ty)>, Option<Box<Ty>>) {
        let mut out: Vec<(String, Ty)> = Vec::new();
        for (name, ty) in fields {
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), ty.clone()));
            }
        }
        let mut tail = tail.clone();
        let mut guard = 0;
        while let Some(t) = tail.clone() {
            let resolved = self.resolve(&t);
            match resolved {
                Ty::Rec(more, next_tail) => {
                    for (name, ty) in more {
                        if !out.iter().any(|(n, _)| n == &name) {
                            out.push((name, ty));
                        }
                    }
                    tail = next_tail;
                }
                _ => break,
            }
            guard += 1;
            if guard > 200 {
                tail = None;
                break;
            }
        }
        (out, tail)
    }

    fn unify(&mut self, left: &Ty, right: &Ty) -> Result<(), String> {
        let a = self.resolve(left);
        let b = self.resolve(right);
        // Дыра совместима с любым типом (динамический проём), но если дыра
        // встретилась с переменной — фиксируем переменную как дыру.
        if matches!(a, Ty::Dyn(_)) || matches!(b, Ty::Dyn(_)) {
            if let Ty::Var(x) = a {
                let _ = self.bind_var(x, b.clone());
            }
            if let Ty::Var(y) = b {
                let _ = self.bind_var(y, a.clone());
            }
            return Ok(());
        }
        // `nil` — «нет значения»: совместим с любым типом.
        if matches!(a, Ty::Nil) || matches!(b, Ty::Nil) {
            return Ok(());
        }
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            (Ty::Var(x), other) => self.bind_var(*x, other.clone()),
            (other, Ty::Var(y)) => self.bind_var(*y, other.clone()),
            (Ty::Num, Ty::Num)
            | (Ty::Num, Ty::Int)
            | (Ty::Int, Ty::Num)
            | (Ty::Num, Ty::Flt)
            | (Ty::Flt, Ty::Num)
            | (Ty::Int, Ty::Int)
            | (Ty::Flt, Ty::Flt) => Ok(()),
            (Ty::Str, Ty::Str) | (Ty::Bool, Ty::Bool) | (Ty::Dict, Ty::Dict) => Ok(()),
            // Узкий белый список проёмов (W3 §1.1): список ↔ строка.
            (Ty::Str, Ty::List(_)) | (Ty::List(_), Ty::Str) => Ok(()),
            // словарь ↔ запись.
            (Ty::Dict, Ty::Rec(_, _)) | (Ty::Rec(_, _), Ty::Dict) => Ok(()),
            (Ty::List(x), Ty::List(y)) => self.unify(x, y),
            (Ty::Rec(af, at), Ty::Rec(bf, bt)) => self.unify_rec(af, at, bf, bt),
            (Ty::Variant(n, p), Ty::Variant(m, q)) => {
                if n != m {
                    return Err(format!("{} против {}", a.name(), b.name()));
                }
                match (p, q) {
                    (None, None) => Ok(()),
                    (Some(x), Some(y)) => self.unify(x, y),
                    _ => Err(format!("{} против {}", a.name(), b.name())),
                }
            }
            (Ty::Variant(n, _), Ty::Sum(s)) | (Ty::Sum(s), Ty::Variant(n, _)) => {
                match self.ctor_info.get(n) {
                    Some((sum, _)) if sum == s => Ok(()),
                    _ => Err(format!("{} против {}", a.name(), b.name())),
                }
            }
            (Ty::Sum(x), Ty::Sum(y)) => {
                if x == y {
                    Ok(())
                } else {
                    Err(format!("{} против {}", a.name(), b.name()))
                }
            }
            (Ty::Union(alts), other) | (other, Ty::Union(alts)) => self.unify_union(alts, other),
            (Ty::Fun(p1, r1), Ty::Fun(p2, r2)) => {
                if p1.len() != p2.len() {
                    return Err(format!("{} против {}", a.name(), b.name()));
                }
                for (x, y) in p1.iter().zip(p2.iter()) {
                    self.unify(x, y)?;
                }
                self.unify(r1, r2)
            }
            _ => Err(format!("{} против {}", a.name(), b.name())),
        }
    }

    fn unify_union(&mut self, alts: &[Ty], other: &Ty) -> Result<(), String> {
        let backup = self.subst.clone();
        let display = Ty::Union(alts.to_vec()).name();
        let other_resolved = self.resolve(other);
        for alt in alts {
            if self.unify(alt, &other_resolved).is_ok() {
                return Ok(());
            }
            self.subst = backup.clone();
        }
        Err(format!("{} против {}", display, other_resolved.name()))
    }

    fn unify_rec(
        &mut self,
        af: &[(String, Ty)],
        at: &Option<Box<Ty>>,
        bf: &[(String, Ty)],
        bt: &Option<Box<Ty>>,
    ) -> Result<(), String> {
        let (af, at) = self.flatten_rec(af, at);
        let (bf, bt) = self.flatten_rec(bf, bt);
        for (name, ty) in &af {
            if let Some((_, bty)) = bf.iter().find(|(n, _)| n == name) {
                self.unify(ty, bty)?;
            }
        }
        let extra_a: Vec<(String, Ty)> = af
            .iter()
            .filter(|(n, _)| !bf.iter().any(|(m, _)| m == n))
            .cloned()
            .collect();
        let extra_b: Vec<(String, Ty)> = bf
            .iter()
            .filter(|(n, _)| !af.iter().any(|(m, _)| m == n))
            .cloned()
            .collect();
        match (at.is_some(), bt.is_some()) {
            (false, false) => {
                if let Some((name, _)) = extra_a.first().or(extra_b.first()) {
                    return Err(format!("в записи нет поля `{}`", name));
                }
                Ok(())
            }
            (true, false) => {
                if let Some((name, _)) = extra_a.first() {
                    return Err(format!("в записи нет поля `{}`", name));
                }
                let tail = at.unwrap();
                if extra_b.is_empty() {
                    self.unify(&tail, &Ty::Rec(Vec::new(), None))
                } else {
                    self.unify(&tail, &Ty::Rec(extra_b, None))
                }
            }
            (false, true) => {
                if let Some((name, _)) = extra_b.first() {
                    return Err(format!("в записи нет поля `{}`", name));
                }
                let tail = bt.unwrap();
                if extra_a.is_empty() {
                    self.unify(&tail, &Ty::Rec(Vec::new(), None))
                } else {
                    self.unify(&tail, &Ty::Rec(extra_a, None))
                }
            }
            (true, true) => {
                let ta = at.unwrap();
                let tb = bt.unwrap();
                if extra_a.is_empty() && extra_b.is_empty() {
                    self.unify(&ta, &tb)
                } else {
                    let rho = self.fresh_row();
                    self.unify(&ta, &Ty::Rec(extra_b, Some(Box::new(rho.clone()))))?;
                    self.unify(&tb, &Ty::Rec(extra_a, Some(Box::new(rho))))
                }
            }
        }
    }

    /// Совместимость без мутации подстановки — для выбора перегрузки по
    /// левому аргументу.
    fn compatible(&self, ty: &Ty, with: &Ty) -> bool {
        let a = self.resolve(ty);
        let b = self.resolve(with);
        match (&a, &b) {
            (Ty::Dyn(_), _) | (_, Ty::Dyn(_)) => true,
            (Ty::Var(_), _) | (_, Ty::Var(_)) => true,
            (Ty::Nil, _) | (_, Ty::Nil) => true,
            (Ty::Num, Ty::Int) | (Ty::Num, Ty::Flt) | (Ty::Int, Ty::Num) | (Ty::Flt, Ty::Num) => {
                true
            }
            (Ty::Union(alts), _) => alts.iter().any(|alt| self.compatible(alt, &b)),
            (_, Ty::Union(alts)) => alts.iter().any(|alt| self.compatible(&a, alt)),
            (Ty::List(x), Ty::List(y)) => self.compatible(x, y),
            (Ty::Rec(_, _), Ty::Dict) | (Ty::Dict, Ty::Rec(_, _)) => true,
            (Ty::Str, Ty::List(_)) | (Ty::List(_), Ty::Str) => true,
            _ => a == b,
        }
    }

    fn fail(&mut self, what: &str, detail: String) {
        if self.relaxed || self.silent {
            return;
        }
        self.diags.push(Diag {
            code: "E-TYPE",
            line: Some(self.line),
            msg: format!("{what}: {detail}"),
            hint: "вывод типов: унификация параметров и вызовов; неизвестное — `:any` на клаузе"
                .to_string(),
        });
    }

    fn unify_or_report(&mut self, what: &str, left: &Ty, right: &Ty) {
        if let Err(detail) = self.unify(left, right) {
            self.fail(what, detail);
        }
    }

    fn diag(&mut self, code: &'static str, msg: String, hint: String) {
        if self.relaxed || self.silent {
            return;
        }
        self.diags.push(Diag {
            code,
            line: Some(self.line),
            msg,
            hint,
        });
    }

    // ------------------------------------------------------------- inference

    fn infer(&mut self, form: &Val, scope: &HashMap<String, Ty>) -> Ty {
        match form {
            Val::Int(_) => Ty::Int,
            Val::Flt(_) => Ty::Flt,
            Val::Str(_) => Ty::Str,
            Val::Bool(_) => Ty::Bool,
            Val::Nil => Ty::Nil,
            Val::Key(_) => Ty::Dyn(DynSrc::Unknown),
            Val::Sym(name) => self.infer_sym(name, scope),
            Val::List(items) => {
                if items.is_empty() {
                    return Ty::List(Box::new(Ty::Dyn(DynSrc::Unknown)));
                }
                let Val::Sym(head) = &items[0] else {
                    return Ty::Dyn(DynSrc::Unknown);
                };
                self.infer_call(head, &items[1..], scope)
            }
            _ => Ty::Dyn(DynSrc::Unknown),
        }
    }

    fn infer_sym(&mut self, name: &str, scope: &HashMap<String, Ty>) -> Ty {
        if let Some(ty) = scope.get(name) {
            return ty.clone();
        }
        if let Some(ty) = self.values.get(name) {
            return ty.clone();
        }
        if let Some((params, result)) = self.sigs.get(name).cloned() {
            let g = self.generic.get(name).cloned().unwrap_or_default();
            let mut mapping = HashMap::new();
            let params: Vec<Ty> = params
                .iter()
                .map(|p| self.instantiate(p, &g, &mut mapping))
                .collect();
            let result = self.instantiate(&result, &g, &mut mapping);
            return Ty::Fun(params, Box::new(result));
        }
        if let Some((_, arity)) = self.ctor_info.get(name).cloned() {
            if arity == 0 {
                return Ty::Variant(name.to_string(), None);
            }
            return Ty::Dyn(DynSrc::Lambda);
        }
        if let Some(def) = builtins::def(name) {
            return self.builtin_fun(&def.signature());
        }
        Ty::Dyn(DynSrc::Unknown)
    }

    /// Тип встроенной функции как значения (`reduce(add 0 xs)`).
    fn builtin_fun(&mut self, sig: &Sig) -> Ty {
        let mut mapping = HashMap::new();
        if let Some(ov) = sig.overloads.first() {
            let params = ov
                .params
                .iter()
                .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                .collect();
            let result = self.instantiate(&ov.result, &sig.qvars, &mut mapping);
            return Ty::Fun(params, Box::new(result));
        }
        if !sig.params.is_empty() {
            let params = sig
                .params
                .iter()
                .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                .collect();
            let result = self.instantiate(&sig.result, &sig.qvars, &mut mapping);
            return Ty::Fun(params, Box::new(result));
        }
        Ty::Dyn(DynSrc::Lambda)
    }

    fn infer_call(&mut self, name: &str, args: &[Val], scope: &HashMap<String, Ty>) -> Ty {
        match name {
            "if" => {
                if let Some(cond) = args.first() {
                    let ty = self.infer(cond, scope);
                    self.unify_or_report("условие `if`", &Ty::Bool, &ty);
                }
                let a = args.get(1).map(|v| self.infer(v, scope)).unwrap_or(Ty::Nil);
                let b = args.get(2).map(|v| self.infer(v, scope)).unwrap_or(Ty::Nil);
                self.unify_or_report("ветви `if`", &a, &b);
                if matches!(self.resolve(&a), Ty::Nil) {
                    b
                } else {
                    a
                }
            }
            "cond" => {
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
                } else if args.is_empty() {
                    return Ty::Nil;
                }
                result
            }
            "and" | "or" => {
                let result = self.fresh();
                for (i, arg) in args.iter().enumerate() {
                    let ty = self.infer(arg, scope);
                    if i + 1 == args.len() {
                        self.unify_or_report(&format!("`{}`", name), &result, &ty);
                    }
                }
                if args.len() == 1 {
                    return self.infer(&args[0], scope);
                }
                if args.is_empty() {
                    return Ty::Bool;
                }
                result
            }
            "lambda" => self.infer_lambda(args, scope),
            "case" => self.infer_case(args, scope),
            "quote" | "quasiquote" => Ty::Dyn(DynSrc::Unknown),
            "caps" => Ty::Nil,
            "dbg" => args
                .first()
                .map(|a| self.infer(a, scope))
                .unwrap_or(Ty::Nil),
            // `get(:field obj)` — проекция поля записи: тип поля из структурной записи
            "get" if args.len() == 2 && matches!(args[0], Val::Key(_)) => {
                let Val::Key(field) = &args[0] else {
                    unreachable!()
                };
                let obj = self.infer(&args[1], scope);
                let field_ty = self.fresh();
                let tail = self.fresh_row();
                let rec = Ty::Rec(
                    vec![(field.to_string(), field_ty.clone())],
                    Some(Box::new(tail)),
                );
                self.unify_or_report(&format!("поле `:{}`", field), &rec, &obj);
                field_ty
            }
            _ => {
                let inferred: Vec<Ty> = args.iter().map(|a| self.infer(a, scope)).collect();
                // конструктор записи
                if let Some(fields) = self.records.get(name).cloned() {
                    let mut pairs = Vec::with_capacity(fields.len());
                    for (i, field) in fields.iter().enumerate() {
                        let ty = self.fresh();
                        if let Some(arg) = inferred.get(i) {
                            self.unify_or_report(
                                &format!("поле `{}` записи {}", field, name),
                                &ty,
                                arg,
                            );
                        }
                        pairs.push((field.clone(), ty));
                    }
                    return Ty::Rec(pairs, None);
                }
                // конструктор варианта
                if let Some((sum, arity)) = self.ctor_info.get(name).cloned() {
                    if inferred.len() != arity {
                        self.diag(
                            "E-ARITY",
                            format!(
                                "конструктор `{}` суммы {} ждёт {} аргумент(ов), получил {}",
                                name,
                                sum,
                                arity,
                                inferred.len()
                            ),
                            format!("variant {}: {}(...) — один аргумент на поле", sum, name),
                        );
                    }
                    if arity == 1 {
                        let payload = self.fresh();
                        if let Some(arg) = inferred.first() {
                            self.unify_or_report(&format!("конструктор `{}`", name), &payload, arg);
                        }
                        return Ty::Variant(name.to_string(), Some(Box::new(payload)));
                    }
                    if arity == 0 {
                        return Ty::Variant(name.to_string(), None);
                    }
                    return Ty::Variant(name.to_string(), Some(Box::new(Ty::Dyn(DynSrc::Unknown))));
                }
                // вызов функции из образа
                if let Some((params, result)) = self.sigs.get(name).cloned() {
                    let g = self.generic.get(name).cloned().unwrap_or_default();
                    let mut mapping = HashMap::new();
                    let params: Vec<Ty> = params
                        .iter()
                        .map(|p| self.instantiate(p, &g, &mut mapping))
                        .collect();
                    let result = self.instantiate(&result, &g, &mut mapping);
                    if params.len() != inferred.len() {
                        self.diag(
                            "E-ARITY",
                            format!(
                                "`{}` ждёт {} аргумент(ов), получил {}",
                                name,
                                params.len(),
                                inferred.len()
                            ),
                            "проверь число аргументов в вызове".to_string(),
                        );
                    }
                    for (i, (param, arg)) in params.iter().zip(inferred.iter()).enumerate() {
                        self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), param, arg);
                    }
                    return result;
                }
                // встроенная функция — сигнатура из единой таблицы BUILTINS
                if let Some(def) = builtins::def(name) {
                    let sig = def.signature();
                    return self.infer_builtin(name, &sig, &inferred);
                }
                Ty::Dyn(DynSrc::Unknown)
            }
        }
    }

    fn infer_lambda(&mut self, args: &[Val], scope: &HashMap<String, Ty>) -> Ty {
        let Some(params_form) = args.first() else {
            return Ty::Dyn(DynSrc::Lambda);
        };
        let params_list = params_form.as_list().unwrap_or(&[]);
        let mut child = scope.clone();
        let mut param_tys = Vec::new();
        for p in params_list {
            if let Val::Sym(name) = p {
                let ty = self.fresh();
                child.insert(name.to_string(), ty.clone());
                param_tys.push(ty);
            }
        }
        let result = args
            .get(1)
            .map(|body| self.infer(body, &child))
            .unwrap_or(Ty::Nil);
        Ty::Fun(param_tys, Box::new(result))
    }

    fn infer_builtin(&mut self, name: &str, sig: &Sig, arg_tys: &[Ty]) -> Ty {
        if !sig.overloads.is_empty() {
            return self.infer_overload(name, sig, arg_tys);
        }
        let mut mapping = HashMap::new();
        let params: Vec<Ty> = sig
            .params
            .iter()
            .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
            .collect();
        let result = self.instantiate(&sig.result, &sig.qvars, &mut mapping);
        for (i, param) in params.iter().enumerate() {
            if let Some(arg) = arg_tys.get(i) {
                self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), param, arg);
            }
        }
        if let Some(rest) = &sig.variadic {
            let rest = self.instantiate(rest, &sig.qvars, &mut mapping);
            for (i, arg) in arg_tys.iter().enumerate().skip(params.len()) {
                self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), &rest, arg);
            }
        }
        result
    }

    fn infer_overload(&mut self, name: &str, sig: &Sig, arg_tys: &[Ty]) -> Ty {
        let left = arg_tys.first().cloned().unwrap_or(Ty::Dyn(DynSrc::Unknown));
        let left_r = self.resolve(&left);
        let right_str = arg_tys
            .get(1)
            .map(|t| matches!(self.resolve(t), Ty::Str))
            .unwrap_or(false);
        let rel = matches!(
            name,
            "+" | "-"
                | "*"
                | "/"
                | "%"
                | "add"
                | "sub"
                | "mul"
                | "div"
                | "mod"
                | "<"
                | ">"
                | "<="
                | ">="
                | "lt"
                | "gt"
                | "le"
                | "ge"
                | "eq"
        );
        // Неразрешимый левый аргумент у операторов: строка справа → строковая
        // ветка, иначе числовая (для `+` — свежая переменная, связанная с Num).
        if rel && !left_r.is_concrete() {
            if right_str {
                if let Some(ov) = sig
                    .overloads
                    .iter()
                    .find(|ov| matches!(ov.params.first().map(|p| self.resolve(p)), Some(Ty::Str)))
                {
                    let mut mapping = HashMap::new();
                    let params: Vec<Ty> = ov
                        .params
                        .iter()
                        .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                        .collect();
                    let result = self.instantiate(&ov.result, &sig.qvars, &mut mapping);
                    for (i, (p, a)) in params.iter().zip(arg_tys.iter()).enumerate() {
                        self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), p, a);
                    }
                    return result;
                }
            }
            let ov = &sig.overloads[0];
            let mut mapping = HashMap::new();
            let params: Vec<Ty> = ov
                .params
                .iter()
                .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                .collect();
            let result = self.instantiate(&ov.result, &sig.qvars, &mut mapping);
            if params.len() == 1 && arg_tys.len() >= 2 {
                // бинарная форма унарного `-`: оба числовые
                self.unify_or_report(&format!("аргумент `{}`", name), &params[0], &arg_tys[0]);
                self.unify_or_report(&format!("аргумент `{}`", name), &params[0], &arg_tys[1]);
            } else {
                for (i, (p, a)) in params.iter().zip(arg_tys.iter()).enumerate() {
                    self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), p, a);
                }
            }
            return result;
        }
        // Левый аргумент известен — выбираем ветку, совместимую с ним.
        if left_r.is_concrete() {
            if let Some(ov) = sig.overloads.iter().find(|ov| {
                ov.params
                    .first()
                    .map(|p| self.compatible(&left_r, p))
                    .unwrap_or(false)
            }) {
                let mut mapping = HashMap::new();
                let params: Vec<Ty> = ov
                    .params
                    .iter()
                    .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                    .collect();
                let result = self.instantiate(&ov.result, &sig.qvars, &mut mapping);
                for (i, (p, a)) in params.iter().zip(arg_tys.iter()).enumerate() {
                    self.unify_or_report(&format!("аргумент {} `{}`", i + 1, name), p, a);
                }
                return result;
            }
        }
        // Контейнерные перегрузки с неизвестным левым (rev/slice/repeat):
        // объединение параметров/результатов сохраняет гибкость.
        let mut mapping = HashMap::new();
        let mut first_alts = Vec::new();
        let mut results = Vec::new();
        let mut rest_alts: Vec<Vec<Ty>> = Vec::new();
        for ov in &sig.overloads {
            let params: Vec<Ty> = ov
                .params
                .iter()
                .map(|p| self.instantiate(p, &sig.qvars, &mut mapping))
                .collect();
            let result = self.instantiate(&ov.result, &sig.qvars, &mut mapping);
            if let Some(first) = params.first() {
                first_alts.push(first.clone());
            }
            if params.len() > 1 {
                if rest_alts.is_empty() {
                    rest_alts = vec![Vec::new(); params.len() - 1];
                }
                for (i, p) in params.iter().skip(1).enumerate() {
                    rest_alts[i].push(p.clone());
                }
            }
            results.push(result);
        }
        if let Some(first) = arg_tys.first() {
            if !first_alts.is_empty() {
                let union = Ty::Union(first_alts);
                self.unify_or_report(&format!("аргумент 1 `{}`", name), &union, first);
            }
        }
        for (i, alts) in rest_alts.iter().enumerate() {
            if let Some(arg) = arg_tys.get(i + 1) {
                let union = Ty::Union(alts.clone());
                self.unify_or_report(&format!("аргумент {} `{}`", i + 2, name), &union, arg);
            }
        }
        Ty::Union(results)
    }

    // ------------------------------------------------------------ patterns

    fn type_pat(&mut self, pat: &Pat, expected: &Ty, scope: &mut HashMap<String, Ty>) {
        match pat {
            Pat::Wild => {}
            Pat::Var(name) => {
                if let Some((_, arity)) = self.ctor_info.get(&**name).cloned() {
                    if arity == 0 {
                        let v = Ty::Variant(name.to_string(), None);
                        self.unify_or_report("шаблон", expected, &v);
                        return;
                    }
                }
                if let Some(prev) = scope.get(&**name).cloned() {
                    self.unify_or_report("повтор имени в шаблоне", &prev, expected);
                } else {
                    scope.insert(name.to_string(), expected.clone());
                }
            }
            Pat::Lit(v) => {
                let lit_ty = match v {
                    Val::Int(_) => Ty::Int,
                    Val::Flt(_) => Ty::Flt,
                    Val::Str(_) => Ty::Str,
                    Val::Bool(_) => Ty::Bool,
                    Val::Nil => Ty::Nil,
                    _ => Ty::Dyn(DynSrc::Unknown),
                };
                self.unify_or_report("литерал в шаблоне", expected, &lit_ty);
            }
            Pat::List(items, tail) => {
                let elem = self.fresh();
                let list_ty = Ty::List(Box::new(elem.clone()));
                self.unify_or_report("шаблон списка", expected, &list_ty);
                for item in items {
                    self.type_pat(item, &elem, scope);
                }
                if let Some(tail) = tail {
                    self.type_pat(tail, &list_ty, scope);
                }
            }
            Pat::Map(fields) => {
                let mut pairs = Vec::new();
                let mut types = Vec::new();
                for field in fields {
                    let ty = self.fresh();
                    types.push((field.to_string(), ty.clone()));
                    pairs.push((field.to_string(), ty));
                }
                let tail = self.fresh_row();
                let rec = Ty::Rec(types, Some(Box::new(tail)));
                self.unify_or_report("шаблон словаря", expected, &rec);
                for (field, ty) in pairs {
                    scope.insert(field, ty);
                }
            }
            Pat::Or(branches) => {
                for branch in branches {
                    let mut inner = scope.clone();
                    self.type_pat(branch, expected, &mut inner);
                    for (k, v) in inner {
                        scope.entry(k).or_insert(v);
                    }
                }
            }
            Pat::Ctor(name, args) => match self.ctor_info.get(&**name).cloned() {
                Some((sum, arity)) => {
                    if arity != args.len() {
                        self.diag(
                            "E-PAT",
                            format!(
                                "конструктор `{}` суммы {} ждёт {} аргумент(ов), получил {}",
                                name,
                                sum,
                                arity,
                                args.len()
                            ),
                            format!(
                                "пиши `{}(x)` для одного поля или `{}` для нулевого",
                                name, name
                            ),
                        );
                    }
                    let expected_sum = Ty::Sum(sum.clone());
                    self.unify_or_report(&format!("шаблон `{}`", name), expected, &expected_sum);
                    for arg in args {
                        let field_ty = self.fresh();
                        self.type_pat(arg, &field_ty, scope);
                    }
                }
                None => {
                    self.diag(
                        "E-PAT",
                        format!("неизвестный конструктор `{}`", name),
                        "объяви вариант: `variant Sum(ctor(x) none).`".to_string(),
                    );
                }
            },
        }
    }

    fn type_case_pat(
        &mut self,
        pat: &Val,
        scope: &mut HashMap<String, Ty>,
        sum: &mut Option<String>,
        covered: &mut Vec<String>,
        wild: &mut bool,
    ) {
        match pat {
            Val::Sym(name) if &**name == "_" => {
                *wild = true;
            }
            Val::Sym(name) => {
                if let Some((ctor_sum, arity)) = self.ctor_info.get(&**name).cloned() {
                    if arity != 0 {
                        self.diag(
                            "E-PAT",
                            format!(
                                "конструктор `{}` суммы {} ждёт {} аргумент(ов)",
                                name, ctor_sum, arity
                            ),
                            format!("пиши `{}(x)`", name),
                        );
                    }
                    if let Some(prev) = sum.as_ref() {
                        if prev != &ctor_sum {
                            self.diag(
                                "E-PAT",
                                format!(
                                    "конструктор `{}` из суммы {}, а ожидается {}",
                                    name, ctor_sum, prev
                                ),
                                "все ветки `case` должны принадлежать одной сумме".to_string(),
                            );
                        }
                    } else {
                        *sum = Some(ctor_sum.clone());
                    }
                    if !covered.contains(&name.to_string()) {
                        covered.push(name.to_string());
                    }
                } else {
                    *wild = true;
                    if !scope.contains_key(&**name) {
                        scope.insert(name.to_string(), self.fresh());
                    }
                }
            }
            Val::List(items) if !items.is_empty() => {
                if let Val::Sym(name) = &items[0] {
                    let args = &items[1..];
                    match self.ctor_info.get(&**name).cloned() {
                        Some((ctor_sum, arity)) => {
                            if arity != args.len() {
                                self.diag(
                                    "E-PAT",
                                    format!(
                                        "конструктор `{}` ждёт {} аргумент(ов), получил {}",
                                        name,
                                        arity,
                                        args.len()
                                    ),
                                    format!("`{}(x)` — один аргумент на поле", name),
                                );
                            }
                            if let Some(prev) = sum.as_ref() {
                                if prev != &ctor_sum {
                                    self.diag(
                                        "E-PAT",
                                        format!(
                                            "конструктор `{}` из суммы {}, а ожидается {}",
                                            name, ctor_sum, prev
                                        ),
                                        "все ветки `case` должны принадлежать одной сумме"
                                            .to_string(),
                                    );
                                }
                            } else {
                                *sum = Some(ctor_sum.clone());
                            }
                            if !covered.contains(&name.to_string()) {
                                covered.push(name.to_string());
                            }
                            for arg in args {
                                match arg {
                                    Val::Sym(var) if &**var != "_" => {
                                        if !self.ctor_info.contains_key(&**var)
                                            && !scope.contains_key(&**var)
                                        {
                                            scope.insert(var.to_string(), self.fresh());
                                        }
                                    }
                                    Val::List(_) => {
                                        self.type_case_pat(arg, scope, sum, covered, wild);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None => {
                            self.diag(
                                "E-PAT",
                                format!("неизвестный конструктор `{}`", name),
                                "объяви вариант: `variant Sum(ctor(x) none).`".to_string(),
                            );
                            for arg in args {
                                if let Val::Sym(var) = arg {
                                    if &**var != "_" && !scope.contains_key(&**var) {
                                        scope.insert(var.to_string(), self.fresh());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn infer_case(&mut self, args: &[Val], scope: &HashMap<String, Ty>) -> Ty {
        let Some(scrutinee) = args.first() else {
            return Ty::Dyn(DynSrc::Unknown);
        };
        let scrut_ty = self.infer(scrutinee, scope);
        let result = self.fresh();
        let mut sum: Option<String> = None;
        let mut covered: Vec<String> = Vec::new();
        let mut wild = false;
        for branch in &args[1..] {
            let Val::List(items) = branch else {
                continue;
            };
            let Some(Val::Sym(kind)) = items.first() else {
                continue;
            };
            if &**kind == "else" {
                if let Some(body) = items.get(1) {
                    let ty = self.infer(body, scope);
                    self.unify_or_report("ветви `case`", &result, &ty);
                }
                wild = true;
                continue;
            }
            if &**kind != "when" || items.len() < 3 {
                continue;
            }
            let pat = &items[1];
            let body = &items[2];
            let mut branch_scope = scope.clone();
            self.type_case_pat(pat, &mut branch_scope, &mut sum, &mut covered, &mut wild);
            let ty = self.infer(body, &branch_scope);
            self.unify_or_report("ветви `case`", &result, &ty);
        }
        if let Some(sum_name) = &sum {
            let sum_ty = Ty::Sum(sum_name.clone());
            self.unify_or_report("`case`", &scrut_ty, &sum_ty);
            if !wild {
                let declared = self.variants.get(sum_name).cloned().unwrap_or_default();
                let missing: Vec<(String, usize)> = declared
                    .into_iter()
                    .filter(|(n, _)| !covered.contains(n))
                    .collect();
                if !missing.is_empty() {
                    let names: Vec<String> = missing.iter().map(|(n, _)| n.clone()).collect();
                    let witness = if missing[0].1 > 0 {
                        format!("{}(x)", missing[0].0)
                    } else {
                        missing[0].0.clone()
                    };
                    self.diag(
                        "W-NOMATCH",
                        format!(
                            "неполный `case` по сумме {}: не покрыты {}",
                            sum_name,
                            names.join(", ")
                        ),
                        format!("добавь ветку `when {} then …`", witness),
                    );
                }
            }
        }
        result
    }
}

/// Эффективное/мутируемое тело привязки: value restriction (W3 §1.3) —
/// не обобщать переменные сигнатуры, если тело строит `dict()` или зовёт
/// примитив с эффектом (cap != Pure).
fn is_expansive(form: &Val) -> bool {
    // Value restriction смотрит на головное выражение тела клаузы: `dict()`
    // или вызов примитива с эффектом (cap != Pure). Вложенные вызовы внутри
    // аргументов (например, `dict()` внутри лямбды reduce) не делают функцию
    // эффектной — иначе терялся бы полиморфизм map-утилит.
    if let Val::List(items) = form {
        if let Some(Val::Sym(head)) = items.first() {
            if &**head == "dict" {
                return true;
            }
            if let Some(def) = builtins::def(head) {
                if def.cap != builtins::Cap::Pure {
                    return true;
                }
            }
            if &**head == "if" || &**head == "cond" {
                return items[1..].iter().any(is_expansive);
            }
        }
    }
    false
}

fn clause_name_expansive(program: &Program, name: &str) -> bool {
    for item in &program.items {
        if let Item::Clause(c) = item {
            if &*c.name == name
                && (is_expansive(&c.body) || c.guard.as_ref().map(is_expansive).unwrap_or(false))
            {
                return true;
            }
        }
    }
    false
}

fn ty_var_counts(infer: &Infer, ty: &Ty, counts: &mut HashMap<u32, usize>) {
    match infer.resolve(ty) {
        Ty::Var(id) => *counts.entry(id).or_insert(0) += 1,
        Ty::List(inner) => ty_var_counts(infer, &inner, counts),
        Ty::Rec(fields, tail) => {
            for (_, field) in &fields {
                ty_var_counts(infer, field, counts);
            }
            if let Some(tail) = &tail {
                ty_var_counts(infer, tail, counts);
            }
        }
        Ty::Variant(_, Some(payload)) => ty_var_counts(infer, &payload, counts),
        Ty::Union(alts) => {
            for alt in &alts {
                ty_var_counts(infer, alt, counts);
            }
        }
        Ty::Fun(params, result) => {
            for param in &params {
                ty_var_counts(infer, param, counts);
            }
            ty_var_counts(infer, &result, counts);
        }
        _ => {}
    }
}

fn collect_holes(infer: &Infer, ty: &Ty, allow: &HashSet<u32>, out: &mut Vec<DynSrc>) {
    match infer.resolve(ty) {
        Ty::Dyn(src) if !matches!(src, DynSrc::Lambda | DynSrc::Unknown) => out.push(src),
        Ty::Var(id) => {
            if infer.kinds.get(&id) == Some(&VarKind::Row) || allow.contains(&id) {
                // row-var — открытый хвост записи (полиморфизм), не дыра
            } else {
                out.push(DynSrc::Unknown);
            }
        }
        Ty::List(inner) => collect_holes(infer, &inner, allow, out),
        Ty::Rec(fields, tail) => {
            for (_, field) in &fields {
                collect_holes(infer, field, allow, out);
            }
            if let Some(tail) = &tail {
                collect_holes(infer, tail, allow, out);
            }
        }
        Ty::Variant(_, Some(payload)) => collect_holes(infer, &payload, allow, out),
        Ty::Union(alts) => {
            for alt in &alts {
                collect_holes(infer, alt, allow, out);
            }
        }
        Ty::Fun(params, result) => {
            for param in &params {
                collect_holes(infer, param, allow, out);
            }
            collect_holes(infer, &result, allow, out);
        }
        _ => {}
    }
}

/// Пройти программу и вернуть диагностики типов (строгая линза по умолчанию).
pub fn typecheck(program: &Program) -> Vec<Diag> {
    typecheck_mode(program, true)
}

/// Relaxed-линза: те же ошибки `E-TYPE`, но без предупреждений `E-DYN`.
pub fn typecheck_relaxed(program: &Program) -> Vec<Diag> {
    typecheck_mode(program, false)
}

pub fn typecheck_mode(program: &Program, strict: bool) -> Vec<Diag> {
    let mut infer = Infer {
        next: 0,
        subst: HashMap::new(),
        kinds: HashMap::new(),
        sigs: HashMap::new(),
        generic: HashMap::new(),
        records: HashMap::new(),
        variants: HashMap::new(),
        ctor_info: HashMap::new(),
        relaxed_names: HashSet::new(),
        values: HashMap::new(),
        diags: Vec::new(),
        line: 0,
        relaxed: false,
        silent: false,
        strict,
    };

    // 0) объявления записей и вариантов; плюс имена relaxed-клауз
    for item in &program.items {
        match item {
            Item::Record { name, fields, .. } => {
                infer.records.insert(
                    name.to_string(),
                    fields.iter().map(|f| f.to_string()).collect(),
                );
            }
            Item::Variant { name, ctors, .. } => {
                let mut list = Vec::new();
                for (ctor, params) in ctors {
                    infer
                        .ctor_info
                        .insert(ctor.to_string(), (name.to_string(), params.len()));
                    list.push((ctor.to_string(), params.len()));
                }
                infer.variants.insert(name.to_string(), list);
            }
            Item::Clause(c) => {
                if c.relaxed {
                    infer.relaxed_names.insert(c.name.to_string());
                }
            }
            _ => {}
        }
    }

    // 1) сигнатуры: параметры — свежие переменные, результат — тоже
    for item in &program.items {
        if let Item::Clause(c) = item {
            if infer.relaxed_names.contains(&*c.name) {
                if !infer.sigs.contains_key(&*c.name) {
                    let params: Vec<Ty> =
                        c.params.iter().map(|_| Ty::Dyn(DynSrc::Lambda)).collect();
                    infer
                        .sigs
                        .insert(c.name.to_string(), (params, Ty::Dyn(DynSrc::Lambda)));
                }
                continue;
            }
            let params: Vec<Ty> = (0..c.params.len()).map(|_| infer.fresh()).collect();
            let result = infer.fresh();
            infer.sigs.insert(c.name.to_string(), (params, result));
        }
    }

    // 2a) первый проход по телам — разрешаем переменные (диагностику сбросим)
    infer.silent = true;
    infer_bodies(&mut infer, program, true);
    infer.silent = false;
    infer.diags.clear();

    // 2b) свободные переменные сигнатур становятся обобщаемыми; value
    //     restriction: эффектные/dict-функции не обобщаются
    let names: Vec<String> = infer.sigs.keys().cloned().collect();
    for name in names {
        let Some((params, result)) = infer.sigs.get(&name).cloned() else {
            continue;
        };
        if infer.relaxed_names.contains(&name) || clause_name_expansive(program, &name) {
            infer.generic.insert(name, Vec::new());
            continue;
        }
        let mut free = Vec::new();
        for param in &params {
            infer.free_vars(param, &mut free);
        }
        infer.free_vars(&result, &mut free);
        infer.generic.insert(name, free);
    }

    // 2c) второй проход — свежие копии переменных у каждой клаузы, никаких
    //     stale-унификаций со схемой; вызовы инстанцируют сигнатуру заново
    infer.values.clear();
    infer_bodies(&mut infer, program, false);

    // 3) строгая линза: E-DYN по несвязанным дырам (метрика долга)
    if infer.strict {
        let mut seen: HashSet<(u32, &'static str)> = HashSet::new();
        let mut done: HashSet<String> = HashSet::new();
        for item in &program.items {
            if let Item::Clause(c) = item {
                let name = c.name.to_string();
                if done.contains(&name) || infer.relaxed_names.contains(&name) {
                    continue;
                }
                done.insert(name.clone());
                let Some((params, result)) = infer.sigs.get(&name).cloned() else {
                    continue;
                };
                let mut counts = HashMap::new();
                for p in &params {
                    ty_var_counts(&infer, p, &mut counts);
                }
                ty_var_counts(&infer, &result, &mut counts);
                let allow: HashSet<u32> = infer
                    .generic
                    .get(&name)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let mut holes = Vec::new();
                for p in &params {
                    collect_holes(&infer, p, &allow, &mut holes);
                }
                collect_holes(&infer, &result, &allow, &mut holes);
                if let Some(src) = holes.first().copied() {
                    if seen.insert((c.line, src.key())) {
                        infer.diags.push(Diag {
                            code: "E-DYN",
                            line: Some(c.line),
                            msg: format!(
                                "`{}`: дыра типа (источник: {}) — тип не выведен полностью",
                                name,
                                src.key()
                            ),
                            hint: src.hint().to_string(),
                        });
                    }
                }
            }
        }
        for item in &program.items {
            if let Item::Binding { name, line, .. } = item {
                let Some(ty) = infer.values.get(&**name).cloned() else {
                    continue;
                };
                let mut counts = HashMap::new();
                ty_var_counts(&infer, &ty, &mut counts);
                // Привязка верхнего уровня может получить свежую полиморфную
                // переменную от вызова (`a = f(1)`); дырой считаем только
                // динамический источник, не свободную Var.
                let allow: HashSet<u32> = counts.keys().copied().collect();
                let mut holes = Vec::new();
                collect_holes(&infer, &ty, &allow, &mut holes);
                if let Some(src) = holes.first().copied() {
                    if seen.insert((*line, src.key())) {
                        infer.diags.push(Diag {
                            code: "E-DYN",
                            line: Some(*line),
                            msg: format!(
                                "`{}`: дыра типа (источник: {}) — значение не типизировано",
                                name,
                                src.key()
                            ),
                            hint: src.hint().to_string(),
                        });
                    }
                }
            }
        }
    }

    infer.diags
}

/// `clauses_only` — первый проход: только тела клауз, без привязок/вызовов
/// верхнего уровня, иначе сигнатура «загрязнится» типом первого же вызова и
/// перестанет быть обобщаемой.
fn infer_bodies(infer: &mut Infer, program: &Program, clauses_only: bool) {
    for item in &program.items {
        match item {
            Item::Clause(c) => {
                infer.line = c.line;
                let name = c.name.to_string();
                let relaxed = infer.relaxed_names.contains(&name);
                infer.relaxed = relaxed;
                let (scheme_params, scheme_result) = match infer.sigs.get(&name) {
                    Some(sig) => sig.clone(),
                    None => {
                        infer.relaxed = false;
                        continue;
                    }
                };
                let (params, result) = if clauses_only {
                    (scheme_params, scheme_result)
                } else {
                    let g = infer.generic.get(&name).cloned().unwrap_or_default();
                    let mut mapping = HashMap::new();
                    let params: Vec<Ty> = scheme_params
                        .iter()
                        .map(|p| infer.instantiate(p, &g, &mut mapping))
                        .collect();
                    let result = infer.instantiate(&scheme_result, &g, &mut mapping);
                    (params, result)
                };
                let mut scope: HashMap<String, Ty> = HashMap::new();
                for (pat, ty) in c.pats.iter().zip(params.iter()) {
                    infer.type_pat(pat, ty, &mut scope);
                }
                if c.variadic && c.pats.is_empty() {
                    scope.insert(
                        "args".to_string(),
                        Ty::List(Box::new(Ty::Dyn(DynSrc::Unknown))),
                    );
                }
                if let Some(guard) = &c.guard {
                    let ty = infer.infer(guard, &scope);
                    infer.unify_or_report("охрана `when`", &Ty::Bool, &ty);
                }
                let body = infer.infer(&c.body, &scope);
                infer.unify_or_report("тело клаузы", &result, &body);
                infer.relaxed = false;
            }
            Item::Binding { name, body, line } if !clauses_only => {
                infer.line = *line;
                let ty = infer.infer(body, &HashMap::new());
                infer.values.insert(name.to_string(), ty);
            }
            Item::Expr(e) if !clauses_only => {
                infer.line = 0;
                infer.infer(e, &HashMap::new());
            }
            Item::Binding { .. } | Item::Expr(_) => {}
            Item::Macro { .. } | Item::Record { .. } | Item::Variant { .. } => {}
            // W4: contracts live outside the type lens (they are checked by
            // `--contracts` / `--assert`); their formulas mention `result`.
            // W6: export/undef are visibility declarations, not typed values.
            Item::Contract { .. } | Item::Export { .. } | Item::Undef { .. } => {}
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

    fn codes(source: &str) -> Vec<&'static str> {
        let program = parse(source).expect("разбор");
        typecheck(&program).into_iter().map(|d| d.code).collect()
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
            "ложные на полифморфной функции: {:?}",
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
    fn records_are_structural_with_open_row_vars() {
        let found = messages(
            "record Point(x y).\nrecord Range(from to).\np = Point(1 2).\nq = p:x + 1.\nspan(r) = r:to - r:from.\nv = span(Range(2 9)).",
        );
        assert!(found.is_empty(), "ложные на записи: {:?}", found);
    }

    #[test]
    fn record_field_type_is_checked_against_constructor() {
        let found = messages("record Point(x y).\np = Point(\"a\" 2).\nq = p:x + 1.");
        assert!(!found.is_empty(), "ожидалась ошибка поля: {:?}", found);
    }

    #[test]
    fn closed_record_rejects_missing_field() {
        let found =
            messages("record Point(x y).\nrecord Range(from to).\np = Point(1 2).\nq = p:z + 1.");
        assert!(!found.is_empty(), "ожидалась ошибка отсутствующего поля");
    }

    #[test]
    fn variants_type_check_constructors_and_case() {
        let src = "variant Opt(some(x) none).\nsum(v) = case v when some(x) then x + 1 when none then 0.\na = sum(some(3)).\nb = sum(none).";
        assert!(
            messages(src).is_empty(),
            "ложные на вариантах: {:?}",
            messages(src)
        );
    }

    #[test]
    fn incomplete_case_warns_with_witness() {
        let program = parse("variant Opt(some(x) none).\nf(v) = case v when some(x) then x.")
            .expect("разбор");
        let diags = typecheck(&program);
        let bad = diags
            .iter()
            .find(|d| d.code == "W-NOMATCH")
            .expect("ожидалось предупреждение полноты");
        assert!(bad.hint.contains("none"), "hint: {}", bad.hint);
    }

    #[test]
    fn unknown_constructor_in_case_is_e_pat() {
        let src =
            "variant Opt(some(x) none).\nf(v) = case v when other(x) then 1 when none then 0.";
        let codes = codes(src);
        assert!(codes.contains(&"E-PAT"), "{:?}", codes);
    }

    #[test]
    fn strict_lens_reports_holes_as_e_dyn() {
        let program = parse("a = json_parse(\"{}\").").expect("разбор");
        let strict = typecheck(&program);
        assert!(
            strict
                .iter()
                .any(|d| d.code == "E-DYN" && d.hint.contains("json_parse")),
            "{:?}",
            strict
        );
        let relaxed = typecheck_relaxed(&program);
        assert!(relaxed.is_empty(), "relaxed: {:?}", relaxed);
    }

    #[test]
    fn escape_hatch_any_relaxes_whole_clause() {
        let src = "f(x :any) = upper(x) + 1.\na = f(3).";
        assert!(
            messages(src).is_empty(),
            "ожидали тишину на :any: {:?}",
            messages(src)
        );
    }

    #[test]
    fn value_restriction_prevents_generalizing_dict_bindings() {
        let src = "f(x) = dict() when x = x.\na = f(1).\nb = f(\"s\").";
        let found = messages(src);
        assert!(
            !found.is_empty(),
            "value restriction: dict-функция не должна обобщаться"
        );
    }

    #[test]
    fn occurs_in_context_mutual_calls_stay_polymorphic_or_catch_concrete() {
        // взаимные вызовы без конкретики — полиморфизм сохраняется
        let clean = "f(x) = g(x).\ng(y) = f(y).\na = f(1).\nb = g(\"s\").";
        assert!(messages(clean).is_empty(), "ложные: {:?}", messages(clean));
        // конкретная арифметика во взаимном вызове ловится
        let bad = "f(x) = g(x).\ng(y) = f(y) + y.\na = f(\"s\").";
        assert!(!messages(bad).is_empty(), "ожидалась E-TYPE");
    }

    #[test]
    fn hot_reload_fresh_vars_catch_a_type_change() {
        let p1 = parse("f(x) = x + 1.\na = f(2).").unwrap();
        assert!(typecheck(&p1).is_empty());
        // переопределение f со сменой типа: старый вызов в контексте числа ловится
        let stale = parse("f(x) = \"s\".\na = f(2) + 1.").unwrap();
        let diags = typecheck(&stale);
        assert!(
            !diags.is_empty(),
            "переопределение со сменой типа не поймано"
        );
        // а свежий образ с новой версией работает
        let p2 = parse("f(x) = \"s\".\nb = f(\"q\").").unwrap();
        let mut vm = crate::eval::Vm::new();
        let env = crate::value::Scope::child(None);
        let v = crate::eval::load(&mut vm, &p2, &env).unwrap();
        assert_eq!(v.to_string(), "\"s\"");
        // hot reload поверх живого образа: переопределение действует сразу
        let p3 = parse("f(x) = x * 2.\nc = f(21).").unwrap();
        let v3 = crate::eval::load(&mut vm, &p3, &env).unwrap();
        assert_eq!(v3.to_string(), "42");
    }
}
