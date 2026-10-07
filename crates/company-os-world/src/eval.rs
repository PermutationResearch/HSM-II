//! The evaluator: forms to values, under a fuel budget and a depth bound.
//!
//! Nothing here performs I/O. The only effects a program can have are reads
//! and buffered writes against the [`StateTxn`] the host hands in; the host
//! decides whether to commit them.

use std::rc::Rc;

use crate::builtins;
use crate::state::StateTxn;
use crate::value::Value;
use crate::{ErrorKind, WorldError};

/// Deepest evaluation nesting allowed (forms and calls combined).
pub const MAX_EVAL_DEPTH: usize = 400;

/// Special forms: evaluated by the interpreter, not called.
pub const SPECIAL_FORMS: &[&str] = &[
    "quote", "if", "when", "when-not", "cond", "let", "fn", "do", "and", "or", "->", "->>", "defn",
];

/// A closure.
pub struct Lambda {
    pub name: Option<Rc<str>>,
    pub params: Vec<Rc<str>>,
    pub rest: Option<Rc<str>>,
    pub body: Rc<Vec<Value>>,
    pub env: Rc<Env>,
}

/// A parsed world definition, ready to call.
#[derive(Clone, Debug)]
pub struct CompiledDef {
    pub name: Rc<str>,
    pub doc: String,
    pub params: Vec<Rc<str>>,
    pub rest: Option<Rc<str>>,
    pub body: Rc<Vec<Value>>,
}

/// Resolves the names of world definitions visible to a program.
pub trait DefinitionSource {
    fn lookup(&self, name: &str) -> Option<Rc<CompiledDef>>;
}

/// A lexical environment frame.
#[derive(Default)]
pub struct Env {
    name: Option<Rc<str>>,
    value: Option<Value>,
    parent: Option<Rc<Env>>,
}

impl Env {
    pub fn root() -> Rc<Env> {
        Rc::new(Env::default())
    }

    pub fn bind(parent: &Rc<Env>, name: Rc<str>, value: Value) -> Rc<Env> {
        Rc::new(Env {
            name: Some(name),
            value: Some(value),
            parent: Some(parent.clone()),
        })
    }

    pub fn lookup(&self, name: &str) -> Option<Value> {
        let mut frame = self;
        loop {
            if frame.name.as_deref() == Some(name) {
                return frame.value.clone();
            }
            frame = frame.parent.as_deref()?;
        }
    }
}

/// Per-call limits and context.
#[derive(Clone, Debug)]
pub struct CallOptions {
    /// Evaluation steps allowed for the whole call.
    pub fuel: u64,
    /// Whether state-writing builtins may run.
    pub allow_writes: bool,
    /// The clock value `now-ms` returns. Supplied by the host so that a call
    /// is a pure function of its inputs.
    pub now_ms: i64,
}

impl Default for CallOptions {
    fn default() -> Self {
        CallOptions {
            fuel: 200_000,
            allow_writes: false,
            now_ms: 0,
        }
    }
}

pub struct Interp<'a> {
    defs: &'a dyn DefinitionSource,
    pub(crate) state: &'a mut StateTxn,
    pub(crate) allow_writes: bool,
    pub(crate) now_ms: i64,
    fuel_limit: u64,
    fuel_used: u64,
    depth: usize,
}

impl<'a> Interp<'a> {
    pub fn new(defs: &'a dyn DefinitionSource, state: &'a mut StateTxn, options: &CallOptions) -> Self {
        Interp {
            defs,
            state,
            allow_writes: options.allow_writes,
            now_ms: options.now_ms,
            fuel_limit: options.fuel,
            fuel_used: 0,
            depth: 0,
        }
    }

    pub fn fuel_used(&self) -> u64 {
        self.fuel_used
    }

    /// Charges `amount` evaluation steps.
    pub fn tick(&mut self, amount: u64) -> Result<(), WorldError> {
        self.fuel_used = self.fuel_used.saturating_add(amount);
        if self.fuel_used > self.fuel_limit {
            return Err(WorldError::new(
                ErrorKind::Fuel,
                format!("ran out of fuel after {} steps", self.fuel_limit),
            ));
        }
        Ok(())
    }

