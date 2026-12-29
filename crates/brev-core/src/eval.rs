//! Evaluator: clause dispatch, special forms, fuel, depth, capabilities.
//!
//! Determinism contract (see ARCHITECTURE.md):
//! * same source + same fuel + same caps => same value or same error;
//! * no primitive panics on user data: overflow, div-by-zero, OOB, deep
//!   recursion all become `Error`;
//! * `fuel` counts evaluation steps, not wall-clock, so an error is reproducible
//!   on any machine.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::builtins::{self, Cap, BUILTINS};
use crate::error::{ErrKind, Error};
use crate::host::{HookError, HostHandle, Stat};
use crate::parse::{Item, Pat, Program};
use crate::value::{self, Closure, Env, FnClause, Val};

/// Монофонический inline-кеш одного места вызова (docs/PERF.md §3): резолв
/// имени запоминается вместе с эпохой загрузки. Перезапись имени в образе
/// (`load`, hot reload) поднимает эпоху — все кеши пере-резолвятся при первом
/// же вызове, поэтому старая клауза не может «застрять» в кеше.
pub struct CallIC {
    pub epoch: u64,
    pub target: Option<Val>,
}

/// Потолок числа мест вызовов: после него места остаются динамическими,
/// чтобы долгоживущий образ не растить `call_ics` бесконечно.
pub(crate) const IC_CAP: usize = 1 << 20;

pub struct Vm {
    /// 0 = unlimited (debug only); otherwise a hard step budget.
    pub fuel: u64,
    pub depth: u32,
    pub max_depth: u32,
    /// Жёсткий потолок глубины, который держит нативный стек.
    /// `--max-depth` выше него не спасает: Rust-стек кончится раньше,
    /// и процесс умрёт стек-оверфлоу вместо чистого E-DEPTH.
    pub stack_ceiling: u32,
    /// Отключить байткод (дифтест «VM = дерево», флаг `BREV_NO_VM`).
    pub vm_disabled: bool,
    pub trace: bool,
    pub caps: u32,
    /// W5: host effect vtable. `None` = the historical native path for
    /// `:fs :proc :time :rand :env`; `Some` routes every effect through the
    /// host's hooks and a NULL hook is a capability refusal (`E-CAP`).
    pub host: Option<HostHandle>,
    pub args: Vec<String>,
    pub rng: u64,
    /// Уже загруженные модули (абсолютные пути): повторный `load` — без эффекта,
    /// поэтому цикл A→B→A не зацикливается.
    pub loaded: Vec<String>,
    /// Пользовательские макросы: имя → (параметры, шаблон с `unquote`).
    pub macros: Vec<(String, Vec<String>, Val)>,
    /// Объявленные записи: имя → поля (в порядке объявления).
    pub records: Vec<(String, Vec<String>)>,
    /// Объявленные варианты: сумма → конструкторы (имя, арность).
    pub variants: Vec<(String, Vec<(String, usize)>)>,
    /// Inline-кеши мест вызовов (PERF §3). Ключ — глобально уникальный номер
    /// места вызова на код-объект: свежий VM поверх живого образа не делит
    /// номера с уже скомпилированными клаузами.
    pub call_ics: HashMap<u32, CallIC>,
    /// Эпоха загрузки: инвалидирует inline-кеши при любой перезаписи образа.
    pub def_epoch: u64,
    /// W4: контракты функций (`contract f needs … ensures …`) — для `--assert`.
    pub contracts: HashMap<String, ContractSpec>,
    /// W4 `--assert`: 0 выкл, 1 needs, 2 ensures, 3 оба (уровни Eiffel).
    pub assert_mode: u8,
    /// W7: детерминированный бюджет аллокаций в байтах. `--fuel` ограничивает
    /// шаги, но не кучу; `max_alloc = 0` — без лимита (только для отладки).
    /// Считаются байты значений, созданных встроенными, списками и записями
    /// (мелко: Rc-разделяемые части не считается дважды). Это не живой размер
    /// кучи и не GC — циклы `Rc` по-прежнему не собираются.
    pub max_alloc: u64,
    /// Сколько байт бюджета уже израсходовано (монотонно, детерминированно).
    pub alloc_used: u64,
    /// W9: внутри отката байткод→дерево (макрос/имя позже). Пока флаг стоит,
    /// вложенные вызовы идут деревом без повторного отката — иначе настоящая
    /// ошибка на глубине d откатывалась бы на каждом уровне (2^d вызовов).
    pub in_fallback: bool,
}

/// Потолок аллокаций по умолчанию: 64 МиБ на один прогон/VM.
pub const DEFAULT_MAX_ALLOC: u64 = 64 * 1024 * 1024;

/// Контракт функции в рантайме: имена параметров (из головы первой клаузы)
/// и формулы `needs`/`ensures` в виде данных.
#[derive(Clone)]
pub struct ContractSpec {
    pub params: Vec<String>,
    pub needs: Option<Val>,
    pub ensures: Option<Val>,
}

impl Default for Vm {
    fn default() -> Self {
        Vm::new()
    }
}

impl Vm {
    pub fn new() -> Self {
        Vm {
            fuel: 10_000_000,
            depth: 0,
            max_depth: 512,
            // Потолок = 480 кадров на МБ стека: на 32 МБ это 15 360, а отказ
            // начинается между 20 000 и 30 000 — запас ~30 %. Растёт вместе с --stack-mb.
            stack_ceiling: stack_ceiling_for(),
            vm_disabled: std::env::var("BREV_NO_VM").is_ok(),
            trace: false,
            caps: 0,
            host: None,
            args: Vec::new(),
            loaded: Vec::new(),
            macros: Vec::new(),
            records: Vec::new(),
            variants: Vec::new(),
            call_ics: HashMap::new(),
            // Эпоха начинается с 1: незаполненный кеш (epoch 0) всегда промах.
            def_epoch: 1,
            rng: 0x2545_F491_4F6C_DD1D,
            contracts: HashMap::new(),
            assert_mode: 0,
            max_alloc: std::env::var("BREV_MAX_ALLOC")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(DEFAULT_MAX_ALLOC),
            alloc_used: 0,
            in_fallback: false,
        }
    }

    pub fn allow_cap(&mut self, c: Cap) {
        self.caps |= c.bit();
    }

    pub fn permits(&self, c: Cap) -> bool {
        if c == Cap::Pure {
            return true;
        }
        if self.caps & c.bit() == 0 {
            return false;
        }
        // A host context can withhold capabilities even from a program that
        // declared them: effective cap = declared ∩ host-granted.
        match &self.host {
            Some(host) => host.caps & c.bit() != 0,
            None => true,
        }
    }

    /// Cap refusal with the right explanation: undeclared by the program vs
    /// withheld by the host context. `None` = the call is allowed.
    fn cap_denial(&self, def: &builtins::BuiltinDef) -> Option<Error> {
        let cap = def.cap;
        if cap == Cap::Pure {
            return None;
        }
        if self.caps & cap.bit() == 0 {
            return Some(
                Error::new(
                    ErrKind::Capability,
                    format!("`{}` requires capability :{}", def.name, cap.key()),
                )
                .hint(format!(
                    "declare it at the top of the module: caps(:{}).",
                    cap.key()
                )),
            );
        }
        if let Some(host) = &self.host {
            if host.caps & cap.bit() == 0 {
                return Some(
                    Error::new(
                        ErrKind::Capability,
                        format!(
                            "capability :{} is not granted by the host context (`{}`)",
                            cap.key(),
                            def.name
                        ),
                    )
                    .hint(format!(
                        "the host's BrevCtx.caps mask must include CAP_{}",
                        cap.key().to_uppercase()
                    )),
                );
            }
        }
        None
    }

    pub fn declared_caps(&self) -> Vec<&'static str> {
        Cap::all()
            .iter()
            .filter(|c| self.permits(**c))
            .map(|c| c.key())
            .collect()
    }

    /// Конструктор варианта: `(имя суммы, арность)` по имени конструктора.
    pub fn variant_ctor(&self, name: &str) -> Option<(String, usize)> {
        for (sum, ctors) in &self.variants {
            for (ctor, arity) in ctors {
                if ctor == name {
                    return Some((sum.clone(), *arity));
                }
            }
        }
        None
    }

    /// Все конструкторы суммы (в порядке объявления).
    pub fn variant_ctors(&self, sum: &str) -> Vec<(String, usize)> {
        self.variants
            .iter()
            .find(|(s, _)| s == sum)
            .map(|(_, ctors)| ctors.clone())
            .unwrap_or_default()
    }

    #[inline]
    pub(crate) fn tick(&mut self) -> Result<(), Error> {
        if self.fuel != 0 {
            if self.fuel <= 1 {
                self.fuel = 1;
                return Err(Error::new(ErrKind::Fuel, "step budget exhausted")
                    .hint("raise `--fuel N` (0 = unlimited), or look for unbounded recursion"));
            }
            self.fuel -= 1;
        }
        Ok(())
    }

    /// Проверить, поместится ли ещё `bytes` в бюджет аллокаций, не списывая их.
    pub fn check_alloc(&self, bytes: u64) -> Result<(), Error> {
        if self.max_alloc == 0 {
            return Ok(());
        }
        if self.alloc_used.saturating_add(bytes) > self.max_alloc {
            return Err(Error::new(
                ErrKind::Limit,
                format!(
                    "memory budget exceeded: {} + {} byte(s) > cap {} bytes",
                    self.alloc_used, bytes, self.max_alloc
                ),
            )
            .hint(
                "raise `--max-alloc N` (0 = unlimited) or BREV_MAX_ALLOC, or build smaller values",
            ));
        }
        Ok(())
    }

    /// Списать `bytes` из бюджета аллокаций (E-LIMIT при превышении).
    pub fn charge(&mut self, bytes: u64) -> Result<(), Error> {
        self.check_alloc(bytes)?;
        self.alloc_used = self.alloc_used.saturating_add(bytes);
        Ok(())
    }

    /// Списать оценку памяти только что созданного значения: строки — длина,
    /// списки — `len * size_of::<Val>()`, словари — `len * size_of::<(Val, Val)>()`.
    /// Мелко: Rc-разделяемые части не считаются дважды.
    pub fn charge_value(&mut self, value: &Val) -> Result<(), Error> {
        let bytes = match value {
            Val::Str(s) | Val::Sym(s) | Val::Key(s) => s.len() as u64,
            Val::List(items) => (items.len() * std::mem::size_of::<Val>()) as u64,
            Val::Map(pairs) => (pairs.len() * std::mem::size_of::<(Val, Val)>()) as u64,
            _ => 0,
        };
        self.charge(bytes)
    }
}

/// Глобальный счётчик мест вызовов: id уникален на код-объект, поэтому код,
/// скомпилированный одной VM, не сталкивается с местом, выделенным лямбдой в
/// свежей VM (`brev test` переиспользует образ-шаблон).
static NEXT_CALL_SITE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Выделить номер места вызова для inline-кеша (PERF §3). После `IC_CAP`
/// места остаются динамическими (`NO_SITE`) — корректность не зависит от лимита.
pub(crate) fn alloc_call_site(vm: &mut Vm) -> u32 {
    if vm.call_ics.len() >= IC_CAP {
        return crate::bytecode::NO_SITE;
    }
    let id = NEXT_CALL_SITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if id == crate::bytecode::NO_SITE {
        return crate::bytecode::NO_SITE;
    }
    vm.call_ics.insert(
        id,
        CallIC {
            epoch: 0,
            target: None,
        },
    );
    id
}