    fn enter(&mut self) -> Result<(), WorldError> {
        self.depth += 1;
        if self.depth > MAX_EVAL_DEPTH {
            self.depth -= 1;
            return Err(WorldError::new(
                ErrorKind::Depth,
                format!("evaluation nested deeper than {MAX_EVAL_DEPTH}"),
            ));
        }
        Ok(())
    }

    /// Evaluates a sequence of forms, returning the last value.
    pub fn eval_body(&mut self, body: &[Value], env: &Rc<Env>) -> Result<Value, WorldError> {
        let mut last = Value::Nil;
        for form in body {
            last = self.eval(form, env)?;
        }
        Ok(last)
    }

    pub fn eval(&mut self, form: &Value, env: &Rc<Env>) -> Result<Value, WorldError> {
        self.tick(1)?;
        self.enter()?;
        let result = self.eval_inner(form, env);
        self.depth -= 1;
        result
    }

    fn resolve(&self, name: &str, env: &Rc<Env>) -> Result<Value, WorldError> {
        if let Some(value) = env.lookup(name) {
            return Ok(value);
        }
        if let Some(builtin) = builtins::lookup(name) {
            return Ok(Value::Builtin(builtin));
        }
        if self.defs.lookup(name).is_some() {
            return Ok(Value::Definition(Rc::from(name)));
        }
        if SPECIAL_FORMS.contains(&name) {
            return Err(WorldError::new(
                ErrorKind::Syntax,
                format!("{name} is a special form and cannot be used as a value"),
            ));
        }
        Err(WorldError::new(ErrorKind::Unbound, format!("unknown name '{name}'")))
    }

    fn eval_inner(&mut self, form: &Value, env: &Rc<Env>) -> Result<Value, WorldError> {
        match form {
            Value::Symbol(name) => self.resolve(name, env),
            Value::Vector(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items.iter() {
                    out.push(self.eval(item, env)?);
                }
                Ok(Value::vector(out))
            }
            Value::List(items) => {
                let Some(head) = items.first() else {
                    return Ok(Value::list(Vec::new()));
                };
                if let Value::Symbol(name) = head {
                    if env.lookup(name).is_none() {
                        if let Some(result) = self.special_form(name, &items[1..], env) {
                            return result;
                        }
                    }
                }
                let callee = self.eval(head, env)?;
                let mut args = Vec::with_capacity(items.len() - 1);
                for arg in &items[1..] {
                    args.push(self.eval(arg, env)?);
                }
                self.apply(&callee, args)
            }
            other => Ok(other.clone()),
        }
    }

    /// Calls a function value.
    pub fn apply(&mut self, callee: &Value, args: Vec<Value>) -> Result<Value, WorldError> {
        self.enter()?;
        let result = self.apply_inner(callee, args);
        self.depth -= 1;
        result
    }

    fn apply_inner(&mut self, callee: &Value, args: Vec<Value>) -> Result<Value, WorldError> {
        match callee {
            Value::Builtin(name) => builtins::call(self, name, args),
            Value::Lambda(lambda) => {
                let mut env = bind_params(&lambda.env, &lambda.params, &lambda.rest, args, lambda.name.as_deref())?;
                if let Some(name) = &lambda.name {
                    env = Env::bind(&env, name.clone(), Value::Lambda(lambda.clone()));
                }
                let body = lambda.body.clone();
                self.eval_body(&body, &env)
            }
            Value::Definition(name) => {
                let def = self
                    .defs
                    .lookup(name)
                    .ok_or_else(|| WorldError::new(ErrorKind::Unbound, format!("unknown definition '{name}'")))?;
                self.call_definition(&def, args)
            }
            Value::Keyword(key) => {
                let mut full = vec![Value::Nil, Value::Str(key.clone())];
                if args.is_empty() || args.len() > 2 {
                    return Err(WorldError::arity(format!(":{key} takes a map and an optional default")));
                }
                let mut args = args.into_iter();
                full[0] = args.next().unwrap_or(Value::Nil);
                full.extend(args);
                builtins::call(self, "get", full)
            }
            Value::Map(_) => {
                if args.is_empty() || args.len() > 2 {
                    return Err(WorldError::arity("a map called as a function takes a key and an optional default"));
                }
                let mut full = vec![callee.clone()];
                full.extend(args);
                builtins::call(self, "get", full)
            }
            other => Err(WorldError::type_error(format!("{other} is not a function"))),
        }
    }

    /// Calls a world definition, recording it on the error stack if it fails.
    pub fn call_definition(&mut self, def: &CompiledDef, args: Vec<Value>) -> Result<Value, WorldError> {
        let env = bind_params(&Env::root(), &def.params, &def.rest, args, Some(&def.name))?;
        let body = def.body.clone();
        self.eval_body(&body, &env).map_err(|mut err| {
            err.stack.push(def.name.to_string());
            err
        })
    }

    fn special_form(&mut self, name: &str, args: &[Value], env: &Rc<Env>) -> Option<Result<Value, WorldError>> {
        Some(match name {
            "quote" => match args {
                [form] => Ok(form.clone()),
                _ => Err(WorldError::syntax("(quote form) takes one form")),
            },
            "if" => self.eval_if(args, env),
            "when" | "when-not" => {
                let Some((test, body)) = args.split_first() else {
                    return Some(Err(WorldError::syntax(format!("({name} test body...) needs a test"))));
                };
                match self.eval(test, env) {
                    Err(e) => Err(e),
                    Ok(t) if t.truthy() == (name == "when") => self.eval_body(body, env),
                    Ok(_) => Ok(Value::Nil),
                }
            }
            "cond" => self.eval_cond(args, env),
            "let" => self.eval_let(args, env),
            "fn" => make_lambda(args, env),
            "do" => self.eval_body(args, env),
            "and" => {
                let mut last = Value::Bool(true);
                for arg in args {
                    match self.eval(arg, env) {
                        Err(e) => return Some(Err(e)),
                        Ok(v) if !v.truthy() => return Some(Ok(v)),
                        Ok(v) => last = v,
                    }
                }
                Ok(last)
            }
            "or" => {
                let mut last = Value::Nil;
                for arg in args {
                    match self.eval(arg, env) {
                        Err(e) => return Some(Err(e)),
                        Ok(v) if v.truthy() => return Some(Ok(v)),
                        Ok(v) => last = v,
                    }
                }
                Ok(last)
            }
            "->" | "->>" => match thread_forms(name == "->>", args) {
                Ok(form) => self.eval(&form, env),
                Err(e) => Err(e),
            },
            "defn" => Err(WorldError::syntax(
                "defn is only allowed as the top-level form of a definition",
            )),
            _ => return None,
        })
    }

    fn eval_if(&mut self, args: &[Value], env: &Rc<Env>) -> Result<Value, WorldError> {
        let (test, then, otherwise) = match args {
            [test, then] => (test, then, None),
            [test, then, otherwise] => (test, then, Some(otherwise)),
            _ => return Err(WorldError::syntax("(if test then else?) takes two or three forms")),
        };
        if self.eval(test, env)?.truthy() {
            self.eval(then, env)
        } else if let Some(otherwise) = otherwise {
            self.eval(otherwise, env)
        } else {
            Ok(Value::Nil)
        }
    }

    fn eval_cond(&mut self, args: &[Value], env: &Rc<Env>) -> Result<Value, WorldError> {
        if args.len() % 2 != 0 {
            return Err(WorldError::syntax("(cond test expr ...) needs pairs"));
        }
        for pair in args.chunks(2) {
            let is_else = matches!(&pair[0], Value::Keyword(k) if &**k == "else");
            if is_else || self.eval(&pair[0], env)?.truthy() {
                return self.eval(&pair[1], env);
            }
        }
        Ok(Value::Nil)
    }