thread_local! {
    /// HashMap поверх линейного скана `builtins::index_of` (PERF §3): таблица
    /// ~80 примитивов сканировалась строковыми сравнениями на каждый вызов.
    /// Заполняется лениво, один раз на имя за жизнь потока.
    static BUILTIN_IDS: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

/// Индекс встроенной функции по имени с кешем (замена линейного скана).
pub(crate) fn builtin_index(name: &str) -> Option<usize> {
    BUILTIN_IDS.with(|map| {
        if let Some(index) = map.borrow().get(name) {
            return Some(*index);
        }
        let found = builtins::index_of(name);
        if let Some(index) = found {
            map.borrow_mut().insert(name.to_string(), index);
        }
        found
    })
}

fn arity_err(who: &str, want: usize, got: usize) -> Error {
    Error::new(
        ErrKind::Arity,
        format!("`{}` expects {} argument(s), got {}", who, want, got),
    )
    .hint("check the call site")
}

fn type_err(who: &str, want: &str, got: &Val) -> Error {
    Error::new(
        ErrKind::Type,
        format!(
            "`{}` expects {}, got {} ({})",
            who,
            want,
            got.type_name(),
            got
        ),
    )
}

/// Load a parsed program into the live image.
///
/// Order matters and is deliberate:
/// 1. every function group is defined first, so clauses may reference each
///    other regardless of source order;
/// 2. bindings and expression statements then run top to bottom (script
///    semantics). Re-loading the same program into the same image is exactly
///    what hot reload does.
pub fn load(vm: &mut Vm, program: &Program, env: &Env) -> Result<Val, Error> {
    // Любая перезапись образа инвалидирует все inline-кеши вызовов: прежний
    // резолв мог указывать на старую клаузу (hot reload, docs/PERF.md §3).
    vm.def_epoch += 1;
    // Варианты устанавливаем до компиляции клауз: компилятор и разбор
    // шаблонов должны знать нулевые конструкторы.
    for item in &program.items {
        if let Item::Variant { name, ctors, .. } = item {
            let name = name.to_string();
            let ctors: Vec<(String, usize)> = ctors
                .iter()
                .map(|(c, params)| (c.to_string(), params.len()))
                .collect();
            vm.variants.retain(|(existing, _)| existing != &name);
            vm.variants.push((name, ctors));
            vm.def_epoch += 1;
        }
    }
    let mut groups: Vec<(Rc<str>, Vec<FnClause>)> = Vec::new();
    for item in &program.items {
        if let Item::Clause(c) = item {
            let pats: Vec<Pat> = c.pats.iter().map(|p| normalize_pat(p, vm)).collect();
            // BREV_NO_VM=1 отключает байткод: нужен для дифтеста «VM = дерево».
            // Паттерн-голова (не простые имена) тоже идёт по дереву: локальные
            // индексы байткода — это позиции аргументов, а не связанные имена.
            let compiled = if vm.vm_disabled || !pats_simple(&pats) {
                None
            } else {
                let names: Vec<String> = pat_binding_names(&pats);
                let macros: Vec<String> =
                    vm.macros.iter().map(|(name, _, _)| name.clone()).collect();
                crate::bytecode::compile(&c.body, &names, &macros, vm)
                    .ok()
                    .map(std::rc::Rc::new)
            };
            let fc = FnClause {
                code: compiled,
                params: c.params.clone(),
                pats,
                variadic: c.variadic,
                guard: c.guard.clone(),
                body: c.body.clone(),
            };
            match groups.iter_mut().find(|(n, _)| *n == c.name) {
                Some((_, v)) => v.push(fc),
                None => groups.push((c.name.clone(), vec![fc])),
            }
        }
    }
    // W4: параметры контракта — имена слотов первой клаузы (для all-var головы
    // это ровно имена параметров).
    let mut sig_params: HashMap<String, Vec<String>> = HashMap::new();
    for (name, cls) in &groups {
        if let Some(cl) = cls.first() {
            sig_params.insert(
                name.to_string(),
                cl.params.iter().map(|p| p.to_string()).collect(),
            );
        }
    }
    for item in &program.items {
        if let Item::Contract {
            name,
            needs,
            ensures,
            ..
        } = item
        {
            vm.contracts.insert(
                name.to_string(),
                ContractSpec {
                    params: sig_params
                        .get(&name.to_string())
                        .cloned()
                        .unwrap_or_default(),
                    needs: needs.clone(),
                    ensures: ensures.clone(),
                },
            );
        }
    }
    for (name, clauses) in groups {
        let tree = Rc::new(build_tree(&clauses));
        value::define_rc(
            env,
            name.clone(),
            Val::Fn(Rc::new(Closure {
                name,
                clauses,
                env: env.clone(),
                tree: Some(tree),
            })),
        );
    }

    let mut last = Val::Nil;
    for item in &program.items {
        match item {
            Item::Binding { name, body, .. } => {
                let v = eval(vm, body, env)?;
                value::define_rc(env, name.clone(), v.clone());
                // Привязка могла перекрыть имя, закешированное местом вызова.
                vm.def_epoch += 1;
                last = v;
            }
            Item::Expr(e) => last = eval(vm, e, env)?,
            Item::Macro {
                name,
                params,
                template,
                ..
            } => {
                let params: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                let name = name.to_string();
                // Переопределение заменяет прежний макрос — как и у функций.
                vm.macros.retain(|(existing, _, _)| existing != &name);
                vm.macros.push((name, params, template.clone()));
                vm.def_epoch += 1;
            }
            Item::Record { name, fields, .. } => {
                let fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
                let name = name.to_string();
                vm.records.retain(|(existing, _)| existing != &name);
                vm.records.push((name, fields));
                vm.def_epoch += 1;
            }
            // W6 `export` — декларация видимости для чекера; рантайм-образ
            // плоский, поэтому load() ничего не скрывает (граница названа).
            Item::Export { .. } => {}
            // W6 `undef f g.` — убрать имена из образа: привязки/функции из
            // env, макросы, записи, варианты и контракты. Следующий вызов
            // `f(...)` снова даёт E-UNBOUND, а кеши вызовов сбрасываются.
            Item::Undef { names, .. } => {
                for name in names {
                    let key: &str = name;
                    let mut cur = Some(env.clone());
                    while let Some(scope) = cur {
                        let next = {
                            let mut b = scope.borrow_mut();
                            b.vars.remove(key);
                            b.parent.clone()
                        };
                        cur = next;
                    }
                    vm.macros.retain(|(existing, _, _)| existing != key);
                    vm.records.retain(|(existing, _)| existing != key);
                    vm.contracts.remove(key);
                    // Вариант: имя суммы убирает её целиком, имя конструктора —
                    // только этот конструктор.
                    vm.variants.retain(|(existing, _)| existing != key);
                    for (_, ctors) in vm.variants.iter_mut() {
                        ctors.retain(|(c, _)| c != key);
                    }
                    vm.def_epoch += 1;
                }
                last = Val::Nil;
            }
            Item::Clause(_) => {}
            Item::Contract { .. } => {}
            Item::Variant { .. } => {}
        }
    }
    Ok(last)
}

/// Нулевой конструктор в шаблоне (`when none`, `f(none)`) парсер видит как
/// `Var("none")`; после объявления варианта это конструктор, а не переменная.
fn normalize_pat(p: &Pat, vm: &Vm) -> Pat {
    match p {
        Pat::Var(name) => {
            if let Some((_, 0)) = vm.variant_ctor(name) {
                Pat::Ctor(name.clone(), Vec::new())
            } else {
                Pat::Var(name.clone())
            }
        }
        Pat::List(items, tail) => Pat::List(
            items.iter().map(|i| normalize_pat(i, vm)).collect(),
            tail.as_ref().map(|t| Box::new(normalize_pat(t, vm))),
        ),
        Pat::Or(items) => Pat::Or(items.iter().map(|i| normalize_pat(i, vm)).collect()),
        Pat::Ctor(name, args) => Pat::Ctor(
            name.clone(),
            args.iter().map(|a| normalize_pat(a, vm)).collect(),
        ),
        other => other.clone(),
    }
}

pub fn eval(vm: &mut Vm, form: &Val, env: &Env) -> Result<Val, Error> {
    vm.tick()?;
    match form {
        Val::Sym(s) => match value::lookup(env, s) {
            Some(v) => Ok(v),
            // Primitives live in the table, not in the image: a binding with the
            // same name still shadows them, because the environment wins.
            None => match builtin_index(s) {
                Some(i) => Ok(Val::Builtin(i)),
                None => {
                    if let Some((_, 0)) = vm.variant_ctor(s) {
                        return Ok(Val::Sym(s.clone()));
                    }
                    Err(
                        Error::new(ErrKind::Unbound, format!("unbound name `{}`", s))
                            .hint(format!("define it first: {} = ... .", s)),
                    )
                }
            },
        },
        Val::List(items) => {
            if items.is_empty() {
                return Ok(Val::Nil);
            }
            if let Val::Sym(name) = &items[0] {
                if let Some(r) = special(vm, name, &items[1..], env) {
                    return r;
                }
                // Пользовательский макрос: аргументы подставляются как ФОРМЫ,
                // поэтому невыбранная ветка не вычисляется.
                if let Some(index) = vm.macros.iter().position(|(m, _, _)| m == &**name) {
                    let (_, params, template) = vm.macros[index].clone();
                    let forms = &items[1..];
                    if forms.len() != params.len() {
                        return Err(Error::new(
                            ErrKind::Arity,
                            format!(
                                "macro `{}` expects {} form(s), got {}",
                                name,
                                params.len(),
                                forms.len()
                            ),
                        )
                        .hint("a macro takes exactly as many forms as it declares parameters"));
                    }
                    let bindings: Vec<(String, Val)> =
                        params.iter().cloned().zip(forms.iter().cloned()).collect();
                    let expanded = expand(&template, &bindings)?;
                    return eval(vm, &expanded, env);
                }
            }
            if let Val::Sym(name) = &items[0] {
                // Конструктор варианта: `some(3)` → `(some 3)`, нулевой `none`
                // остаётся символом. Проверяется по таблице вариантов образа.
                if let Some((sum, arity)) = vm.variant_ctor(name) {
                    return eval_variant_ctor(vm, name, &sum, arity, items, env);
                }
            }
            if let Val::Sym(name) = &items[0] {
                // `Point(1 2)` — конструктор записи: словарь с полями по порядку.
                if let Some(index) = vm.records.iter().position(|(r, _)| r == &**name) {
                    let (_, fields) = vm.records[index].clone();
                    return eval_record_ctor(vm, name, fields, items, env);
                }
            }
            let f = eval(vm, &items[0], env)?;
            let mut args = Vec::with_capacity(items.len().saturating_sub(1));
            for a in &items[1..] {
                args.push(eval(vm, a, env)?);
            }
            apply(vm, f, args, env)
        }
        v => Ok(v.clone()),
    }
}

/// Конструктор варианта в дереве: `some(3)` → `(some 3)` (W7: список списывается
/// из бюджета аллокаций). Вынесено из `eval`, чтобы не растить кадр рекурсии.
fn eval_variant_ctor(
    vm: &mut Vm,
    name: &Rc<str>,
    sum: &str,
    arity: usize,
    items: &[Val],
    env: &Env,
) -> Result<Val, Error> {
    if arity == 0 && items.len() == 1 {
        return Ok(Val::Sym(name.clone()));
    }
    if items.len() - 1 != arity {
        return Err(Error::new(
            ErrKind::Arity,
            format!(
                "constructor `{}` of {} expects {} argument(s), got {}",
                name,
                sum,
                arity,
                items.len() - 1
            ),
        )
        .hint(format!(
            "variant {}: {}(x) — one argument per field",
            sum, name
        )));
    }
    let mut out = Vec::with_capacity(items.len());
    out.push(Val::Sym(name.clone()));
    for form in &items[1..] {
        out.push(eval(vm, form, env)?);
    }
    let value = Val::list(out);
    vm.charge_value(&value)?;
    Ok(value)
}

/// Конструктор записи в дереве: `Point(1 2)` → словарь полей по порядку.
fn eval_record_ctor(
    vm: &mut Vm,
    name: &Rc<str>,
    fields: Vec<String>,
    items: &[Val],
    env: &Env,
) -> Result<Val, Error> {
    if items.len() - 1 != fields.len() {
        return Err(Error::new(
            ErrKind::Arity,
            format!(
                "record `{}` expects {} field(s), got {}",
                name,
                fields.len(),
                items.len() - 1
            ),
        )
        .hint("record Point(x y). → Point(1 2)"));
    }
    let mut pairs: Vec<(Val, Val)> = Vec::with_capacity(fields.len());
    for (field, form) in fields.iter().zip(items[1..].iter()) {
        let value = eval(vm, form, env)?;
        pairs.push((Val::key(field), value));
    }
    let value = Val::Map(std::rc::Rc::new(pairs));
    vm.charge_value(&value)?;
    Ok(value)
}

/// Special forms are recognised by head name *before* arguments are evaluated.
fn special(vm: &mut Vm, name: &str, args: &[Val], env: &Env) -> Option<Result<Val, Error>> {
    let r = match name {
        "quote" => quote_form(args),
        "if" => if_form(vm, args, env),
        "cond" => cond_form(vm, args, env),
        "case" => case_form(vm, args, env),
        // `\`form` вне определения макроса: строит данные, вычисляя `,expr`.
        "quasiquote" => quasi_value(vm, &args[0], env),
        "lambda" => lambda_form(vm, args, env),
        "and" => and_form(vm, args, env),
        "or" => or_form(vm, args, env),
        "caps" => caps_form(vm, args),
        "dbg" => dbg_form(vm, args, env),
        _ => return None,
    };
    Some(r)
}

fn quote_form(args: &[Val]) -> Result<Val, Error> {
    if args.len() != 1 {
        return Err(arity_err("quote", 1, args.len()));
    }
    Ok(args[0].clone())
}

/// Значение квазицитаты: `,expr` вычисляется, остальное остаётся данными.
fn quasi_value(vm: &mut Vm, form: &Val, env: &Env) -> Result<Val, Error> {
    match form {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(head) = &items[0] {
                if &**head == "unquote" {
                    let Some(inner) = items.get(1) else {
                        return Err(Error::new(ErrKind::Read, "`unquote` без формы".to_string()));
                    };
                    return eval(vm, inner, env);
                }
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items.iter() {
                out.push(quasi_value(vm, item, env)?);
            }
            let value = Val::list(out);
            vm.charge_value(&value)?;
            Ok(value)
        }
        other => Ok(other.clone()),
    }
}

/// cond: пары «условие значение», лениво; `else` — необязательный хвост.
/// Первое истинное условие решает; ни одно не сработало и хвоста нет — nil.
fn cond_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    let mut index = 0;
    while index + 1 < args.len() {
        let condition = eval(vm, &args[index], env)?;
        if condition.truthy() {
            return eval(vm, &args[index + 1], env);
        }
        index += 2;
    }
    if index < args.len() {
        // непарный хвост — это `else`
        return eval(vm, &args[index], env);
    }
    Ok(Val::Nil)
}

fn if_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    if args.len() != 3 && args.len() != 2 {
        return Err(arity_err("if", 3, args.len()).hint("if cond then a else b"));
    }
    let cond = eval(vm, &args[0], env)?;
    if cond.truthy() {
        eval(vm, &args[1], env)
    } else if args.len() == 3 {
        eval(vm, &args[2], env)
    } else {
        Ok(Val::Nil)
    }
}

/// `case subject when <pat> then <body> ... [else <body>]` (W3).
fn case_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    let Some(scrut_form) = args.first() else {
        return Err(arity_err("case", 2, 0).hint("case v when some(x) then x when none then 0"));
    };
    let subject = eval(vm, scrut_form, env)?;
    for branch in &args[1..] {
        let Val::List(parts) = branch else {
            continue;
        };
        let Some(Val::Sym(kind)) = parts.first() else {
            continue;
        };
        if &**kind == "else" {
            if let Some(body) = parts.get(1) {
                return eval(vm, body, env);
            }
            continue;
        }
        if &**kind == "when" && parts.len() >= 3 {
            let mut binds: Vec<(Rc<str>, Val)> = Vec::new();
            if match_case_pat(vm, &parts[1], &subject, &mut binds)? {
                let child = value::Scope::child(Some(env.clone()));
                for (name, val) in binds {
                    value::define_rc(&child, name, val);
                }
                return eval(vm, &parts[2], &child);
            }
        }
    }
    Ok(Val::Nil)
}

/// Сопоставить паттерн ветки `case` (данные: `_`, имя-переменная, символ
/// нулевого конструктора, список `(ctor arg ...)`, литерал) со значением.
fn match_case_pat(
    vm: &Vm,
    pat: &Val,
    val: &Val,
    binds: &mut Vec<(Rc<str>, Val)>,
) -> Result<bool, Error> {
    match pat {
        Val::Sym(name) if &**name == "_" => Ok(true),
        Val::Sym(name) => {
            if let Some((sum, arity)) = vm.variant_ctor(name) {
                if arity == 0 {
                    let ok = match val {
                        Val::Sym(s) => s == name,
                        Val::List(items) => {
                            items.len() == 1 && matches!(&items[0], Val::Sym(s) if s == name)
                        }
                        _ => false,
                    };
                    return Ok(ok);
                }
                let _ = sum;
                return Ok(false);
            }
            if let Some((_, prev)) = binds.iter().find(|(k, _)| k == name) {
                Ok(value::val_eq(prev, val))
            } else {
                binds.push((name.clone(), val.clone()));
                Ok(true)
            }
        }
        Val::List(items) if !items.is_empty() => {
            let Val::Sym(ctor) = &items[0] else {
                return Ok(false);
            };
            let args = &items[1..];
            let Some((sum, arity)) = vm.variant_ctor(ctor) else {
                return Ok(false);
            };
            if arity != args.len() {
                return Err(Error::new(
                    ErrKind::Arity,
                    format!(
                        "constructor `{}` of {} expects {} argument(s), got {}",
                        ctor,
                        sum,
                        arity,
                        args.len()
                    ),
                ));
            }
            match val {
                Val::List(vals) if vals.len() == args.len() + 1 => {
                    match &vals[0] {
                        Val::Sym(head) if head == ctor => {}
                        _ => return Ok(false),
                    }
                    for (p, v) in args.iter().zip(vals.iter().skip(1)) {
                        if !match_case_pat(vm, p, v, binds)? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                }
                Val::Sym(s) if arity == 0 && s == ctor => Ok(true),
                _ => Ok(false),
            }
        }
        other => Ok(value::val_eq(other, val)),
    }
}

fn lambda_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    if args.len() != 2 {
        return Err(arity_err("lambda", 2, args.len()));
    }
    let params_form = &args[0];
    let params_list = params_form
        .as_list()
        .ok_or_else(|| type_err("lambda", "a parameter list", params_form))?;
    let mut params = Vec::with_capacity(params_list.len());
    for p in params_list {
        match p {
            Val::Sym(s) => params.push(s.clone()),
            other => return Err(type_err("lambda", "symbols as parameters", other)),
        }
    }
    let names: Vec<String> = params.iter().map(|p| p.to_string()).collect();
    let pats: Vec<Pat> = params.iter().cloned().map(Pat::Var).collect();
    let clauses = vec![FnClause {
        params,
        pats,
        variadic: false,
        guard: None,
        body: args[1].clone(),
        // Тело лямбды компилируется тем же компилятором, что и клауза:
        // это делает пайплайн `xs|map(\(x) ...)` быстрым путём VM.
        // Формы типа вложенной лямбды/quote дают Err — откат на дерево.
        code: if vm.vm_disabled {
            None
        } else {
            let macros: Vec<String> = vm.macros.iter().map(|(name, _, _)| name.clone()).collect();
            crate::bytecode::compile(&args[1], &names, &macros, vm)
                .ok()
                .map(std::rc::Rc::new)
        },
    }];
    let tree = Rc::new(build_tree(&clauses));
    Ok(Val::Fn(Rc::new(Closure {
        name: Rc::from("<lambda>"),
        clauses,
        env: env.clone(),
        tree: Some(tree),
    })))
}

fn and_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    let mut last = Val::Bool(true);
    for a in args {
        last = eval(vm, a, env)?;
        if !last.truthy() {
            return Ok(last);
        }
    }
    Ok(last)
}

fn or_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    for a in args {
        let v = eval(vm, a, env)?;
        if v.truthy() {
            return Ok(v);
        }
    }
    Ok(Val::Bool(false))
}

fn caps_form(vm: &mut Vm, args: &[Val]) -> Result<Val, Error> {
    for a in args {
        match a {
            Val::Key(k) => match Cap::from_key(k) {
                Some(c) => vm.allow_cap(c),
                None => {
                    return Err(Error::new(
                        ErrKind::Capability,
                        format!("unknown capability `:{}`", k),
                    )
                    .hint("known: :fs :proc :time :rand :env :net"))
                }
            },
            other => return Err(type_err("caps", "capability keywords like :fs", other)),
        }
    }
    Ok(Val::Nil)
}

fn dbg_form(vm: &mut Vm, args: &[Val], env: &Env) -> Result<Val, Error> {
    if args.len() != 1 {
        return Err(arity_err("dbg", 1, args.len()));
    }
    let v = eval(vm, &args[0], env)?;
    eprintln!("[dbg] {} => {}", args[0], v);
    Ok(v)
}

fn arity_matches(c: &FnClause, n: usize) -> bool {
    if c.variadic {
        n + 1 >= c.pats.len()
    } else {
        n == c.pats.len()
    }
}

/// Flattened bound names in appearance order, duplicates removed — the local
/// layout bytecode expects for a simple head.
fn pat_binding_names(pats: &[Pat]) -> Vec<String> {
    let mut names: Vec<Rc<str>> = Vec::new();
    for p in pats {
        p.bindings(&mut names);
    }
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if !out.iter().any(|s| s == &*n) {
            out.push(n.to_string());
        }
    }
    out
}

/// A head whose slots are distinct plain names can keep the bytecode fast path.
fn pats_simple(pats: &[Pat]) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    for p in pats {
        match p {
            Pat::Var(n) => {
                if seen.iter().any(|s| *s == &**n) {
                    return false;
                }
                seen.push(n);
            }
            _ => return false,
        }
    }
    true
}

fn pat_has_repeat(pats: &[Pat]) -> bool {
    fn walk(p: &Pat, seen: &mut Vec<Rc<str>>) -> bool {
        match p {
            Pat::Wild | Pat::Lit(_) => false,
            Pat::Var(n) => {
                if seen.iter().any(|s| s == n) {
                    true
                } else {
                    seen.push(n.clone());
                    false
                }
            }
            Pat::List(ps, tail) => {
                ps.iter().any(|q| walk(q, seen))
                    || tail.as_ref().map(|t| walk(t, seen)).unwrap_or(false)
            }
            Pat::Map(fields) => {
                let mut rep = false;
                for f in fields {
                    if seen.iter().any(|s| s == f) {
                        rep = true;
                    } else {
                        seen.push(f.clone());
                    }
                }
                rep
            }
            Pat::Or(bs) => bs.iter().any(|b| walk(b, seen)),
            Pat::Ctor(_, args) => args.iter().any(|a| walk(a, seen)),
        }
    }
    let mut seen = Vec::new();
    pats.iter().any(|p| walk(p, &mut seen))
}

/// Bind one pattern against one value. `false` means "this clause does not
/// match" — normal control flow, never an error.
fn bind_pat(env: &Env, pat: &Pat, val: &Val) -> bool {
    match pat {
        Pat::Wild => true,
        Pat::Var(n) => {
            let prev = {
                let b = env.borrow();
                b.vars.get(n).cloned()
            };
            match prev {
                Some(p) => value::val_eq(&p, val),
                None => {
                    value::define_rc(env, n.clone(), val.clone());
                    true
                }
            }
        }
        Pat::Lit(l) => value::val_eq(l, val),
        Pat::List(ps, tail) => {
            let Val::List(items) = val else {
                return false;
            };
            match tail {
                Some(t) => {
                    if items.len() < ps.len() {
                        return false;
                    }
                    for (p, v) in ps.iter().zip(items.iter()) {
                        if !bind_pat(env, p, v) {
                            return false;
                        }
                    }
                    let rest = Val::list(items[ps.len()..].to_vec());
                    bind_pat(env, t, &rest)
                }
                None => {
                    if items.len() != ps.len() {
                        return false;
                    }
                    for (p, v) in ps.iter().zip(items.iter()) {
                        if !bind_pat(env, p, v) {
                            return false;
                        }
                    }
                    true
                }
            }
        }
        Pat::Map(fields) => {
            let Val::Map(pairs) = val else {
                return false;
            };
            for f in fields {
                let key = Val::Key(f.clone());
                let Some((_, v)) = pairs.iter().find(|(k, _)| value::val_eq(k, &key)) else {
                    return false;
                };
                if !bind_pat(env, &Pat::Var(f.clone()), v) {
                    return false;
                }
            }
            true
        }
        Pat::Or(branches) => branches.iter().any(|b| bind_pat(env, b, val)),
        Pat::Ctor(name, args) => {
            if args.is_empty() {
                return match val {
                    Val::Sym(s) => s == name,
                    Val::List(items) => {
                        items.len() == 1 && matches!(&items[0], Val::Sym(s) if s == name)
                    }
                    _ => false,
                };
            }
            let Val::List(items) = val else {
                return false;
            };
            if items.len() != args.len() + 1 {
                return false;
            }
            match &items[0] {
                Val::Sym(head) if head == name => {}
                _ => return false,
            }
            for (pat, v) in args.iter().zip(items.iter().skip(1)) {
                if !bind_pat(env, pat, v) {
                    return false;
                }
            }
            true
        }
    }
}

/// Bind a whole clause head (including variadic tails) into a fresh scope.
fn bind_clause(env: &Env, cl: &FnClause, args: &[Val]) -> bool {
    if cl.variadic {
        let k = cl.pats.len();
        if k == 0 {
            value::define(env, "args", Val::list(args.to_vec()));
            return true;
        }
        let fixed = k - 1;
        if args.len() < fixed {
            return false;
        }
        for i in 0..fixed {
            if !bind_pat(env, &cl.pats[i], &args[i]) {
                return false;
            }
        }
        let rest = Val::list(args[fixed..].to_vec());
        bind_pat(env, &cl.pats[k - 1], &rest)
    } else {
        if args.len() != cl.pats.len() {
            return false;
        }
        for (p, a) in cl.pats.iter().zip(args.iter()) {
            if !bind_pat(env, p, a) {
                return false;
            }
        }
        true
    }
}

// ------------------------------------------------------------------ decision tree
//
// Maranget (2007/2008) matrix → decision tree (docs/RESEARCH-patterns.md §3).
// Dispatch stays in the interpreter; bytecode compiles clause bodies only.

#[derive(Debug, Clone)]
pub enum Ctor {
    Lit(Val),
    /// Empty list `[]` (not `nil`).
    NilList,
    /// Non-empty list: head, tail.
    Cons,
    /// Вариант: имя конструктора и арность.
    Variant(String, usize),
}

#[derive(Debug)]
pub enum Tree {
    Switch {
        col: usize,
        cases: Vec<(Ctor, Box<Tree>)>,
        default: Box<Tree>,
    },
    TestMap {
        col: usize,
        fields: Vec<Rc<str>>,
        then: Box<Tree>,
        else_: Box<Tree>,
    },
    /// Guard / repeated-variable fall-through: if the clause does not apply
    /// (bind fails or guard is false), continue with `else_`.
    Guard {
        clause: usize,
        then: Box<Tree>,
        else_: Box<Tree>,
    },
    Accept(usize),
    Fail,
}

#[derive(Clone)]
enum NPat {
    Wild,
    Lit(Val),
    /// Empty list `[]`.
    Nil,
    Cons(Box<NPat>, Box<NPat>),
    Map(Vec<Rc<str>>),
    Ctor(String, Vec<NPat>),
}

fn npat_alts(p: &Pat) -> Vec<NPat> {
    match p {
        Pat::Wild | Pat::Var(_) => vec![NPat::Wild],
        Pat::Lit(v) => vec![NPat::Lit(v.clone())],
        Pat::Ctor(name, args) => vec![NPat::Ctor(
            name.to_string(),
            args.iter()
                .map(|a| match a {
                    Pat::Wild | Pat::Var(_) => NPat::Wild,
                    Pat::Lit(v) => NPat::Lit(v.clone()),
                    _ => NPat::Wild,
                })
                .collect(),
        )],
        Pat::List(ps, tail) => {
            let mut tail_alts = match tail {
                Some(t) => npat_alts(t),
                None => vec![NPat::Nil],
            };
            for p in ps.iter().rev() {
                let heads = npat_alts(p);
                let mut next = Vec::with_capacity(heads.len() * tail_alts.len());
                for h in &heads {
                    for t in &tail_alts {
                        next.push(NPat::Cons(Box::new(h.clone()), Box::new(t.clone())));
                    }
                }
                tail_alts = next;
            }
            tail_alts
        }
        Pat::Map(fields) => vec![NPat::Map(fields.clone())],
        Pat::Or(bs) => bs.iter().flat_map(npat_alts).collect(),
    }
}

fn clause_rows(pats: &[Pat]) -> Vec<Vec<NPat>> {
    let mut acc = vec![Vec::new()];
    for p in pats {
        let alts = npat_alts(p);
        let mut next = Vec::new();
        for pre in &acc {
            for a in &alts {
                let mut r = pre.clone();
                r.push(a.clone());
                next.push(r);
            }
        }
        acc = next;
    }
    acc
}

#[derive(Clone)]
struct Row {
    pats: Vec<NPat>,
    clause: usize,
    needs_check: bool,
}

fn build_tree(clauses: &[FnClause]) -> Tree {
    let mut rows = Vec::new();
    for (ci, cl) in clauses.iter().enumerate() {
        let needs_check = cl.guard.is_some() || pat_has_repeat(&cl.pats);
        for combo in clause_rows(&cl.pats) {
            rows.push(Row {
                pats: combo,
                clause: ci,
                needs_check,
            });
        }
    }
    let cols = clauses.first().map(|c| c.pats.len()).unwrap_or(0);
    build_rows(&rows, cols)
}

fn npat_head_eq(a: &NPat, b: &NPat) -> bool {
    match (a, b) {
        (NPat::Lit(x), NPat::Lit(y)) => value::val_eq(x, y),
        (NPat::Nil, NPat::Nil) => true,
        (NPat::Cons(_, _), NPat::Cons(_, _)) => true,
        (NPat::Map(x), NPat::Map(y)) => x == y,
        (NPat::Ctor(a, xs), NPat::Ctor(b, ys)) => a == b && xs.len() == ys.len(),
        _ => false,
    }
}

fn build_rows(rows: &[Row], cols: usize) -> Tree {
    if rows.is_empty() {
        return Tree::Fail;
    }
    // 2. the first row of all wildcards decides; guards/repeated vars fall
    // through to the remaining matrix.
    if rows[0].pats.iter().all(|p| matches!(p, NPat::Wild)) {
        let row = &rows[0];
        if row.needs_check {
            return Tree::Guard {
                clause: row.clause,
                then: Box::new(Tree::Accept(row.clause)),
                else_: Box::new(build_rows(&rows[1..], cols)),
            };
        }
        return Tree::Accept(row.clause);
    }
    // 3. Maranget n1: most distinct constructors, fewest wildcards, leftmost.
    let mut best: Option<(usize, usize, usize)> = None;
    for j in 0..cols {
        let mut heads: Vec<&NPat> = Vec::new();
        let mut wilds = 0usize;
        for r in rows {
            match &r.pats[j] {
                NPat::Wild => wilds += 1,
                p => {
                    if !heads.iter().any(|h| npat_head_eq(h, p)) {
                        heads.push(p);
                    }
                }
            }
        }
        if heads.is_empty() {
            continue;
        }
        let score = (heads.len(), usize::MAX - wilds, usize::MAX - j);
        if best.map(|b| score > b).unwrap_or(true) {
            best = Some(score);
        }
    }
    let Some((_, _, inv_j)) = best else {
        return Tree::Fail;
    };
    let j = usize::MAX - inv_j;

    // 5. map patterns in the chosen column → TestMap (one field at a time).
    let has_map = rows.iter().any(|r| matches!(&r.pats[j], NPat::Map(_)));
    if has_map {
        let nonempty = rows.iter().find_map(|r| match &r.pats[j] {
            NPat::Map(f) if !f.is_empty() => Some(f.clone()),
            _ => None,
        });
        let field = nonempty.as_ref().map(|f| f[0].clone());
        let test_fields: Vec<Rc<str>> = field.iter().cloned().collect();
        let mut then_rows = Vec::new();
        let mut else_rows = Vec::new();
        for r in rows {
            match &r.pats[j] {
                NPat::Wild => {
                    then_rows.push(r.clone());
                    else_rows.push(r.clone());
                }
                NPat::Map(g) => match &field {
                    Some(f) => {
                        if g.iter().any(|x| x == f) {
                            let ng: Vec<Rc<str>> = g.iter().filter(|x| *x != f).cloned().collect();
                            let mut nr = r.clone();
                            nr.pats[j] = if ng.is_empty() {
                                NPat::Wild
                            } else {
                                NPat::Map(ng)
                            };
                            then_rows.push(nr);
                        } else {
                            then_rows.push(r.clone());
                            else_rows.push(r.clone());
                        }
                    }
                    None => {
                        // test is "is a Map": Map({}) reduces to Wild
                        let mut nr = r.clone();
                        nr.pats[j] = NPat::Wild;
                        then_rows.push(nr);
                    }
                },
                _ => {
                    // scalars/lists cannot match a map test
                    else_rows.push(r.clone());
                }
            }
        }
        let then_t = build_rows(&then_rows, cols);
        let else_t = build_rows(&else_rows, cols);
        return Tree::TestMap {
            col: j,
            fields: test_fields,
            then: Box::new(then_t),
            else_: Box::new(else_t),
        };
    }

    // 4. Switch over list/literal constructors in column j.
    let mut ctors: Vec<Ctor> = Vec::new();
    for r in rows {
        match &r.pats[j] {
            NPat::Lit(v) => {
                if !ctors
                    .iter()
                    .any(|c| matches!(c, Ctor::Lit(w) if value::val_eq(w, v)))
                {
                    ctors.push(Ctor::Lit(v.clone()));
                }
            }
            NPat::Nil => {
                if !ctors.iter().any(|c| matches!(c, Ctor::NilList)) {
                    ctors.push(Ctor::NilList);
                }
            }
            NPat::Cons(_, _) => {
                if !ctors.iter().any(|c| matches!(c, Ctor::Cons)) {
                    ctors.push(Ctor::Cons);
                }
            }
            NPat::Ctor(name, args) => {
                if !ctors
                    .iter()
                    .any(|c| matches!(c, Ctor::Variant(n, a) if n == name && *a == args.len()))
                {
                    ctors.push(Ctor::Variant(name.clone(), args.len()));
                }
            }
            _ => {}
        }
    }
    let mut cases = Vec::new();
    for c in &ctors {
        let arity = match c {
            Ctor::Cons => 2,
            Ctor::Variant(_, n) => *n,
            _ => 0,
        };
        let mut spec = Vec::new();
        for r in rows {
            let p = &r.pats[j];
            let mut nr = r.clone();
            match (p, c) {
                (NPat::Wild, Ctor::Lit(_)) | (NPat::Wild, Ctor::NilList) => {
                    nr.pats.remove(j);
                    spec.push(nr);
                }
                (NPat::Wild, Ctor::Cons) => {
                    nr.pats[j] = NPat::Wild;
                    nr.pats.insert(j + 1, NPat::Wild);
                    spec.push(nr);
                }
                (NPat::Wild, Ctor::Variant(_, arity)) => {
                    nr.pats.remove(j);
                    for k in 0..*arity {
                        nr.pats.insert(j + k, NPat::Wild);
                    }
                    spec.push(nr);
                }
                (NPat::Ctor(name, args), Ctor::Variant(n, _)) if name == n => {
                    nr.pats.remove(j);
                    for (k, a) in args.iter().enumerate() {
                        nr.pats.insert(j + k, a.clone());
                    }
                    spec.push(nr);
                }
                (NPat::Lit(v), Ctor::Lit(w)) if value::val_eq(v, w) => {
                    nr.pats.remove(j);
                    spec.push(nr);
                }
                (NPat::Nil, Ctor::NilList) => {
                    nr.pats.remove(j);
                    spec.push(nr);
                }
                (NPat::Cons(h, t), Ctor::Cons) => {
                    nr.pats[j] = (**h).clone();
                    nr.pats.insert(j + 1, (**t).clone());
                    spec.push(nr);
                }
                _ => {}
            }
        }
        let sub = build_rows(&spec, cols - 1 + arity);
        cases.push((c.clone(), Box::new(sub)));
    }
    let mut def_rows = Vec::new();
    for r in rows {
        if matches!(&r.pats[j], NPat::Wild) {
            let mut nr = r.clone();
            nr.pats.remove(j);
            def_rows.push(nr);
        }
    }
    let default = build_rows(&def_rows, cols.saturating_sub(1));
    Tree::Switch {
        col: j,
        cases,
        default: Box::new(default),
    }
}

fn run_clause(vm: &mut Vm, cl: &FnClause, args: &[Val], call_env: &Env) -> Result<Val, Error> {
    if vm.in_fallback {
        return eval(vm, &cl.body, call_env);
    }
    match &cl.code {
        Some(code) => match crate::bytecode::run(vm, code, args, call_env) {
            // Макрос или имя, появившееся позже: безопасный откат на дерево.
            // Только Unbound: настоящая E-RUNTIME (error(), встроенная функция)
            // деревом не исправится, а повтор на каждом уровне дал бы 2^d шагов.
            Err(error) if matches!(error.kind, ErrKind::Unbound) => {
                vm.in_fallback = true;
                let out = eval(vm, &cl.body, call_env);
                vm.in_fallback = false;
                out
            }
            other => other,
        },
        None => eval(vm, &cl.body, call_env),
    }
}

/// Специализация строки матрицы под выбранный конструктор: заменить колонку
/// `col` связанными подзначениями. `None` — конструктор не совпал.
fn switch_subjects(ctor: &Ctor, v: &Val, subjects: &[Val], col: usize) -> Option<Vec<Val>> {
    let mut next = subjects.to_vec();
    match (ctor, v) {
        (Ctor::Lit(l), _) if value::val_eq(l, v) => {
            next.remove(col);
        }
        (Ctor::NilList, Val::List(items)) if items.is_empty() => {
            next.remove(col);
        }
        (Ctor::Cons, Val::List(items)) if !items.is_empty() => {
            next.remove(col);
            next.insert(col, items[0].clone());
            next.insert(col + 1, Val::list(items[1..].to_vec()));
        }
        (Ctor::Variant(name, arity), Val::Sym(s)) if *arity == 0 && &**s == name.as_str() => {
            next.remove(col);
        }
        (Ctor::Variant(name, arity), Val::List(items))
            if items.len() == *arity + 1
                && matches!(&items[0], Val::Sym(h) if &**h == name.as_str()) =>
        {
            next.remove(col);
            for (k, item) in items.iter().skip(1).enumerate() {
                next.insert(col + k, item.clone());
            }
        }
        _ => return None,
    }
    Some(next)
}