    fn eval_let(&mut self, args: &[Value], env: &Rc<Env>) -> Result<Value, WorldError> {
        let Some((Value::Vector(bindings), body)) = args.split_first() else {
            return Err(WorldError::syntax("(let [name value ...] body...) needs a binding vector"));
        };
        if bindings.len() % 2 != 0 {
            return Err(WorldError::syntax("let bindings need name/value pairs"));
        }
        let mut scope = env.clone();
        for pair in bindings.chunks(2) {
            let Value::Symbol(name) = &pair[0] else {
                return Err(WorldError::syntax(format!("let can only bind names, got {}", pair[0])));
            };
            let value = self.eval(&pair[1], &scope)?;
            scope = Env::bind(&scope, name.clone(), value);
        }
        self.eval_body(body, &scope)
    }
}

/// Parses a parameter vector into names and an optional `& rest` name.
pub fn parse_params(params: &[Value]) -> Result<(Vec<Rc<str>>, Option<Rc<str>>), WorldError> {
    let mut names: Vec<Rc<str>> = Vec::new();
    let mut rest = None;
    let mut iter = params.iter();
    while let Some(param) = iter.next() {
        let Value::Symbol(name) = param else {
            return Err(WorldError::syntax(format!("parameters must be names, got {param}")));
        };
        if &**name == "&" {
            match (iter.next(), iter.next()) {
                (Some(Value::Symbol(rest_name)), None) if &**rest_name != "&" => {
                    rest = Some(rest_name.clone());
                }
                _ => return Err(WorldError::syntax("& must be followed by exactly one name")),
            }
            continue;
        }
        if names.iter().any(|n| n == name) || rest.as_ref() == Some(name) {
            return Err(WorldError::syntax(format!("parameter '{name}' appears twice")));
        }
        names.push(name.clone());
    }
    Ok((names, rest))
}

fn bind_params(
    parent: &Rc<Env>,
    params: &[Rc<str>],
    rest: &Option<Rc<str>>,
    args: Vec<Value>,
    name: Option<&str>,
) -> Result<Rc<Env>, WorldError> {
    let label = name.unwrap_or("fn");
    if args.len() < params.len() || (rest.is_none() && args.len() > params.len()) {
        let expected = if rest.is_some() {
            format!("at least {}", params.len())
        } else {
            params.len().to_string()
        };
        return Err(WorldError::arity(format!(
            "{label} takes {expected} argument(s), got {}",
            args.len()
        )));
    }
    let mut env = parent.clone();
    let mut args = args.into_iter();
    for param in params {
        env = Env::bind(&env, param.clone(), args.next().unwrap_or(Value::Nil));
    }
    if let Some(rest) = rest {
        env = Env::bind(&env, rest.clone(), Value::list(args.collect()));
    }
    Ok(env)
}

fn make_lambda(args: &[Value], env: &Rc<Env>) -> Result<Value, WorldError> {
    let (name, args) = match args.split_first() {
        Some((Value::Symbol(name), rest)) => (Some(name.clone()), rest),
        _ => (None, args),
    };
    let Some((Value::Vector(params), body)) = args.split_first() else {
        return Err(WorldError::syntax("(fn name? [params] body...) needs a parameter vector"));
    };
    let (params, rest) = parse_params(params)?;
    Ok(Value::Lambda(Rc::new(Lambda {
        name,
        params,
        rest,
        body: Rc::new(body.to_vec()),
        env: env.clone(),
    })))
}

/// Rewrites `(-> x (f a) g)` into `(g (f x a))`, or `->>` into last position.
pub fn thread_forms(last: bool, args: &[Value]) -> Result<Value, WorldError> {
    let Some((first, steps)) = args.split_first() else {
        return Err(WorldError::syntax("threading needs an initial value"));
    };
    let mut acc = first.clone();
    for step in steps {
        acc = match step {
            Value::List(items) if !items.is_empty() => {
                let mut call = items.as_ref().clone();
                if last {
                    call.push(acc);
                } else {
                    call.insert(1, acc);
                }
                Value::list(call)
            }
            other => Value::list(vec![other.clone(), acc]),
        };
    }
    Ok(acc)
}