fn eval_tree(
    vm: &mut Vm,
    c: &Rc<Closure>,
    node: &Tree,
    subjects: &[Val],
    args: &[Val],
) -> Option<Result<Val, Error>> {
    match node {
        Tree::Fail => None,
        Tree::Accept(idx) => {
            let cl = &c.clauses[*idx];
            let call_env = value::Scope::child(Some(c.env.clone()));
            if !bind_clause(&call_env, cl, args) {
                return None;
            }
            Some(run_clause(vm, cl, args, &call_env))
        }
        Tree::Guard {
            clause,
            then,
            else_,
        } => {
            let cl = &c.clauses[*clause];
            let call_env = value::Scope::child(Some(c.env.clone()));
            if !bind_clause(&call_env, cl, args) {
                return eval_tree(vm, c, else_, subjects, args);
            }
            if let Some(g) = &cl.guard {
                match eval(vm, g, &call_env) {
                    Ok(v) if !v.truthy() => return eval_tree(vm, c, else_, subjects, args),
                    Ok(_) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
            eval_tree(vm, c, then, subjects, args)
        }
        Tree::TestMap {
            col,
            fields,
            then,
            else_,
        } => {
            let ok = match subjects.get(*col) {
                Some(Val::Map(pairs)) => fields.iter().all(|f| {
                    let key = Val::Key(f.clone());
                    pairs.iter().any(|(k, _)| value::val_eq(k, &key))
                }),
                _ => false,
            };
            if ok {
                eval_tree(vm, c, then, subjects, args)
            } else {
                eval_tree(vm, c, else_, subjects, args)
            }
        }
        Tree::Switch {
            col,
            cases,
            default,
        } => {
            let Some(v) = subjects.get(*col) else {
                return eval_tree(vm, c, default, subjects, args);
            };
            for (ctor, sub) in cases {
                if let Some(next) = switch_subjects(ctor, v, subjects, *col) {
                    return eval_tree(vm, c, sub, &next, args);
                }
            }
            let mut next = subjects.to_vec();
            if *col < next.len() {
                next.remove(*col);
            }
            eval_tree(vm, c, default, &next, args)
        }
    }
}

/// Раскрытие шаблона: `(unquote name)` заменяется формой аргумента.
/// Вложенная квазицитата не поддерживается — это названная граница.
pub fn expand(template: &Val, bindings: &[(String, Val)]) -> Result<Val, Error> {
    match template {
        Val::List(items) if !items.is_empty() => {
            if let Val::Sym(head) = &items[0] {
                if &**head == "unquote" {
                    let Some(form) = items.get(1) else {
                        return Err(Error::new(ErrKind::Read, "`unquote` без формы".to_string())
                            .hint("write `,name`"));
                    };
                    let Val::Sym(target) = form else {
                        return Err(Error::new(
                            ErrKind::Read,
                            "`unquote` принимает только имя параметра макроса".to_string(),
                        )
                        .hint("`,x` — где x объявлен в параметрах macro"));
                    };
                    return match bindings.iter().find(|(name, _)| name == &**target) {
                        Some((_, value)) => Ok(value.clone()),
                        None => Err(Error::new(
                            ErrKind::Unbound,
                            format!("`unquote` неизвестного параметра `{}`", target),
                        )
                        .hint("параметр должен быть объявлен в macro str(x) = ...")),
                    };
                }
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items.iter() {
                out.push(expand(item, bindings)?);
            }
            Ok(Val::list(out))
        }
        other => Ok(other.clone()),
    }
}

/// Клауза «быстрой формы»: одна, без охраны, не variadic, арность совпала,
/// тело уже в байткоде. Параметры VM берёт из среза `args` (Instr::Local),
/// глобали — по цепочке окружения замыкания, поэтому Scope::child +
/// bind_params на каждый вызов не нужны.
fn fast_clause(c: &Closure, argc: usize) -> Option<&FnClause> {
    if c.clauses.len() != 1 {
        return None;
    }
    let cl = &c.clauses[0];
    let fast = cl.guard.is_none()
        && !cl.variadic
        && cl.pats.len() == argc
        && pats_simple(&cl.pats)
        && cl.code.is_some();
    fast.then_some(cl)
}

/// Исполнить клаузу быстрой формы — общий код `apply` и HOF-моста map/filter/
/// reduce (PERF §6.1). Откат на полное дерево при Unbound/Runtime (макрос или
/// имя, появившееся позже) — как в общем пути ниже.
fn call_fast(vm: &mut Vm, c: &Rc<Closure>, cl: &FnClause, args: &[Val]) -> Result<Val, Error> {
    let code = cl.code.as_ref().unwrap();
    if vm.depth >= vm.max_depth.min(vm.stack_ceiling) {
        let ceiling = vm.max_depth.min(vm.stack_ceiling);
        let why = if vm.max_depth > vm.stack_ceiling {
            format!(
                "stack ceiling {} (raise it with `--stack-mb`)",
                vm.stack_ceiling
            )
        } else {
            format!("--max-depth {}", vm.max_depth)
        };
        return Err(Error::new(
            ErrKind::Depth,
            format!("recursion depth {} exceeded ({})", ceiling, why),
        )
        .hint("rewrite with an accumulator, or raise `--max-depth` / `--stack-mb`"));
    }
    vm.depth += 1;
    if vm.trace {
        eprintln!(
            "{}{}/{}",
            "  ".repeat(vm.depth as usize),
            c.name,
            args.len()
        );
    }
    if vm.in_fallback {
        let call_env = value::Scope::child(Some(c.env.clone()));
        bind_clause(&call_env, cl, args);
        let out = eval(vm, &cl.body, &call_env);
        vm.depth -= 1;
        return out;
    }
    let r = crate::bytecode::run(vm, code, args, &c.env);
    vm.depth -= 1;
    match r {
        Err(error) if matches!(error.kind, ErrKind::Unbound) => {
            let call_env = value::Scope::child(Some(c.env.clone()));
            bind_clause(&call_env, cl, args);
            vm.in_fallback = true;
            let out = eval(vm, &cl.body, &call_env);
            vm.in_fallback = false;
            out
        }
        other => other,
    }
}

pub fn apply(vm: &mut Vm, f: Val, args: Vec<Val>, env: &Env) -> Result<Val, Error> {
    match f {
        Val::Fn(c) => {
            // W4 `--assert`: контракт проверяется на каждом вызове (Eiffel
            // pre/post). Контракт отключает быстрый путь: иначе проверка
            // потерялась бы на горячей форме.
            let contract: Option<ContractSpec> = if vm.assert_mode != 0 {
                vm.contracts.get(c.name.as_ref()).cloned()
            } else {
                None
            };
            if let Some(ct) = &contract {
                if vm.assert_mode & 1 != 0 {
                    check_contract(vm, &c, ct, &args, None)?;
                }
            }
            // Быстрый путь вызова: ровно одна клауза, без охраны, не variadic,
            // арность совпала, тело уже в байткоде.
            if contract.is_none() {
                if let Some(cl) = fast_clause(&c, args.len()) {
                    return call_fast(vm, &c, cl, &args);
                }
            }
            if vm.depth >= vm.max_depth.min(vm.stack_ceiling) {
                let ceiling = vm.max_depth.min(vm.stack_ceiling);
                let why = if vm.max_depth > vm.stack_ceiling {
                    format!(
                        "stack ceiling {} (raise it with `--stack-mb`)",
                        vm.stack_ceiling
                    )
                } else {
                    format!("--max-depth {}", vm.max_depth)
                };
                return Err(Error::new(
                    ErrKind::Depth,
                    format!("recursion depth {} exceeded ({})", ceiling, why),
                )
                .hint("rewrite with an accumulator, or raise `--max-depth` / `--stack-mb`"));
            }
            vm.depth += 1;
            if vm.trace {
                eprintln!(
                    "{}{}/{}",
                    "  ".repeat(vm.depth as usize),
                    c.name,
                    args.len()
                );
            }
            let result: Option<Result<Val, Error>> = match &c.tree {
                Some(tree) => eval_tree(vm, &c, tree, &args, &args),
                None => {
                    // Fallback linear guard dispatch (kept for safety).
                    let mut res: Option<Result<Val, Error>> = None;
                    for cl in c.clauses.iter() {
                        if !arity_matches(cl, args.len()) {
                            continue;
                        }
                        let call_env = value::Scope::child(Some(c.env.clone()));
                        if !bind_clause(&call_env, cl, &args) {
                            continue;
                        }
                        if let Some(g) = &cl.guard {
                            match eval(vm, g, &call_env) {
                                Ok(v) if !v.truthy() => continue,
                                Ok(_) => {}
                                Err(e) => {
                                    res = Some(Err(e));
                                    break;
                                }
                            }
                        }
                        res = Some(run_clause(vm, cl, &args, &call_env));
                        break;
                    }
                    res
                }
            };
            vm.depth -= 1;
            let out = match result {
                Some(r) => r,
                None => Err(Error::new(
                    ErrKind::Arity,
                    format!(
                        "no clause of `{}` matched {} argument(s)",
                        c.name,
                        args.len()
                    ),
                )
                .hint("add a clause for this arity, or a fallback clause without a guard")),
            };
            if let Some(ct) = &contract {
                if vm.assert_mode & 2 != 0 {
                    if let Ok(v) = &out {
                        check_contract(vm, &c, ct, &args, Some(v))?;
                    }
                }
            }
            out
        }
        Val::Builtin(i) => {
            let def = &BUILTINS[i];
            if let Some(want) = def.arity {
                if args.len() != want as usize {
                    return Err(arity_err(def.name, want as usize, args.len()));
                }
            }
            if let Some(err) = vm.cap_denial(def) {
                return Err(err);
            }
            call_builtin_charged(vm, def.name, &args, env)
        }
        other => Err(Error::new(
            ErrKind::Type,
            format!("not callable: {} ({})", other, other.type_name()),
        )
        .hint("the head of a call must be a function")),
    }
}

/// W4 `--assert`: проверить `needs` (`result = None`) или `ensures`
/// (`result = Some`) на конкретном вызове. Нарушение — E-ASSERT (не ловится
/// `attempt`/`try`: контракт — не исключение, а отказ дисциплины).
fn check_contract(
    vm: &mut Vm,
    c: &Rc<Closure>,
    ct: &ContractSpec,
    args: &[Val],
    result: Option<&Val>,
) -> Result<(), Error> {
    let (expr, is_post) = match (result.is_none(), &ct.needs, &ct.ensures) {
        (true, Some(n), _) => (n, false),
        (false, _, Some(e)) => (e, true),
        _ => return Ok(()),
    };
    let chk = value::Scope::child(Some(c.env.clone()));
    for (i, p) in ct.params.iter().enumerate() {
        if p != "_" {
            if let Some(v) = args.get(i) {
                value::define(&chk, p, v.clone());
            }
        }
    }
    if let Some(r) = result {
        value::define(&chk, "result", r.clone());
    }
    let ok = eval(vm, expr, &chk)?.truthy();
    if ok {
        return Ok(());
    }
    let call = render_call(&c.name, args);
    let text = crate::fmt::render_expr(expr);
    let msg = if is_post {
        format!(
            "`{}` violated its contract: ensures `{}` failed for {} = {}",
            c.name,
            text,
            call,
            result.map(|r| r.render()).unwrap_or_default()
        )
    } else {
        format!(
            "`{}` violated its contract: needs `{}` failed for {}",
            c.name, text, call
        )
    };
    Err(Error::new(ErrKind::Assert, msg).hint(if is_post {
        "the body must return a value satisfying `ensures`, or relax the contract"
    } else {
        "call it only with arguments satisfying `needs`, or relax the contract"
    }))
}

fn render_call(name: &str, args: &[Val]) -> String {
    let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    format!("{}({})", name, parts.join(" "))
}

fn all_ints(args: &[Val]) -> bool {
    args.iter().all(|v| matches!(v, Val::Int(_)))
}

fn need_num(who: &str, v: &Val) -> Result<f64, Error> {
    v.as_f64().ok_or_else(|| type_err(who, "a number", v))
}

fn need_int(who: &str, v: &Val) -> Result<i64, Error> {
    v.as_i64().ok_or_else(|| type_err(who, "an integer", v))
}

fn need_list<'a>(who: &str, v: &'a Val) -> Result<&'a [Val], Error> {
    v.as_list().ok_or_else(|| type_err(who, "a list", v))
}

fn need_str<'a>(who: &str, v: &'a Val) -> Result<&'a str, Error> {
    v.as_str().ok_or_else(|| type_err(who, "a string", v))
}

fn need_map<'a>(who: &str, v: &'a Val) -> Result<&'a [(Val, Val)], Error> {
    v.as_map().ok_or_else(|| type_err(who, "a dict", v))
}

/// Errors a program may handle. Capability denials and execution budgets are
/// deliberately *not* catchable: an agent must not be able to `try` its way
/// past the sandbox or past a fuel limit.
fn catchable(e: &Error) -> bool {
    matches!(
        e.kind,
        ErrKind::Runtime | ErrKind::Type | ErrKind::Arity | ErrKind::Unbound | ErrKind::Io
    )
}

/// Printing must never abort a script: when stdout is a closed pipe (`| head`),
/// the write fails and we keep going, like every shell tool does.
fn write_out(s: &str) {
    use std::io::Write;
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = lock.write_all(s.as_bytes());
    let _ = lock.flush();
}

/// Число из значения — общий помощник для min/max/round/slice.
/// Сколько кадров гарантирует текущий размер стека (см. `--stack-mb`).
///
/// 480 кадров/МБ — это release-кадры (~2 КБ). В debug-сборке кадры
/// интерпретатора в ~8 раз толще, а `BREV_STACK_MB_EFFECTIVE` описывает поток
/// CLI, а не тест-поток libtest: без занижения потолка `E-DEPTH` приходит
/// ПОСЛЕ переполнения нативного стека, и процесс умирает вместо чистой ошибки.
/// Замер (debug, 32 МБ воркер): переполнение между 1600 и 3200 уровнями.
fn stack_ceiling_for() -> u32 {
    let mb: u32 = std::env::var("BREV_STACK_MB_EFFECTIVE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(32);
    if cfg!(debug_assertions) {
        return mb.saturating_mul(8).min(256);
    }
    mb.saturating_mul(480)
}

fn num_of(value: &Val) -> Result<f64, Error> {
    match value {
        Val::Int(number) => Ok(*number as f64),
        Val::Flt(number) => Ok(*number),
        other => Err(Error::new(
            ErrKind::Type,
            format!("ожидалось число, получили {:?}", other),
        )),
    }
}

/// Вызов встроенной функции по индексу таблицы — для байткод-VM.
/// Семантика та же, что у интерпретатора: одна реализация на два пути.
pub(crate) fn call_builtin_public(
    vm: &mut Vm,
    index: usize,
    args: Vec<Val>,
    env: &Env,
) -> Result<Val, Error> {
    let def = crate::builtins::BUILTINS.get(index).ok_or_else(|| {
        Error::new(
            ErrKind::Runtime,
            format!("нет встроенной функции #{}", index),
        )
    })?;
    // Арность — как в дереве (`apply` проверяет то же самое): без проверки
    // `f(x) = nth(1).` падало паникой индекса вместо чистой ошибки Arity.
    if let Some(want) = def.arity {
        if args.len() != want as usize {
            return Err(arity_err(def.name, want as usize, args.len()));
        }
    }
    // Гейт capability обязателен на пути байткода: `Instr::Builtin` шёл мимо
    // проверки в `apply`, и `f(x) = now().` исполнялся без `caps(:time)`.
    // Замер (7 пар, вперемешку): проверка не стоит ничего (~1 мс на 200k вызовов).
    if let Some(err) = vm.cap_denial(def) {
        return Err(err);
    }
    let name = def.name;
    let value = call_builtin(vm, name, &args, env)?;
    if charges_result(name) {
        vm.charge_value(&value)?;
    }
    Ok(value)
}

/// Lookups and predicates return values that already exist (strings, map
/// values, shared AST nodes) or booleans; charging them as fresh allocations
/// made read-heavy code consume the budget for memory it never allocated.
pub(crate) fn charges_result(name: &str) -> bool {
    !matches!(
        name,
        "get"
            | "nth"
            | "has"
            | "contains?"
            | "starts?"
            | "ends?"
            | "matches?"
            | "len"
            | "is"
            | "="
            | "<"
            | ">"
            | "<="
            | ">="
            | "eq"
            | "lt"
            | "gt"
            | "le"
            | "ge"
            | "not"
            | "exists?"
            | "is_dir?"
            | "is_file?"
            | "type"
    )
}

/// Суперинструкции вызывают встроенную функцию ровно с двумя аргументами,
/// собранными в стеке — без `split_off` и аллокации вектора на вызов.
pub(crate) fn call_builtin_pair(
    vm: &mut Vm,
    index: usize,
    a: Val,
    b: Val,
    env: &Env,
) -> Result<Val, Error> {
    let def = crate::builtins::BUILTINS.get(index).ok_or_else(|| {
        Error::new(
            ErrKind::Runtime,
            format!("нет встроенной функции #{}", index),
        )
    })?;
    if let Some(want) = def.arity {
        if want != 2 {
            return Err(arity_err(def.name, want as usize, 2));
        }
    }
    if let Some(err) = vm.cap_denial(def) {
        return Err(err);
    }
    let value = call_builtin(vm, def.name, &[a, b], env)?;
    if charges_result(def.name) {
        vm.charge_value(&value)?;
    }
    Ok(value)
}

fn call_builtin_charged(vm: &mut Vm, name: &str, args: &[Val], env: &Env) -> Result<Val, Error> {
    let value = call_builtin(vm, name, args, env)?;
    if charges_result(name) {
        vm.charge_value(&value)?;
    }
    Ok(value)
}

fn call_builtin(vm: &mut Vm, name: &str, args: &[Val], env: &Env) -> Result<Val, Error> {
    // Named aliases of the infix operators: `add`/`sub`/… are the same
    // functions, reachable as values (e.g. `reduce(add 0 xs)`).
    let name = match name {
        "add" => "+",
        "sub" => "-",
        "mul" => "*",
        "div" => "/",
        "mod" => "%",
        "eq" => "=",
        "lt" => "<",
        "gt" => ">",
        "le" => "<=",
        "ge" => ">=",
        other => other,
    };
    match name {
        "+" => {
            // Strings concatenate: in a glue language `"a" + b` is not a typo.
            if !args.is_empty() && args.iter().all(|v| matches!(v, Val::Str(_))) {
                // W7: charge before building so a doubling loop (`s = s + s`)
                // hits E-LIMIT before it asks the allocator for the big buffer.
                let mut total: u64 = 0;
                for a in args {
                    if let Val::Str(x) = a {
                        total = total.saturating_add(x.len() as u64);
                    }
                }
                vm.check_alloc(total)?;
                let mut s = String::new();
                for a in args {
                    if let Val::Str(x) = a {
                        s.push_str(x);
                    }
                }
                return Ok(Val::string(s));
            }
            if all_ints(&args) {
                let mut acc: i64 = 0;
                for a in args {
                    acc = acc
                        .checked_add(a.as_i64().unwrap_or(0))
                        .ok_or_else(|| Error::new(ErrKind::Runtime, "integer overflow in `+`"))?;
                }
                Ok(Val::Int(acc))
            } else {
                let mut acc = 0.0;
                for a in args {
                    acc += need_num("+", a)?;
                }
                Ok(Val::Flt(acc))
            }
        }
        "-" => {
            if args.is_empty() {
                return Err(arity_err("-", 1, 0));
            }
            if all_ints(&args) {
                if args.len() == 1 {
                    return Ok(Val::Int(-need_int("-", &args[0])?));
                }
                let mut acc = need_int("-", &args[0])?;
                for a in &args[1..] {
                    acc = acc
                        .checked_sub(need_int("-", a)?)
                        .ok_or_else(|| Error::new(ErrKind::Runtime, "integer overflow in `-`"))?;
                }
                Ok(Val::Int(acc))
            } else if args.len() == 1 {
                Ok(Val::Flt(-need_num("-", &args[0])?))
            } else {
                let mut acc = need_num("-", &args[0])?;
                for a in &args[1..] {
                    acc -= need_num("-", a)?;
                }
                Ok(Val::Flt(acc))
            }
        }
        "*" => {
            if all_ints(&args) {
                let mut acc: i64 = 1;
                for a in args {
                    acc = acc
                        .checked_mul(a.as_i64().unwrap_or(1))
                        .ok_or_else(|| Error::new(ErrKind::Runtime, "integer overflow in `*`"))?;
                }
                Ok(Val::Int(acc))
            } else {
                let mut acc = 1.0;
                for a in args {
                    acc *= need_num("*", a)?;
                }
                Ok(Val::Flt(acc))
            }
        }
        "/" => {
            if all_ints(&args) {
                let b = need_int("/", &args[1])?;
                if b == 0 {
                    return Err(Error::new(ErrKind::Runtime, "division by zero")
                        .hint("guard the divisor: if d = 0 then ... else a / d"));
                }
                Ok(Val::Int(need_int("/", &args[0])? / b))
            } else {
                let b = need_num("/", &args[1])?;
                if b == 0.0 {
                    return Err(Error::new(ErrKind::Runtime, "division by zero"));
                }
                Ok(Val::Flt(need_num("/", &args[0])? / b))
            }
        }
        "%" => {
            if all_ints(&args) {
                let b = need_int("%", &args[1])?;
                if b == 0 {
                    return Err(Error::new(ErrKind::Runtime, "modulo by zero"));
                }
                Ok(Val::Int(need_int("%", &args[0])? % b))
            } else {
                let b = need_num("%", &args[1])?;
                if b == 0.0 {
                    return Err(Error::new(ErrKind::Runtime, "modulo by zero"));
                }
                Ok(Val::Flt(need_num("%", &args[0])? % b))
            }
        }
        "=" => Ok(Val::Bool(value::val_eq(&args[0], &args[1]))),
        "<" | ">" | "<=" | ">=" => {
            let ord = match (&args[0], &args[1]) {
                (Val::Str(a), Val::Str(b)) => Some(a.cmp(b)),
                _ => {
                    let a = need_num(name, &args[0])?;
                    let b = need_num(name, &args[1])?;
                    a.partial_cmp(&b)
                }
            }
            .ok_or_else(|| {
                Error::new(
                    ErrKind::Type,
                    format!("`{}` cannot compare these values", name),
                )
            })?;
            let r = match name {
                "<" => ord.is_lt(),
                ">" => ord.is_gt(),
                "<=" => ord.is_le(),
                _ => ord.is_ge(),
            };
            Ok(Val::Bool(r))
        }
        "not" => Ok(Val::Bool(!args[0].truthy())),
        "list" => Ok(Val::list(args.to_vec())),
        "len" => match &args[0] {
            Val::List(v) => Ok(Val::Int(v.len() as i64)),
            Val::Map(m) => Ok(Val::Int(m.len() as i64)),
            Val::Str(s) => Ok(Val::Int(s.chars().count() as i64)),
            other => Err(type_err("len", "a list, dict or string", other)),
        },
        "nth" => {
            let items = need_list("nth", &args[0])?;
            let i = need_int("nth", &args[1])?;
            if i < 0 || i as usize >= items.len() {
                return Err(Error::new(
                    ErrKind::Runtime,
                    format!("index {} out of range (len {})", i, items.len()),
                )
                .hint("check bounds with `len` first"));
            }
            Ok(items[i as usize].clone())
        }
        "push" => {
            let base = need_list("push", &args[0])?;
            vm.check_alloc(((base.len() as u64) + 1) * std::mem::size_of::<Val>() as u64)?;
            let mut items = base.to_vec();
            items.push(args[1].clone());
            Ok(Val::list(items))
        }
        "cons" => {
            let tail = need_list("cons", &args[1])?;
            vm.check_alloc(((tail.len() as u64) + 1) * std::mem::size_of::<Val>() as u64)?;
            let mut items = Vec::with_capacity(tail.len() + 1);
            items.push(args[0].clone());
            items.extend_from_slice(tail);
            Ok(Val::list(items))
        }
        "concat" => {
            let a = need_list("concat", &args[0])?;
            let b = need_list("concat", &args[1])?;
            vm.check_alloc(
                ((a.len() as u64) + (b.len() as u64)) * std::mem::size_of::<Val>() as u64,
            )?;
            let mut out = Vec::with_capacity(a.len() + b.len());
            out.extend_from_slice(a);
            out.extend_from_slice(b);
            Ok(Val::list(out))
        }
        "rev" => match &args[0] {
            Val::List(v) => {
                let mut out = v.as_ref().clone();
                out.reverse();
                Ok(Val::list(out))
            }
            Val::Str(s) => Ok(Val::string(s.chars().rev().collect::<String>())),
            other => Err(type_err("rev", "a list or string", other)),
        },
        "range" => {
            let a = need_int("range", &args[0])?;
            let b = need_int("range", &args[1])?;
            if b <= a {
                return Ok(Val::list(Vec::new()));
            }
            let n = (b - a) as usize;
            if n > 10_000_000 {
                return Err(Error::new(
                    ErrKind::Runtime,
                    format!("range of {} elements exceeds the 10M guard", n),
                )
                .hint("build big sequences with recursion and an accumulator"));
            }
            vm.check_alloc((n as u64) * std::mem::size_of::<Val>() as u64)?;
            Ok(Val::list((a..b).map(Val::Int).collect()))
        }
        "map" => {
            let f = args[0].clone();
            let items = need_list("map", &args[1])?;
            vm.check_alloc((items.len() as u64) * std::mem::size_of::<Val>() as u64)?;
            let items = items.to_vec();
            let mut out = Vec::with_capacity(items.len());
            // HOF-мост без Vec на элемент (PERF §6.1): для быстрой формы замыкания
            // аргументы едут в одном переиспользуемом буфере на весь конвейер.
            if let Val::Fn(c) = &f {
                if vm.assert_mode == 0 {
                    if let Some(cl) = fast_clause(c, 1) {
                        let mut buf: Vec<Val> = Vec::with_capacity(1);
                        for it in items {
                            buf.clear();
                            buf.push(it);
                            out.push(call_fast(vm, c, cl, &buf)?);
                        }
                        return Ok(Val::list(out));
                    }
                }
            }
            for it in items {
                out.push(apply(vm, f.clone(), vec![it], env)?);
            }
            Ok(Val::list(out))
        }
        "filter" => {
            let f = args[0].clone();
            let items = need_list("filter", &args[1])?;
            vm.check_alloc((items.len() as u64) * std::mem::size_of::<Val>() as u64)?;
            let items = items.to_vec();
            let mut out = Vec::new();
            if let Val::Fn(c) = &f {
                if vm.assert_mode == 0 {
                    if let Some(cl) = fast_clause(c, 1) {
                        let mut buf: Vec<Val> = Vec::with_capacity(1);
                        for it in items {
                            buf.clear();
                            buf.push(it.clone());
                            if call_fast(vm, c, cl, &buf)?.truthy() {
                                out.push(it);
                            }
                        }
                        return Ok(Val::list(out));
                    }
                }
            }
            for it in items {
                let keep = apply(vm, f.clone(), vec![it.clone()], env)?;
                if keep.truthy() {
                    out.push(it);
                }
            }
            Ok(Val::list(out))
        }
        "reduce" => {
            let f = args[0].clone();
            let mut acc = args[1].clone();
            let items = need_list("reduce", &args[2])?.to_vec();
            if let Val::Fn(c) = &f {
                if vm.assert_mode == 0 {
                    if let Some(cl) = fast_clause(c, 2) {
                        let mut buf: Vec<Val> = Vec::with_capacity(2);
                        for it in items {
                            buf.clear();
                            buf.push(acc.clone());
                            buf.push(it);
                            acc = call_fast(vm, c, cl, &buf)?;
                        }
                        return Ok(acc);
                    }
                }
            }
            for it in items {
                acc = apply(vm, f.clone(), vec![acc, it], env)?;
            }
            Ok(acc)
        }
        "dict" => {
            if args.len() % 2 != 0 {
                return Err(Error::new(
                    ErrKind::Arity,
                    "`dict` needs an even number of arguments (key value pairs)",
                )
                .hint("dict(\"a\" 1 \"b\" 2)"));
            }
            let mut pairs: Vec<(Val, Val)> = Vec::new();
            for i in (0..args.len()).step_by(2) {
                let k = args[i].clone();
                let v = args[i + 1].clone();
                match pairs.iter().position(|(k2, _)| value::val_eq(k2, &k)) {
                    Some(p) => pairs[p].1 = v, // last duplicate wins
                    None => pairs.push((k, v)),
                }
            }
            Ok(Val::map(pairs))
        }
        "get" => {
            let m = need_map("get", &args[1])?;
            Ok(m.iter()
                .find(|(k, _)| value::val_eq(k, &args[0]))
                .map(|(_, v)| v.clone())
                .unwrap_or(Val::Nil))
        }
        "has" => Ok(Val::Bool(
            need_map("has", &args[1])?
                .iter()
                .any(|(k, _)| value::val_eq(k, &args[0])),
        )),
        "set" => {
            let mut pairs = need_map("set", &args[2])?.to_vec();
            match pairs.iter().position(|(k, _)| value::val_eq(k, &args[0])) {
                Some(p) => pairs[p].1 = args[1].clone(),
                None => pairs.push((args[0].clone(), args[1].clone())),
            }
            Ok(Val::map(pairs))
        }
        "del" => {
            let pairs: Vec<(Val, Val)> = need_map("del", &args[1])?
                .iter()
                .filter(|(k, _)| !value::val_eq(k, &args[0]))
                .cloned()
                .collect();
            Ok(Val::map(pairs))
        }
        "keys" => Ok(Val::list(
            need_map("keys", &args[0])?
                .iter()
                .map(|(k, _)| k.clone())
                .collect(),
        )),
        "vals" => Ok(Val::list(
            need_map("vals", &args[0])?
                .iter()
                .map(|(_, v)| v.clone())
                .collect(),
        )),
        "json_parse" => {
            let s = need_str("json_parse", &args[0])?;
            crate::json::parse(s)
        }
        "json_print" => Ok(Val::string(crate::json::print(&args[0]))),
        "attempt" => {
            let f = args[0].clone();
            match apply(vm, f, Vec::new(), env) {
                Ok(v) => Ok(Val::map(vec![(Val::string("ok"), v)])),
                Err(e) if catchable(&e) => Ok(Val::map(vec![
                    (Val::string("err"), Val::string(e.msg.clone())),
                    (Val::string("code"), Val::string(e.kind.code())),
                ])),
                Err(e) => Err(e),
            }
        }
        "try" => {
            let f = args[0].clone();
            let handler = args[1].clone();
            match apply(vm, f, Vec::new(), env) {
                Ok(v) => Ok(v),
                Err(e) if catchable(&e) => {
                    let msg = format!("{}: {}", e.kind.code(), e.msg);
                    apply(vm, handler, vec![Val::string(msg)], env)
                }
                Err(e) => Err(e),
            }
        }
        "exec" => {
            if args.is_empty() {
                return Err(arity_err("exec", 1, 0).hint("exec(\"prog\" \"arg\" ...)"));
            }
            let prog = need_str("exec", &args[0])?.to_string();
            let mut extra: Vec<String> = Vec::new();
            for a in &args[1..] {
                extra.push(need_str("exec", a)?.to_string());
            }
            if let Some(host) = vm.host {
                return match host.proc_exec(&prog, &extra) {
                    Ok(o) => Ok(Val::map(vec![
                        (Val::string("code"), Val::Int(o.code)),
                        (
                            Val::string("out"),
                            Val::string(String::from_utf8_lossy(&o.out).into_owned()),
                        ),
                        (
                            Val::string("err"),
                            Val::string(String::from_utf8_lossy(&o.err).into_owned()),
                        ),
                    ])),
                    Err(HookError::Missing(hook)) => Err(effect_error(
                        Cap::Proc,
                        "exec",
                        &prog,
                        HookError::Missing(hook),
                    )),
                    // Spawn failure is a value, exactly like the native path.
                    Err(e) => Ok(Val::map(vec![
                        (Val::string("code"), Val::Int(-1)),
                        (Val::string("out"), Val::string("")),
                        (
                            Val::string("err"),
                            Val::string(format!("exec {:?} failed: {}", prog, e.message())),
                        ),
                    ])),
                };
            }
            let mut cmd = std::process::Command::new(&prog);
            for a in &extra {
                cmd.arg(a);
            }
            match cmd.output() {
                Ok(o) => {
                    let code = o.status.code().unwrap_or(-1) as i64;
                    Ok(Val::map(vec![
                        (Val::string("code"), Val::Int(code)),
                        (
                            Val::string("out"),
                            Val::string(String::from_utf8_lossy(&o.stdout).into_owned()),
                        ),
                        (
                            Val::string("err"),
                            Val::string(String::from_utf8_lossy(&o.stderr).into_owned()),
                        ),
                    ]))
                }
                Err(e) => Ok(Val::map(vec![
                    (Val::string("code"), Val::Int(-1)),
                    (Val::string("out"), Val::string("")),
                    (
                        Val::string("err"),
                        Val::string(format!("exec {:?} failed: {}", prog, e)),
                    ),
                ])),
            }
        }
        "str" => {
            let mut s = String::new();
            for a in args {
                s.push_str(&a.render());
            }
            Ok(Val::string(s))
        }
        "join" => {
            // collection last, so `xs|join(", ")` reads left to right
            let sep = need_str("join", &args[0])?;
            let items = need_list("join", &args[1])?;
            let parts: Vec<String> = items.iter().map(|v| v.render()).collect();
            Ok(Val::string(parts.join(sep)))
        }
        "split" => {
            // collection last: `s|split(",")`
            let sep = need_str("split", &args[0])?;
            let s = need_str("split", &args[1])?;
            let parts: Vec<Val> = if sep.is_empty() {
                s.chars().map(|c| Val::string(c.to_string())).collect()
            } else {
                s.split(sep).map(Val::string).collect()
            };
            Ok(Val::list(parts))
        }
        "upper" => Ok(Val::string(need_str("upper", &args[0])?.to_uppercase())),
        "lower" => Ok(Val::string(need_str("lower", &args[0])?.to_lowercase())),
        "trim" => Ok(Val::string(need_str("trim", &args[0])?.trim())),
        "prn" => {
            let parts: Vec<String> = args.iter().map(|v| v.to_string()).collect();
            write_out(&format!("{}\n", parts.join(" ")));
            Ok(Val::Nil)
        }
        "println" => {
            let parts: Vec<String> = args.iter().map(|v| v.render()).collect();
            write_out(&format!("{}\n", parts.join(" ")));
            Ok(Val::Nil)
        }
        "print" => {
            write_out(&args[0].render());
            Ok(Val::Nil)
        }
        "type" => Ok(Val::string(args[0].type_name())),
        "is" => {
            let Val::Key(t) = &args[1] else {
                return Err(Error::new(
                    ErrKind::Type,
                    "`is` expects a type keyword as the second argument",
                )
                .hint("`x is int` (parsed as is(x :int)), or is(x :list)"));
            };
            let yes = match &**t {
                "int" => matches!(args[0], Val::Int(_)),
                "nat" => matches!(args[0], Val::Int(i) if i >= 0),
                "pos" => matches!(args[0], Val::Int(i) if i > 0),
                "float" => matches!(args[0], Val::Flt(_)),
                "num" => matches!(args[0], Val::Int(_) | Val::Flt(_)),
                "str" => matches!(args[0], Val::Str(_)),
                "bool" => matches!(args[0], Val::Bool(_)),
                "nil" => matches!(args[0], Val::Nil),
                "list" => matches!(args[0], Val::List(_)),
                "map" => matches!(args[0], Val::Map(_)),
                "key" => matches!(args[0], Val::Key(_)),
                "sym" => matches!(args[0], Val::Sym(_)),
                "fn" => matches!(args[0], Val::Fn(_) | Val::Builtin(_)),
                other => {
                    return Err(Error::new(
                        ErrKind::Type,
                        format!("unknown type predicate `:{}`", other),
                    )
                    .hint("known: int nat pos float num str bool nil list map key sym fn"))
                }
            };
            Ok(Val::Bool(yes))
        }
        "eval" => {
            let form = args[0].clone();
            eval(vm, &form, env)
        }
        "int" => match &args[0] {
            Val::Int(i) => Ok(Val::Int(*i)),
            Val::Flt(f) => Ok(Val::Int(*f as i64)),
            Val::Str(s) => s.trim().parse::<i64>().map(Val::Int).map_err(|_| {
                Error::new(ErrKind::Type, format!("`int`: cannot parse {:?}", s))
                    .hint("expected digits, optional leading `-`")
            }),
            Val::Bool(b) => Ok(Val::Int(if *b { 1 } else { 0 })),
            other => Err(type_err("int", "int, float, bool or string", other)),
        },
        "float" => {
            match &args[0] {
                Val::Flt(f) => Ok(Val::Flt(*f)),
                Val::Int(i) => Ok(Val::Flt(*i as f64)),
                Val::Str(s) => s.trim().parse::<f64>().map(Val::Flt).map_err(|_| {
                    Error::new(ErrKind::Type, format!("`float`: cannot parse {:?}", s))
                }),
                other => Err(type_err("float", "float, int or string", other)),
            }
        }
        "error" => Err(Error::new(ErrKind::Runtime, args[0].render())
            .hint("raised by the program with `error(...)`")),
        "read" => {
            let path = need_str("read", &args[0])?;
            let text = fs_read_text(vm.host, path)?;
            Ok(Val::string(text))
        }
        "write" => {
            let path = need_str("write", &args[0])?;
            let data = args[1].render();
            let written = fs_write_bytes(vm.host, path, &data)?;
            Ok(Val::Int(written))
        }
        "now" => {
            if let Some(host) = vm.host {
                let secs = host
                    .time_now()
                    .map_err(|e| effect_error(Cap::Time, "now", "clock", e))?;
                return Ok(Val::Int(secs));
            }
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            Ok(Val::Int(secs))
        }
        "rand" => {
            if let Some(host) = vm.host {
                let v = host
                    .rand_next(&mut vm.rng)
                    .map_err(|e| effect_error(Cap::Rand, "rand", "rng", e))?;
                return Ok(Val::Flt(v));
            }
            let mut x = vm.rng | 1;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            vm.rng = x;
            let v = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64;
            Ok(Val::Flt(v))
        }
        // ——— M2c: пути и каталоги ———
        "ls" => {
            let dir = need_str("ls", &args[0])?;
            let mut names = fs_ls_names(vm.host, dir)?;
            names.sort();
            Ok(Val::list(names.into_iter().map(Val::string).collect()))
        }
        "glob" => {
            let pattern = need_str("glob", &args[0])?;
            Ok(Val::list(
                glob_paths(pattern, vm.host)
                    .into_iter()
                    .map(Val::string)
                    .collect(),
            ))
        }
        "exists?" => {
            let path = need_str("exists?", &args[0])?;
            Ok(Val::Bool(fs_stat_path(vm.host, path)?.exists))
        }
        "is_dir?" => {
            let path = need_str("is_dir?", &args[0])?;
            Ok(Val::Bool(fs_stat_path(vm.host, path)?.is_dir))
        }
        "is_file?" => {
            let path = need_str("is_file?", &args[0])?;
            Ok(Val::Bool(fs_stat_path(vm.host, path)?.is_file))
        }
        "mkdir" => {
            let path = need_str("mkdir", &args[0])?;
            fs_mkdir_path(vm.host, path)?;
            Ok(Val::Nil)
        }
        "size" => {
            let path = need_str("size", &args[0])?;
            let stat = fs_stat_path(vm.host, path)?;
            if !stat.exists {
                return Err(Error::new(
                    ErrKind::Io,
                    format!("size {:?}: no such file or directory", path),
                ));
            }
            Ok(Val::Int(stat.size))
        }
        "basename" => {
            let path = need_str("basename", &args[0])?;
            let path = unix_path(path);
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(Val::string(name))
        }
        "dirname" => {
            let path = need_str("dirname", &args[0])?;
            let path = unix_path(path);
            let parent = std::path::Path::new(&path)
                .parent()
                .map(|p| unix_path(&p.to_string_lossy()))
                .unwrap_or_default();
            Ok(Val::string(parent))
        }
        "path_join" => {
            let mut joined = std::path::PathBuf::new();
            for arg in args {
                joined.push(unix_path(need_str("path_join", arg)?));
            }
            Ok(Val::string(unix_path(&joined.to_string_lossy())))
        }
        "ext" => {
            let path = need_str("ext", &args[0])?;
            let extension = std::path::Path::new(path)
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            Ok(Val::string(extension))
        }
        // ——— regex (M3): шаблон первым, текст последним (правило конвейера) ———
        "matches?" => {
            let pattern = need_str("matches?", &args[0])?;
            let text = need_str("matches?", &args[1])?;
            crate::rx::is_match(pattern, text)
                .map(Val::Bool)
                .map_err(|e| Error::new(ErrKind::Runtime, format!("регэксп {:?}: {}", pattern, e)))
        }
        "find" => {
            let pattern = need_str("find", &args[0])?;
            let text = need_str("find", &args[1])?;
            let found = crate::rx::find_all(pattern, text).map_err(|e| {
                Error::new(ErrKind::Runtime, format!("регэксп {:?}: {}", pattern, e))
            })?;
            Ok(match found.first() {
                Some((start, end)) => Val::string(text[*start..*end].to_string()),
                None => Val::Str("".into()),
            })
        }
        "find_all" => {
            let pattern = need_str("find_all", &args[0])?;
            let text = need_str("find_all", &args[1])?;
            let found = crate::rx::find_all(pattern, text).map_err(|e| {
                Error::new(ErrKind::Runtime, format!("регэксп {:?}: {}", pattern, e))
            })?;
            Ok(Val::list(
                found
                    .iter()
                    .map(|(start, end)| Val::string(text[*start..*end].to_string()))
                    .collect(),
            ))
        }
        "replace" => {
            let pattern = need_str("replace", &args[0])?;
            let tool = need_str("replace", &args[1])?;
            let text = need_str("replace", &args[2])?;
            crate::rx::replace(pattern, text, tool)
                .map(|result| Val::string(result))
                .map_err(|e| Error::new(ErrKind::Runtime, format!("регэксп {:?}: {}", pattern, e)))
        }
        // ——— повседневные операции над списками и строками (M3) ———
        "min" | "max" => {
            let list = match &args[0] {
                Val::List(items) => items.clone(),
                other => {
                    return Err(Error::new(
                        ErrKind::Type,
                        format!("{}: ожидался список, получили {:?}", name, other),
                    ))
                }
            };
            let mut best: Option<Val> = None;
            for item in list.iter() {
                best = Some(match best {
                    None => item.clone(),
                    Some(current) => {
                        let (a, b) = (num_of(item)?, num_of(&current)?);
                        let better = if name == "min" { a < b } else { a > b };
                        if better {
                            item.clone()
                        } else {
                            current
                        }
                    }
                });
            }
            Ok(best.unwrap_or(Val::Nil))
        }
        "abs" => Ok(match &args[0] {
            Val::Int(value) => Val::Int(value.abs()),
            Val::Flt(value) => Val::Flt(value.abs()),
            other => {
                return Err(Error::new(
                    ErrKind::Type,
                    format!("abs: не число: {:?}", other),
                ))
            }
        }),
        "round" => Ok(Val::Int(num_of(&args[0])?.round() as i64)),
        "floor" => Ok(Val::Int(num_of(&args[0])?.floor() as i64)),
        "ceil" => Ok(Val::Int(num_of(&args[0])?.ceil() as i64)),
        "sort" => {
            let Val::List(items) = &args[0] else {
                return Err(Error::new(
                    ErrKind::Type,
                    "sort: ожидался список".to_string(),
                ));
            };
            let mut sorted: Vec<Val> = items.to_vec();
            sorted.sort_by(|left, right| match (left, right) {
                (Val::Str(a), Val::Str(b)) => a.cmp(b),
                (Val::Int(a), Val::Int(b)) => a.cmp(b),
                _ => {
                    let (a, b) = (num_of(left).unwrap_or(0.0), num_of(right).unwrap_or(0.0));
                    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
                }
            });
            vm.check_alloc((sorted.len() as u64) * std::mem::size_of::<Val>() as u64)?;
            Ok(Val::list(sorted))
        }
        "contains?" => Ok(match (&args[1], &args[0]) {
            (Val::Str(haystack), Val::Str(needle)) => Val::Bool(haystack.contains(&**needle)),
            (Val::List(items), needle) => {
                Val::Bool(items.iter().any(|item| value::val_eq(item, needle)))
            }
            _ => Val::Bool(false),
        }),
        "starts?" => match (&args[1], &args[0]) {
            (Val::Str(text), Val::Str(prefix)) => Ok(Val::Bool(text.starts_with(&**prefix))),
            _ => Err(Error::new(
                ErrKind::Type,
                "starts?: нужны две строки".to_string(),
            )),
        },
        "ends?" => match (&args[1], &args[0]) {
            (Val::Str(text), Val::Str(suffix)) => Ok(Val::Bool(text.ends_with(&**suffix))),
            _ => Err(Error::new(
                ErrKind::Type,
                "ends?: нужны две строки".to_string(),
            )),
        },
        "slice" => {
            let start = num_of(&args[1])? as usize;
            let end = num_of(&args[2])? as usize;
            Ok(match &args[0] {
                Val::Str(text) => {
                    let chars: Vec<char> = text.chars().collect();
                    let take_end = end.min(chars.len());
                    let take_start = start.min(take_end);
                    Val::string(chars[take_start..take_end].iter().collect::<String>())
                }
                Val::List(items) => {
                    let take_end = end.min(items.len());
                    let take_start = start.min(take_end);
                    Val::list(items[take_start..take_end].to_vec())
                }
                other => {
                    return Err(Error::new(
                        ErrKind::Type,
                        format!("slice: не строка и не список: {:?}", other),
                    ))
                }
            })
        }
        "repeat" => {
            let count = num_of(&args[1])? as usize;
            let bytes = match &args[0] {
                Val::Str(text) => (text.len() as u64).checked_mul(count as u64),
                Val::List(items) => (items.len() as u64)
                    .checked_mul(count as u64)
                    .and_then(|n| n.checked_mul(std::mem::size_of::<Val>() as u64)),
                other => {
                    return Err(Error::new(
                        ErrKind::Type,
                        format!("repeat: не строка и не список: {:?}", other),
                    ))
                }
            };
            let bytes = bytes.ok_or_else(|| {
                Error::new(
                    ErrKind::Limit,
                    "memory budget exceeded: repeat size overflows address space",
                )
                .hint("lower the repeat count or raise `--max-alloc N` (0 = unlimited)")
            })?;
            vm.check_alloc(bytes)?;
            Ok(match &args[0] {
                Val::Str(text) => Val::string(text.repeat(count)),
                Val::List(items) => {
                    let mut out = Vec::with_capacity(items.len() * count);
                    for _ in 0..count {
                        out.extend(items.iter().cloned());
                    }
                    Val::list(out)
                }
                _ => unreachable!("repeat type checked above"),
            })
        }
        "index_of" => match (&args[1], &args[0]) {
            (Val::Str(text), Val::Str(needle)) => Ok(Val::Int(
                text.find(&**needle)
                    .map(|byte| text[..byte].chars().count() as i64)
                    .unwrap_or(-1),
            )),
            _ => Err(Error::new(
                ErrKind::Type,
                "index_of: нужны две строки".to_string(),
            )),
        },
        // ——— модули и форматирование (M3) ———
        "load" => {
            let path = need_str("load", &args[0])?;
            let absolute = fs_canonicalize_path(vm.host, path);
            if vm.loaded.iter().any(|loaded| loaded == &absolute) {
                return Ok(Val::Nil); // уже загружен: повторный load бесшумен и безвреден
            }
            let source = fs_read_text(vm.host, path)
                .map_err(|e| Error::new(ErrKind::Io, format!("load {:?}: {}", path, e.msg)))?;
            let program = crate::parse::parse(&source)
                .map_err(|e| Error::new(ErrKind::Read, format!("load {:?}: {}", path, e.msg)))?;
            vm.loaded.push(absolute);
            load(vm, &program, env)
        }
        "format" => {
            let template = need_str("format", &args[0])?.to_string();
            let mut out = String::with_capacity(template.len());
            let mut values = args[1..].iter();
            let mut rest = template.as_str();
            while let Some(position) = rest.find("{}") {
                out.push_str(&rest[..position]);
                match values.next() {
                    // Строки подставляются без кавычек — это текст для человека.
                    Some(Val::Str(text)) => out.push_str(text),
                    Some(value) => out.push_str(&value.to_string()),
                    None => out.push_str("{}"),
                }
                rest = &rest[position + 2..];
            }
            out.push_str(rest);
            Ok(Val::string(out))
        }
        "env" => {
            let key = need_str("env", &args[0])?;
            if let Some(host) = vm.host {
                let value = host
                    .env_get(key)
                    .map_err(|e| effect_error(Cap::Env, "env", key, e))?;
                return Ok(match value {
                    Some(bytes) => Val::string(String::from_utf8_lossy(&bytes).into_owned()),
                    None => Val::Nil,
                });
            }
            match std::env::var(key) {
                Ok(v) => Ok(Val::string(v)),
                Err(_) => Ok(Val::Nil),
            }
        }
        "args" => Ok(Val::list(
            vm.args.iter().map(|a| Val::string(a.clone())).collect(),
        )),
        // ——— W5: сеть (TCP-клиент + HTTP GET) через host vtable ———
        "net_connect" => {
            if args.len() < 2 || args.len() > 3 {
                return Err(Error::new(
                    ErrKind::Arity,
                    format!("`net_connect` expects 2 or 3 arguments, got {}", args.len()),
                )
                .hint("net_connect(host port [timeout_ms]) -> fd"));
            }
            let name = need_str("net_connect", &args[0])?.to_string();
            let port = need_int("net_connect", &args[1])?;
            if !(1..=65535).contains(&port) {
                return Err(Error::new(
                    ErrKind::Type,
                    format!("`net_connect`: port {} is outside 1..65535", port),
                ));
            }
            let timeout = net_timeout_arg("net_connect", args.get(2))?;
            let Some(host) = vm.host else {
                return Err(net_host_missing("net_connect"));
            };
            let fd = host
                .net_connect(&name, port as i32, timeout)
                .map_err(|e| effect_error(Cap::Net, "net_connect", &name, e))?;
            Ok(Val::Int(fd))
        }
        "tcp_send" => {
            let fd = need_int("tcp_send", &args[0])?;
            let data = need_str("tcp_send", &args[1])?;
            let Some(host) = vm.host else {
                return Err(net_host_missing("tcp_send"));
            };
            let sent = host
                .net_send(fd, data.as_bytes())
                .map_err(|e| effect_error(Cap::Net, "tcp_send", &format!("fd {}", fd), e))?;
            Ok(Val::Int(sent))
        }
        "tcp_recv" => {
            let fd = need_int("tcp_recv", &args[0])?;
            let max = need_int("tcp_recv", &args[1])?;
            if max <= 0 {
                return Ok(Val::string(""));
            }
            let Some(host) = vm.host else {
                return Err(net_host_missing("tcp_recv"));
            };
            let max = (max as usize).min(MAX_NET_CHUNK);
            let (bytes, _closed) = host
                .net_recv(fd, max)
                .map_err(|e| effect_error(Cap::Net, "tcp_recv", &format!("fd {}", fd), e))?;
            Ok(Val::string(String::from_utf8_lossy(&bytes).into_owned()))
        }
        "tcp_close" => {
            let fd = need_int("tcp_close", &args[0])?;
            let Some(host) = vm.host else {
                return Err(net_host_missing("tcp_close"));
            };
            host.net_close(fd)
                .map_err(|e| effect_error(Cap::Net, "tcp_close", &format!("fd {}", fd), e))?;
            Ok(Val::Nil)
        }
        "http_get" => http_get_builtin(vm.host, args),
        other => Err(Error::new(
            ErrKind::Runtime,
            format!("builtin `{}` has no implementation", other),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    // ——— записи (M2b) ———

    #[test]
    fn record_builds_a_dict_and_fields_read_back() {
        assert_eq!(
            value_of("record Point(x y).\nPoint(3 4).").contains(":x 3"),
            true
        );
        assert_eq!(
            value_of("record Point(x y).\np = Point(3 4).\np:x + p:y."),
            "7"
        );
    }

    #[test]
    fn record_arity_is_checked() {
        let (mut vm, env) = fresh();
        let error = run(&mut vm, &env, "record Point(x y).\nPoint(1).").expect_err("арность");
        assert!(
            error.msg.contains("expects 2 field"),
            "сообщение: {}",
            error.msg
        );
    }

    // ——— M2b: байткод-VM не меняет смысл ———

    #[test]
    fn vm_and_tree_agree_on_representative_programs() {
        let programs = [
            "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\nfact(10).",
            "fib(n) = n when n < 2.\nfib(n) = fib(n - 1) + fib(n - 2).\nfib(15).",
            "sum_to(n) = 0 when n = 0.\nsum_to(n) = n + sum_to(n - 1).\nsum_to(120).",
            "grade(n) = cond n >= 90 then \"A\" n >= 75 then \"B\" else \"F\".\ngrade(80).",
            "pick(a b) = if a > b then a else b.\npick(3 9).",
            "total(xs) = xs|reduce(add 0).\ntotal(list(1 2 3 4)).",
            "join3(a b c) = a + b + c.\njoin3(\"x\" \"y\" \"z\").",
            "record Point(x y).\nmk(a b) = Point(a b).\np = mk(3 4).\np:x + p:y.",
            "record Point(x y).\nshift(p d) = Point(p:x + d p:y).\nq = shift(Point(1 2) 10).\nq:x.",
            "macro twice(x) = `(+ ,x ,x).\ndouble(n) = twice(n).\ndouble(21).",
            // короткое замыкание: значение falsy/истинного операнда сохраняется
            "f(x) = x > 0 and x < 10.\nf(5).",
            "f(x) = x and 1.\nf(false).",
            "f(x) = x or nil.\nf(false).",
            "f(x) = false or x.\nf(7).",
            "f(x) = x and nil.\nf(2).",
            "f(x) = nil and x.\nf(1).",
            "f(x) = x < 0 or x.\nf(-3).",
        ];
        for source in programs {
            // Тестовый поток живёт на стеке поменьше, чем CLI: держим глубину скромной.
            let (mut vm_a, env_a) = fresh();
            vm_a.max_depth = 200;
            let with_vm = run(&mut vm_a, &env_a, source).expect("VM");
            let (mut vm_b, env_b) = fresh();
            vm_b.max_depth = 200;
            vm_b.vm_disabled = true;
            let with_tree = run(&mut vm_b, &env_b, source).expect("дерево");
            assert_eq!(
                with_vm.to_string(),
                with_tree.to_string(),
                "расхождение на программе: {source}"
            );
        }
    }

    #[test]
    fn nested_runtime_error_is_not_retried_exponentially() {
        // W9: раньше откат байткод→дерево на ErrKind::Runtime повторялся на
        // каждом уровне (2^d вызовов): настоящая error() на глубине 20 давала
        // E-FUEL вместо E-RUNTIME. Теперь откат только на Unbound и с флагом
        // in_fallback, а Runtime всплывает как есть.
        let mut src = String::from("e0(x) = error(\"bad\").\nwrap(r) = r.\n");
        for i in 1..=20 {
            src.push_str(&format!("e{i}(x) = e{}(x).\n", i - 1));
        }
        src.push_str("wrap(e20(1)).\n");
        for vm_disabled in [false, true] {
            let (mut vm, env) = fresh();
            vm.vm_disabled = vm_disabled;
            let err = run(&mut vm, &env, &src).expect_err("error");
            assert_eq!(err.kind, ErrKind::Runtime, "no_vm={vm_disabled}: {err}");
            assert_eq!(err.msg, "bad");
        }
    }

    // ——— M3: пользовательские макросы ———

    #[test]
    fn macro_expands_and_evaluates() {
        assert_eq!(value_of("macro twice(x) = `(+ ,x ,x).\ntwice(21)."), "42");
        assert_eq!(
            value_of("macro unless(c t) = `(if ,c nil ,t).\nunless(1 > 2 \"да\").")
                .trim_matches('"'),
            "да"
        );
    }

    #[test]
    fn macro_arguments_are_forms_so_branches_stay_lazy() {
        // невыбранная ветка не вычисляется: неизвестное имя не всплывает
        assert_eq!(
            value_of("macro unless(c t) = `(if ,c nil ,t).\nunless(true undefined_fn())."),
            "nil"
        );
    }

    #[test]
    fn macro_arity_is_checked_before_expansion() {
        let (mut vm, env) = fresh();
        let error =
            run(&mut vm, &env, "macro u(c t) = `(if ,c nil ,t).\nu(1).").expect_err("арность");
        assert!(
            error.msg.contains("expects 2 form"),
            "сообщение: {}",
            error.msg
        );
    }

    // ——— M3: cond ———

    #[test]
    fn cond_picks_the_first_true_branch() {
        let source = "grade(n) = cond n >= 90 then \"A\" n >= 75 then \"B\" else \"F\".\ngrade(95) + grade(80) + grade(10).";
        assert_eq!(value_of(source).trim_matches('"'), "ABF");
    }

    #[test]
    fn cond_without_else_yields_nil_and_branches_are_lazy() {
        // невыбранная ветка не вычисляется: неизвестное имя не всплывает ошибкой
        assert_eq!(value_of("cond false then undefined_fn() else 42."), "42");
        assert_eq!(value_of("cond false then 1."), "nil");
    }

    // ——— пути: один канон на всех платформах ———

    #[test]
    fn windows_separators_are_normalised_to_forward_slash() {
        // Ровно то, что падало в CI на windows-latest: BREV-строка с `\\`, путь с `\`.
        let source = r#"caps(:fs).
dirname("crates\\brev-core\\src")."#;
        assert_eq!(value_of(source).trim_matches('"'), "crates/brev-core");
        // компонент с Windows-разделителем тоже нормализуется
        let source = r#"caps(:fs).
path_join("a\\b" "c")."#;
        assert_eq!(value_of(source).trim_matches('"'), "a/b/c");
        let source = r#"caps(:fs).
basename("a\\b\\c.rs")."#;
        assert_eq!(value_of(source).trim_matches('"'), "c.rs");
    }

    #[test]
    fn glob_accepts_windows_separators() {
        let source = r#"caps(:fs).
len(glob("src\\*.rs"))."#;
        let count: i64 = value_of(source).parse().expect("число файлов");
        assert!(count >= 5, "ожидалось ≥5 файлов, нашли {}", count);
    }

    #[test]
    fn glob_handles_dot_prefix_and_double_star() {
        // Ровно то, что ломалось: шаблон с ведущим `./` давал 0 файлов.
        let dotted: i64 = value_of("caps(:fs).\nlen(glob(\"./src/*.rs\")).")
            .parse()
            .expect("число");
        assert!(dotted >= 5, "glob с ./ нашёл {}", dotted);
        let star: i64 = value_of("caps(:fs).\nlen(glob(\"./**/*.rs\")).")
            .parse()
            .expect("число");
        assert!(star >= dotted, "** нашёл {} при {} в src", star, dotted);
    }

    // ——— M3: списки и строки ———

    fn value_of(source: &str) -> String {
        let (mut vm, env) = fresh();
        run(&mut vm, &env, source).expect("программа").to_string()
    }

    #[test]
    fn list_math_and_sorting() {
        assert_eq!(value_of("sort(list(3 1 2))."), "(1 2 3)");
        assert_eq!(value_of("sort(list(\"b\" \"a\"))."), "(\"a\" \"b\")");
        assert_eq!(value_of("min(list(5 2 9))."), "2");
        assert_eq!(value_of("max(list(5 2 9))."), "9");
        assert_eq!(value_of("abs(-3)."), "3");
        assert_eq!(value_of("round(2.6)."), "3");
        assert_eq!(value_of("floor(2.9)."), "2");
        assert_eq!(value_of("ceil(2.1)."), "3");
    }

    #[test]
    fn string_helpers() {
        assert_eq!(value_of("contains?(\"ell\" \"hello\")."), "true");
        assert_eq!(value_of("contains?(\"z\" \"hello\")."), "false");
        assert_eq!(value_of("starts?(\"he\" \"hello\")."), "true");
        assert_eq!(value_of("ends?(\"lo\" \"hello\")."), "true");
        assert_eq!(value_of("slice(\"hello\" 1 4).").trim_matches('"'), "ell");
        assert_eq!(value_of("repeat(\"ab\" 3).").trim_matches('"'), "ababab");
        assert_eq!(value_of("index_of(\"ll\" \"hello\")."), "2");
        assert_eq!(value_of("index_of(\"z\" \"hello\")."), "-1");
    }

    // ——— M3: модули и format ———

    #[test]
    fn format_substitutes_placeholders() {
        let (mut vm, env) = fresh();
        let value = run(&mut vm, &env, "format(\"{} + {} = {}\" 2 3 5).").expect("format");
        assert_eq!(value.to_string().trim_matches('"'), "2 + 3 = 5");
        let value = run(&mut vm, &env, "format(\"{} и {}\" 1).").expect("format");
        assert_eq!(value.to_string().trim_matches('"'), "1 и {}");
    }

    #[test]
    fn load_brings_functions_into_the_image_and_is_idempotent() {
        let path = std::env::temp_dir().join("brev_mod_test.brev");
        std::fs::write(&path, "double(x) = x * 2.\n").expect("запись модуля");
        // Путь в BREV-строке — с прямыми слэшами: на Windows `\` открыл бы escape.
        let shown = path.display().to_string().replace('\\', "/");
        let source = format!(
            "load(\"{}\").\nload(\"{}\").\nprintln(delta).\ndouble(21).",
            shown, shown
        );
        let (mut vm, env) = fresh();
        vm.caps |= Cap::Fs.bit();
        // сначала объявим delta, чтобы последняя строка дала double(21) = 42
        let value = run(&mut vm, &env, "delta = 0.").expect("delta");
        assert!(matches!(value, Val::Int(0)));
        let value = run(&mut vm, &env, &source).expect("load");
        assert!(matches!(value, Val::Int(42)), "получили {:?}", value);
        let _ = std::fs::remove_file(&path);
    }

    fn fresh() -> (Vm, Env) {
        (Vm::new(), value::Scope::child(None))
    }

    fn run(vm: &mut Vm, env: &Env, src: &str) -> Result<Val, Error> {
        let p = parse(src)?;
        load(vm, &p, env)
    }

    // ——— M2c: пути и каталоги ———

    fn as_text(value: &Val) -> String {
        match value {
            Val::Str(text) | Val::Sym(text) | Val::Key(text) => text.to_string(),
            other => other.to_string(),
        }
    }

    fn fs_program(source: &str) -> Result<Val, Error> {
        // `caps(:fs)` в тесте не нужно: гейт проверяется чекером, а eval
        // исполняет под выданным набором capability.
        let (mut vm, env) = fresh();
        vm.caps |= Cap::Fs.bit();
        run(&mut vm, &env, source)
    }

    #[test]
    fn ls_lists_directory_sorted() {
        let root = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        let value = fs_program(&format!("ls(\"{root}/../../crates\").")).expect("ls");
        let Val::List(items) = value else {
            panic!("не список")
        };
        let names: Vec<String> = items.iter().map(as_text).collect();
        assert!(
            names.iter().any(|n| n == "brev-core"),
            "в списке нет brev-core: {:?}",
            names
        );
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "ls обязан возвращать отсортированный список");
    }

    #[test]
    fn glob_finds_rust_files_recursively() {
        let root = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        let value = fs_program(&format!("glob(\"{root}/../../crates/**/*.rs\").")).expect("glob");
        let Val::List(items) = value else {
            panic!("не список")
        };
        assert!(
            items.len() >= 5,
            "ожидалось ≥5 файлов, найдено {}",
            items.len()
        );
        assert!(
            items.iter().all(|v| as_text(v).ends_with(".rs")),
            "не все пути .rs"
        );
    }

    #[test]
    fn path_predicates_and_joins() {
        let root = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        let value = fs_program(&format!("exists?(\"{root}/Cargo.toml\").")).expect("exists?");
        assert!(matches!(value, Val::Bool(true)));
        let is_dir = fs_program(&format!("is_dir?(\"{root}/../..\").")).expect("is_dir?");
        let is_file = fs_program(&format!("is_file?(\"{root}/Cargo.toml\").")).expect("is_file?");
        assert!(matches!(is_dir, Val::Bool(true)) && matches!(is_file, Val::Bool(true)));
        let value = fs_program("path_join(\"crates\" \"brev-core\" \"src\").").expect("path_join");
        assert!(
            as_text(&value).ends_with("crates/brev-core/src"),
            "получили {}",
            as_text(&value)
        );
        let value = fs_program(&format!("size(\"{root}/Cargo.toml\").")).expect("size");
        assert!(value.to_string().parse::<i64>().unwrap_or(0) > 0);
    }

    #[test]
    fn path_components() {
        assert_eq!(
            as_text(&fs_program("basename(\"a/b/c.rs\").").unwrap()),
            "c.rs"
        );
        assert_eq!(
            as_text(&fs_program("dirname(\"a/b/c.rs\").").unwrap()),
            "a/b"
        );
        assert_eq!(as_text(&fs_program("ext(\"a/b/c.rs\").").unwrap()), "rs");
        assert_eq!(as_text(&fs_program("ext(\"a/b/c\").").unwrap()), "");
    }

    #[test]
    fn factorial_with_guards() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "fact(n) = 1 when n <= 1.\nfact(n) = n * fact(n - 1).\nfact(6).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "720");
    }

    #[test]
    fn clauses_dispatch_on_guard_order() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "sign(x) = -1 when x < 0.\nsign(x) = 0 when x = 0.\nsign(x) = 1.\nsign(-3) + sign(0) + sign(9).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "0");
    }

    #[test]
    fn pipe_and_placeholder() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "sq(x) = x * x.\neven?(x) = x % 2 = 0.\nrange(0 10)|filter(even?)|map(sq)|reduce(add 0).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "120");
    }

    #[test]
    fn homoiconic_eval() {
        let (mut vm, env) = fresh();
        let v = run(&mut vm, &env, "fact(n) = n * 2.\neval('fact(21)).").unwrap();
        assert_eq!(v.to_string(), "42");
    }

    #[test]
    fn hot_reload_takes_effect_on_next_call() {
        let (mut vm, env) = fresh();
        run(&mut vm, &env, "f(x) = x * 2.\nf(21).").unwrap();
        assert_eq!(run(&mut vm, &env, "f(21).").unwrap().to_string(), "42");
        // redefine while the image is alive
        run(&mut vm, &env, "f(x) = x * 3.\n").unwrap();
        assert_eq!(run(&mut vm, &env, "f(21).").unwrap().to_string(), "63");
    }

    #[test]
    fn inline_cache_is_invalidated_when_the_function_is_redefined() {
        let (mut vm, env) = fresh();
        // место вызова `f(1)` внутри call() кеширует резолв первой клаузы
        run(&mut vm, &env, "f(x) = x * 2.\ncall() = f(1).\ncall().").unwrap();
        // hot reload поднимает эпоху: кеш обязан пере-резолвиться, иначе
        // старая клауза «застряла» бы в кеше навсегда
        run(&mut vm, &env, "f(x) = x * 3.\n").unwrap();
        assert_eq!(run(&mut vm, &env, "call().").unwrap().to_string(), "3");
        // привязка тоже перезаписывает имя в образе → та же инвалидация
        run(&mut vm, &env, "f(x) = x * 4.\n").unwrap();
        assert_eq!(run(&mut vm, &env, "call().").unwrap().to_string(), "4");
    }

    #[test]
    fn fresh_vm_shares_code_without_call_site_collision() {
        // W3 баг inline-кеша: код из образа-шаблона и лямбда, скомпилированная
        // в свежей VM, не должны делить номер места вызова. Раньше обе получали
        // site 0 → вызов mean() внутри лямбды резолвился в mean() же → E-DEPTH 512.
        let mut vm1 = Vm::new();
        let env1 = value::Scope::child(None);
        run(
            &mut vm1,
            &env1,
            "sum(xs) = reduce(add 0 xs).\n\
             mean(xs) = sum(xs) * 1.0 / len(xs).\n\
             variance(xs) = reduce((\\(acc x) acc + (x - mean(xs)) * (x - mean(xs))) 0 xs) / len(xs).\n",
        )
        .unwrap();
        let mut vm2 = Vm::new();
        let env2 = value::Scope::child(Some(env1.clone()));
        let v = run(&mut vm2, &env2, "variance(list(1 2 3 4)).").unwrap();
        assert_eq!(v.to_string(), "1.25");
    }

    #[test]
    fn variants_and_case_agree_between_vm_and_tree() {
        let source = "variant Opt(some(x) none).\n\
            unwrap_or(v d) = case v when some(x) then x when none then d.\n\
            is_some(some(_)) = true.\n\
            is_some(none) = false.\n\
            list(unwrap_or(some(41) 0) unwrap_or(none 7) is_some(some(1)) is_some(none)).";
        let (mut vm_a, env_a) = fresh();
        let a = run(&mut vm_a, &env_a, source).unwrap();
        let (mut vm_b, env_b) = fresh();
        vm_b.vm_disabled = true;
        let b = run(&mut vm_b, &env_b, source).unwrap();
        assert_eq!(a.to_string(), b.to_string());
        assert_eq!(a.to_string(), "(41 7 true false)");
    }

    #[test]
    fn parameter_head_calls_stay_dynamic() {
        let (mut vm, env) = fresh();
        // головной символ — параметр: значение меняется от вызова к вызову,
        // кешировать его нельзя (место вызова помечается NO_SITE)
        let v = run(&mut vm, &env, "apply1(f) = f(2).\napply1(\\(x) x * 5).").unwrap();
        assert_eq!(v.to_string(), "10");
        let v = run(&mut vm, &env, "apply1(\\(x) x + 1).").unwrap();
        assert_eq!(v.to_string(), "3");
    }

    #[test]
    fn bindings_see_later_definitions() {
        let (mut vm, env) = fresh();
        let v = run(&mut vm, &env, "x = double(5).\ndouble(n) = n * 2.\nx.").unwrap();
        assert_eq!(v.to_string(), "10");
    }

    #[test]
    fn fuel_stops_runaway_recursion() {
        let (mut vm, env) = fresh();
        // Топливо, а не нативный стек, обязано остановить рекурсию: кап подбирают
        // так, чтобы E-FUEL наступил заметно раньше потолка глубины и стека
        // тест-потока (в debug-сборке кадры интерпретатора толстые).
        vm.fuel = 250;
        let e = run(
            &mut vm,
            &env,
            "sum(n) = 0 when n = 0.\nsum(n) = n + sum(n - 1).\nsum(100000).",
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrKind::Fuel, "{:?}", e.kind);
    }

    #[test]
    fn depth_limit_is_an_error_not_a_crash() {
        let (mut vm, env) = fresh();
        vm.max_depth = 64;
        let e = run(&mut vm, &env, "spin(n) = spin(n + 1).\nspin(0).").unwrap_err();
        assert_eq!(e.kind, ErrKind::Depth);
    }

    #[test]
    fn caps_gate_effects() {
        let (mut vm, env) = fresh();
        let e = run(&mut vm, &env, "now().").unwrap_err();
        assert_eq!(e.kind, ErrKind::Capability);
        let ok = run(&mut vm, &env, "caps(:time).\nnow().").unwrap();
        assert!(matches!(ok, Val::Int(_)));
    }

    #[test]
    fn division_by_zero_is_an_error() {
        let (mut vm, env) = fresh();
        let e = run(&mut vm, &env, "1 / 0.").unwrap_err();
        assert_eq!(e.kind, ErrKind::Runtime);
    }

    #[test]
    fn variadic_clause_collects_rest() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "sum(...) = reduce(add 0 args).\nsum(1 2 3 4).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "10");
    }

    #[test]
    fn no_matching_clause_is_reported() {
        let (mut vm, env) = fresh();
        let e = run(&mut vm, &env, "f(x) = x when x > 0.\nf(-1).").unwrap_err();
        assert_eq!(e.kind, ErrKind::Arity);
        assert!(e.msg.contains("no clause"), "{}", e.msg);
    }

    #[test]
    fn lists_are_persistent() {
        let (mut vm, env) = fresh();
        run(&mut vm, &env, "a = list(1 2).").unwrap();
        let b = run(&mut vm, &env, "push(a 3).").unwrap();
        assert_eq!(b.to_string(), "(1 2 3)");
        assert_eq!(run(&mut vm, &env, "a.").unwrap().to_string(), "(1 2)");
    }

    #[test]
    fn plus_concatenates_strings() {
        let (mut vm, env) = fresh();
        let v = run(&mut vm, &env, "\"a\" + \"b\" + str(3).").unwrap();
        assert_eq!(v.render(), "ab3");
        // mixed types stay an error with an actionable hint
        let e = run(&mut vm, &env, "\"a\" + 1.").unwrap_err();
        assert_eq!(e.kind, ErrKind::Type);
    }

    #[test]
    fn dict_operations_are_persistent_and_ordered() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "d = dict(\"b\" 2 \"a\" 1).\nset(\"c\" 3 d)|\\(m) join(\",\" keys(m)).",
        )
        .unwrap();
        assert_eq!(v.render(), "b,a,c");
        // the original binding is untouched
        let orig = run(&mut vm, &env, "join(\",\" keys(d)).").unwrap();
        assert_eq!(orig.render(), "b,a");
        let g = run(&mut vm, &env, "get(\"a\" d).").unwrap();
        assert_eq!(g.to_string(), "1");
        let missing = run(&mut vm, &env, "get(\"zz\" d).").unwrap();
        assert_eq!(missing.to_string(), "nil");
        let has = run(&mut vm, &env, "has(\"b\" d).").unwrap();
        assert_eq!(has.to_string(), "true");
        let without = run(&mut vm, &env, "len(del(\"b\" d)).").unwrap();
        assert_eq!(without.to_string(), "1");
    }

    #[test]
    fn json_round_trip_through_the_language() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "s = \"{\\\"a\\\":[1,2],\\\"b\\\":true}\".\njson_print(json_parse(s)).",
        )
        .unwrap();
        assert_eq!(v.render(), "{\"a\":[1,2],\"b\":true}");
        let n = run(&mut vm, &env, "get(\"b\" json_parse(\"{\\\"b\\\":7}\")).").unwrap();
        assert_eq!(n.to_string(), "7");
    }

    #[test]
    fn attempt_catches_program_errors_but_not_capability_denials() {
        let (mut vm, env) = fresh();
        let v = run(&mut vm, &env, "r = attempt(\\() 1 / 0).\nget(\"code\" r).").unwrap();
        assert_eq!(v.render(), "E-RUNTIME");
        let err = run(&mut vm, &env, "r = attempt(\\() 1 / 0).\nget(\"err\" r).").unwrap();
        assert!(matches!(err, Val::Str(_)), "{err:?}");
        // symmetric failure shape: {err, code}, no "ok" key
        let has_ok = run(&mut vm, &env, "r = attempt(\\() 1 / 0).\nhas(\"ok\" r).").unwrap();
        assert_eq!(has_ok.to_string(), "false");

        let ok = run(&mut vm, &env, "attempt(\\() 42).\n1.").unwrap();
        assert_eq!(ok.to_string(), "1");

        // capability denial must escape the handler
        let e = run(&mut vm, &env, "attempt(\\() read(\"x\")).").unwrap_err();
        assert_eq!(e.kind, ErrKind::Capability);
    }

    #[test]
    fn try_calls_the_handler_with_the_message() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "try(\\() error(\"boom\"), \\(e) str(\"caught: \" e)).",
        )
        .unwrap();
        let s = v.render();
        assert!(s.starts_with("caught: E-RUNTIME"), "{}", s);
        assert!(s.contains("boom"), "{}", s);
    }

    #[test]
    fn exec_reports_a_missing_program_without_panicking() {
        let (mut vm, env) = fresh();
        vm.allow_cap(Cap::Proc);
        let v = run(
            &mut vm,
            &env,
            "r = exec(\"definitely-not-a-real-program-xyz 42\").\nget(\"code\" r).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "-1");
    }

    #[test]
    fn exec_runs_a_real_process() {
        let (mut vm, env) = fresh();
        vm.allow_cap(Cap::Proc);
        let src = if cfg!(windows) {
            "r = exec(\"cmd\" \"/c\" \"echo\" \"hi\").\ntrim(get(\"out\" r))."
        } else {
            "r = exec(\"sh\" \"-c\" \"echo hi\").\ntrim(get(\"out\" r))."
        };
        let v = run(&mut vm, &env, src).unwrap();
        assert_eq!(v.render(), "hi");
    }

    // ------------------------------------------------------------ patterns

    #[test]
    fn literal_and_wildcard_patterns_dispatch() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "fact(0) = 1.\nfact(n) = n * fact(n - 1).\nfact(5).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "120");

        let v = run(
            &mut vm,
            &env,
            "kind(0 | 1) = \"reset\".\nkind(_) = \"other\".\nlist(kind(0) kind(1) kind(2)).",
        )
        .unwrap();
        assert_eq!(v.render(), "(\"reset\" \"reset\" \"other\")");

        // literal equality follows val_eq: 1 matches 1.0
        let v = run(
            &mut vm,
            &env,
            "eq1(1) = \"one\".\neq1(_) = \"no\".\neq1(1.0).",
        )
        .unwrap();
        assert_eq!(v.render(), "one");

        // nil is a scalar literal, [] is the empty list
        let v = run(
            &mut vm,
            &env,
            "z(nil) = \"nil\".\nz([]) = \"empty\".\nz(_) = \"other\".\nlist(z(nil) z(list()) z(0)).",
        )
        .unwrap();
        assert_eq!(v.render(), "(\"nil\" \"empty\" \"other\")");
    }

    #[test]
    fn list_patterns_match_head_tail_and_exact_length() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "len2([]) = 0.\nlen2([_ | rest]) = 1 + len2(rest).\nlen2(list(1 2 3)).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "3");

        let v = run(
            &mut vm,
            &env,
            "first2([a b]) = list(a b).\nfirst2([a | _]) = list(a).\nfirst2([]) = list().\nlist(first2(list(7 8)) first2(list(7 8 9))).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "((7 8) (7))");

        let v = run(
            &mut vm,
            &env,
            "nested([[a | as] | rest]) = a.\nnested(list(list(4 5) 6)).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "4");
    }

    #[test]
    fn repeated_variable_is_an_equality_constraint() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "pair(x x) = true.\npair(_ _) = false.\nlist(pair(2 2) pair(2 3) pair(\"a\" \"a\")).",
        )
        .unwrap();
        assert_eq!(v.render(), "(true false true)");

        let v = run(
            &mut vm,
            &env,
            "same([x x]) = true.\nsame(_) = false.\nlist(same(list(1 1)) same(list(1 2))).",
        )
        .unwrap();
        assert_eq!(v.render(), "(true false)");
    }

    #[test]
    fn map_patterns_are_open_and_bind_fields() {
        let (mut vm, env) = fresh();
        let v = run(
            &mut vm,
            &env,
            "record Point(x y).\narea({x y}) = x * y.\narea(Point(3 4)).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "12");
        let v = run(
            &mut vm,
            &env,
            "g({a}) = a.\ng(_) = nil.\nlist(g(dict(:a 5 :b 9)) g(dict(:b 9))).",
        )
        .unwrap();
        assert_eq!(v.to_string(), "(5 nil)");
    }

    #[test]
    fn guarded_patterns_fall_through_in_clause_order() {
        let (mut vm, env) = fresh();
        // same pattern, guards; a false guard must fall through, never E-ARITY
        let v = run(
            &mut vm,
            &env,
            "sign(x) = \"neg\" when x < 0.\nsign(x) = \"zero\" when x = 0.\nsign(_) = \"pos\".\nsign(-3) + \" \" + sign(0) + \" \" + sign(7).",
        )
        .unwrap();
        assert_eq!(v.render(), "neg zero pos");

        // pattern mismatch is normal control flow, not a type error
        let v = run(
            &mut vm,
            &env,
            "f(0) = \"zero\" when true.\nf(1) = \"one\" when false.\nf(x) = \"caught: \" + str(x).\nf(1).",
        )
        .unwrap();
        assert_eq!(v.render(), "caught: 1");

        // no clause matches -> E-ARITY, as before
        let e = run(&mut vm, &env, "f(0) = 1.\nf(x) = 2 when x > 0.\nf(-1).").unwrap_err();
        assert_eq!(e.kind, ErrKind::Arity);
        assert!(e.msg.contains("no clause"), "{}", e.msg);
    }

    #[test]
    fn decision_tree_agrees_with_a_linear_reference() {
        use crate::run_source;
        use crate::value::Scope;
        // A small mixed matrix exercised both with and without bytecode.
        let src = "test(x y) = \"near\" when x = y.\n\
                   test([a | _] 0) = \"head0\".\n\
                   test(0 [b | _]) = \"0head\".\n\
                   test(0 0) = \"zero\".\n\
                   test(_ _) = \"other\".\n\
                   list(test(1 1) test(list(9 8) 0) test(0 list(2)) test(0 0) test(1 2)).";
        for no_vm in [false, true] {
            let mut vm = Vm::new();
            if no_vm {
                vm.vm_disabled = true;
            }
            let env = Scope::child(None);
            let v = run_source(&mut vm, src, &env).unwrap();
            assert_eq!(
                v.render(),
                "(\"near\" \"head0\" \"0head\" \"near\" \"other\")",
                "no_vm={no_vm}"
            );
        }
    }
}

/// W5 helpers: every effect either goes through the host vtable (when
/// `vm.host` is `Some`) or through the historical native OS path.
fn effect_error(cap: Cap, op: &str, subject: &str, e: HookError) -> Error {
    match e {
        HookError::Missing(hook) => Error::new(
            ErrKind::Capability,
            format!(
                "`{}` is not provided by this host (missing `{}` hook for :{})",
                op,
                hook,
                cap.key()
            ),
        )
        .hint(
            "install a host vtable that implements this hook (brev_eval_ctx / Vm::host); \
             the native fallback exists only for :fs :proc :time :rand :env",
        ),
        HookError::Failed(msg) => Error::new(ErrKind::Io, format!("{} {:?}: {}", op, subject, msg)),
    }
}

fn net_host_missing(op: &str) -> Error {
    Error::new(
        ErrKind::Capability,
        format!("`{}` needs a host vtable for :net (none installed)", op),
    )
    .hint("run through brev_eval_ctx / the CLI (which provide a std::net host), or install a net host")
}

fn fs_read_text(host: Option<HostHandle>, path: &str) -> Result<String, Error> {
    let bytes = match host {
        Some(h) => h
            .fs_read(path)
            .map_err(|e| effect_error(Cap::Fs, "read", path, e))?,
        None => std::fs::read(path)
            .map_err(|e| Error::new(ErrKind::Io, format!("read {:?}: {}", path, e)))?,
    };
    String::from_utf8(bytes).map_err(|_| {
        Error::new(
            ErrKind::Io,
            format!("read {:?}: stream did not contain valid UTF-8", path),
        )
    })
}

fn fs_write_bytes(host: Option<HostHandle>, path: &str, data: &str) -> Result<i64, Error> {
    match host {
        Some(h) => h
            .fs_write(path, data.as_bytes())
            .map_err(|e| effect_error(Cap::Fs, "write", path, e)),
        None => std::fs::write(path, data)
            .map(|_| data.len() as i64)
            .map_err(|e| Error::new(ErrKind::Io, format!("write {:?}: {}", path, e))),
    }
}

fn fs_ls_names(host: Option<HostHandle>, dir: &str) -> Result<Vec<String>, Error> {
    match host {
        Some(h) => h
            .fs_ls(dir)
            .map_err(|e| effect_error(Cap::Fs, "ls", dir, e)),
        None => {
            let read = std::fs::read_dir(dir)
                .map_err(|e| Error::new(ErrKind::Io, format!("ls {:?}: {}", dir, e)))?;
            Ok(read
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect())
        }
    }
}

fn fs_stat_path(host: Option<HostHandle>, path: &str) -> Result<Stat, Error> {
    match host {
        Some(h) => h
            .fs_stat(path)
            .map_err(|e| effect_error(Cap::Fs, "stat", path, e)),
        None => match std::fs::metadata(path) {
            Ok(meta) => Ok(Stat {
                exists: true,
                is_dir: meta.is_dir(),
                is_file: meta.is_file(),
                size: meta.len() as i64,
            }),
            Err(_) => Ok(Stat::default()),
        },
    }
}

fn fs_mkdir_path(host: Option<HostHandle>, path: &str) -> Result<(), Error> {
    match host {
        Some(h) => h
            .fs_mkdir(path)
            .map_err(|e| effect_error(Cap::Fs, "mkdir", path, e)),
        None => std::fs::create_dir_all(path)
            .map_err(|e| Error::new(ErrKind::Io, format!("mkdir {:?}: {}", path, e))),
    }
}

/// Canonicalization is an identity detail of `load`; a host that only exposes
/// `fs_read` is allowed to omit it (the raw path is used as the module key).
fn fs_canonicalize_path(host: Option<HostHandle>, path: &str) -> String {
    match host {
        Some(h) => match h.fs_canonicalize(path) {
            Ok(p) => p,
            Err(_) => path.to_string(),
        },
        None => std::fs::canonicalize(path)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| path.to_string()),
    }
}

const DEFAULT_NET_TIMEOUT_MS: i32 = 5000;
const MAX_NET_CHUNK: usize = 1 << 20;
const MAX_HTTP_BYTES: usize = 8 << 20;

fn net_timeout_arg(op: &str, arg: Option<&Val>) -> Result<i32, Error> {
    match arg {
        None => Ok(DEFAULT_NET_TIMEOUT_MS),
        Some(v) => {
            let t = need_int(op, v)?;
            if t <= 0 {
                return Err(Error::new(
                    ErrKind::Type,
                    format!("`{}`: timeout_ms must be a positive integer", op),
                ));
            }
            Ok(t.min(i32::MAX as i64) as i32)
        }
    }
}

fn http_error_dict(message: impl Into<String>) -> Val {
    Val::map(vec![
        (Val::string("status"), Val::Int(0)),
        (Val::string("headers"), Val::map(Vec::new())),
        (Val::string("body"), Val::string("")),
        (Val::string("error"), Val::string(message.into())),
    ])
}

/// Parse `http://host[:port][/path]` without dependencies.
fn parse_http_url(url: &str) -> Result<(String, u16, String, String), String> {
    let rest = if let Some(rest) = url.strip_prefix("http://") {
        rest
    } else if url.starts_with("https://") {
        return Err(format!(
            "https is not supported by http_get (no TLS in the 0-dependency core): {}",
            url
        ));
    } else {
        return Err(format!("http_get expects an http:// URL, got {:?}", url));
    };
    let (authority, path) = match rest.find('/') {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("http_get: URL has no host".to_string());
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let Some(end) = inner.find(']') else {
            return Err("http_get: unterminated IPv6 host".to_string());
        };
        let host = &inner[..end];
        let tail = &inner[end + 1..];
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| format!("http_get: bad port {:?}", p))?
        } else if tail.is_empty() {
            80
        } else {
            return Err("http_get: garbage after IPv6 host".to_string());
        };
        (host.to_string(), port)
    } else if let Some(pos) = authority.rfind(':') {
        let port_text = &authority[pos + 1..];
        let port = port_text
            .parse::<u16>()
            .map_err(|_| format!("http_get: bad port {:?}", port_text))?;
        (authority[..pos].to_string(), port)
    } else {
        (authority.to_string(), 80)
    };
    if port == 0 {
        return Err("http_get: port 0 is invalid".to_string());
    }
    Ok((host, port, path.to_string(), authority.to_string()))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = find_subslice(data, b"\r\n") else {
            return Err("truncated chunked body (no chunk-size line)".to_string());
        };
        let line = std::str::from_utf8(&data[..pos])
            .map_err(|_| "chunked body: non-UTF-8 chunk size".to_string())?;
        let size_text = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| format!("chunked body: bad chunk size {:?}", size_text))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            return Err("truncated chunked body (short chunk)".to_string());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

/// Turn a raw HTTP/1.1 response into `{status headers body}`; headers use
/// lower-case names, repeated headers are joined with ", " in wire order.
fn parse_http_response(data: &[u8]) -> Result<Val, String> {
    let sep = find_subslice(data, b"\r\n\r\n")
        .map(|p| (p, 4usize))
        .or_else(|| find_subslice(data, b"\n\n").map(|p| (p, 2usize)))
        .ok_or_else(|| "malformed HTTP response: no header terminator".to_string())?;
    let head = String::from_utf8_lossy(&data[..sep.0]).into_owned();
    let mut body = data[sep.0 + sep.1..].to_vec();
    let mut lines = head.split('\n').map(|l| l.trim_end_matches('\r'));
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let _version = parts
        .next()
        .ok_or_else(|| "malformed status line".to_string())?;
    let code_text = parts
        .next()
        .ok_or_else(|| "malformed status line".to_string())?;
    let status = code_text
        .parse::<i64>()
        .map_err(|_| format!("malformed HTTP status {:?}", code_text))?;
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let key = name.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if let Some(existing) = headers.iter_mut().find(|(k, _)| *k == key) {
            existing.1.push_str(", ");
            existing.1.push_str(&value);
        } else {
            headers.push((key, value));
        }
    }
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        body = decode_chunked(&body)?;
    } else if let Some((_, value)) = headers.iter().find(|(k, _)| k == "content-length") {
        if let Ok(expected) = value.trim().parse::<usize>() {
            if body.len() > expected {
                body.truncate(expected);
            }
        }
    }
    let header_map: Vec<(Val, Val)> = headers
        .into_iter()
        .map(|(k, v)| (Val::string(k), Val::string(v)))
        .collect();
    Ok(Val::map(vec![
        (Val::string("status"), Val::Int(status)),
        (Val::string("headers"), Val::map(header_map)),
        (
            Val::string("body"),
            Val::string(String::from_utf8_lossy(&body).into_owned()),
        ),
    ]))
}

fn http_get_builtin(host: Option<HostHandle>, args: &[Val]) -> Result<Val, Error> {
    if args.is_empty() || args.len() > 2 {
        return Err(Error::new(
            ErrKind::Arity,
            format!("`http_get` expects 1 or 2 arguments, got {}", args.len()),
        )
        .hint("http_get(url [timeout_ms]) -> {status headers body}"));
    }
    let url = need_str("http_get", &args[0])?.to_string();
    let timeout = net_timeout_arg("http_get", args.get(1))?;
    // Capability refusal (no host at all) happens before touching anything.
    let Some(host) = host else {
        return Err(net_host_missing("http_get"));
    };
    let (hostname, port, path, authority) = match parse_http_url(&url) {
        Ok(parts) => parts,
        Err(msg) => return Ok(http_error_dict(msg)),
    };
    let fd = match host.net_connect(&hostname, port as i32, timeout) {
        Ok(fd) => fd,
        Err(e @ HookError::Missing(_)) => {
            return Err(effect_error(Cap::Net, "http_get", &url, e));
        }
        Err(e) => return Ok(http_error_dict(e.message())),
    };
    let exchange = http_exchange(host, fd, &authority, &path);
    // Always close the socket, including send/recv/parse failures and oversize.
    let _ = host.net_close(fd);
    match exchange {
        Ok(bytes) => match parse_http_response(&bytes) {
            Ok(value) => Ok(value),
            Err(msg) => Ok(http_error_dict(msg)),
        },
        Err(HookError::Missing(hook)) => Err(effect_error(
            Cap::Net,
            "http_get",
            &url,
            HookError::Missing(hook),
        )),
        Err(e) => Ok(http_error_dict(e.message())),
    }
}

/// True once a complete HTTP/1.1 response is buffered: headers plus either the
/// declared `Content-Length` bytes or a decodable chunked body. Lets `http_get`
/// finish even if a server ignores `Connection: close` and keeps the socket open.
fn http_response_complete(data: &[u8]) -> bool {
    let Some((pos, sep)) = find_subslice(data, b"\r\n\r\n")
        .map(|p| (p, 4usize))
        .or_else(|| find_subslice(data, b"\n\n").map(|p| (p, 2usize)))
    else {
        return false;
    };
    let head = String::from_utf8_lossy(&data[..pos]);
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in head.split('\n').skip(1) {
        let line = line.trim_end_matches('\r');
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        } else if name == "content-length" {
            content_length = value.parse::<usize>().ok();
        }
    }
    let body = &data[pos + sep..];
    if chunked {
        return decode_chunked(body).is_ok();
    }
    if let Some(expected) = content_length {
        return body.len() >= expected;
    }
    false
}

fn http_exchange(
    host: HostHandle,
    fd: i64,
    authority: &str,
    path: &str,
) -> Result<Vec<u8>, HookError> {
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: brev/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        path,
        authority,
        env!("CARGO_PKG_VERSION")
    );
    let sent = host.net_send(fd, request.as_bytes())?;
    if sent != request.len() as i64 {
        return Err(HookError::Failed(format!(
            "short write: sent {} of {} bytes",
            sent,
            request.len()
        )));
    }
    let mut data = Vec::new();
    loop {
        let (chunk, closed) = host.net_recv(fd, 65536)?;
        if !chunk.is_empty() {
            data.extend_from_slice(&chunk);
            if data.len() > MAX_HTTP_BYTES {
                return Err(HookError::Failed(format!(
                    "HTTP response exceeds {} bytes",
                    MAX_HTTP_BYTES
                )));
            }
            if http_response_complete(&data) {
                break;
            }
        }
        if closed || chunk.is_empty() {
            break;
        }
    }
    Ok(data)
}

/// glob без зависимостей: `*`, `?`, `**` — сегментный матчер поверх обхода каталога.
/// Канонический разделитель BREV — прямой слэш: скрипт должен одинаково
/// работать и на Linux, и на Windows (там `\` иначе ломает glob и сравнения).
fn unix_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn glob_paths(pattern: &str, host: Option<HostHandle>) -> Vec<String> {
    // Обход в СТРОКОВОМ пространстве с единым разделителем `/`: PathBuf на Windows
    // подмешивает `\\`, и тогда сравнение с шаблоном и `**` перестают работать.
    fn name_matches(name: &str, pattern: &str) -> bool {
        let name: Vec<char> = name.chars().collect();
        let spec: Vec<char> = pattern.chars().collect();
        fn walk(n: &[char], p: &[char]) -> bool {
            match (n.first(), p.first()) {
                (_, None) => n.is_empty(),
                (_, Some('*')) => walk(n, &p[1..]) || (!n.is_empty() && walk(&n[1..], p)),
                (Some(c), Some('?')) => *c != '/' && walk(&n[1..], &p[1..]),
                (Some(c), Some(pc)) => *c == *pc && walk(&n[1..], &p[1..]),
                (None, Some(_)) => false,
            }
        }
        walk(&name, &spec)
    }

    fn entries(host: Option<HostHandle>, dir: &str) -> Vec<(String, String, bool)> {
        let probe = if dir.is_empty() { "." } else { dir };
        let names: Vec<String> = match host {
            Some(h) => match h.fs_ls(probe) {
                Ok(names) => names,
                Err(_) => return Vec::new(),
            },
            None => match std::fs::read_dir(probe) {
                Ok(read) => read
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().to_string())
                    .collect(),
                Err(_) => return Vec::new(),
            },
        };
        let mut out = Vec::new();
        for name in names {
            let full = if dir.is_empty() || dir == "/" {
                format!("{}{}", if dir == "/" { "/" } else { "" }, name)
            } else {
                format!("{dir}/{name}")
            };
            let is_dir = match host {
                Some(h) => h.fs_stat(&full).map(|s| s.is_dir).unwrap_or(false),
                None => std::path::Path::new(&full).is_dir(),
            };
            out.push((name, full, is_dir));
        }
        out
    }

    fn walk(host: Option<HostHandle>, dir: &str, components: &[&str], results: &mut Vec<String>) {
        let Some((head, rest)) = components.split_first() else {
            if !dir.is_empty() {
                results.push(dir.to_string());
            }
            return;
        };
        if *head == "**" {
            // ноль каталогов и любая их глубина
            if !dir.is_empty() && rest.is_empty() {
                results.push(dir.to_string());
            }
            walk(host, dir, rest, results);
            for (_, full, is_dir) in entries(host, dir) {
                if is_dir {
                    walk(host, &full, components, results);
                }
            }
            return;
        }
        for (name, full, is_dir) in entries(host, dir) {
            if !name_matches(&name, head) {
                continue;
            }
            if rest.is_empty() {
                results.push(full);
            } else if is_dir {
                walk(host, &full, rest, results);
            }
        }
    }

    let pattern = unix_path(pattern);
    let (base, rest) = if let Some(tail) = pattern.strip_prefix('/') {
        (String::from("/"), tail)
    } else {
        (String::new(), pattern.as_str())
    };
    let components: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
    let mut out = Vec::new();
    if components.is_empty() {
        return out;
    }
    // Фиксированная часть шаблона (без `*`/`?`) становится базой обхода —
    // иначе абсолютный путь и `..` не находятся.
    let mut base = base;
    let mut index = 0;
    while index < components.len()
        && !components[index].contains('*')
        && !components[index].contains('?')
    {
        base = if base.is_empty() {
            components[index].to_string()
        } else if base == "/" {
            format!("/{}", components[index])
        } else {
            format!("{base}/{}", components[index])
        };
        index += 1;
    }
    walk(host, &base, &components[index..], &mut out);
    out.sort();
    out.dedup();
    out
}
