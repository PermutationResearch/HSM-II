//! Builtin functions.
//!
//! Collection functions return vectors. Every builtin that walks a collection
//! charges fuel per element, and every builtin that builds a string or a
//! collection checks the size limits, so a program cannot exhaust the host.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::eval::Interp;
use crate::reader::map_from_pairs;
use crate::value::{compare, display_str, Map, MapKey, Value};
use crate::{ErrorKind, WorldError};

/// Largest collection a program may build.
pub const MAX_COLLECTION: usize = 100_000;
/// Longest string a program may build, in bytes.
pub const MAX_STRING_BYTES: usize = 1_000_000;

/// What a builtin may touch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BuiltinEffect {
    Pure,
    ReadsState,
    WritesState,
}

/// Every builtin and its effect.
pub const BUILTINS: &[(&str, BuiltinEffect)] = &[
    ("+", BuiltinEffect::Pure),
    ("-", BuiltinEffect::Pure),
    ("*", BuiltinEffect::Pure),
    ("/", BuiltinEffect::Pure),
    ("quot", BuiltinEffect::Pure),
    ("rem", BuiltinEffect::Pure),
    ("mod", BuiltinEffect::Pure),
    ("inc", BuiltinEffect::Pure),
    ("dec", BuiltinEffect::Pure),
    ("abs", BuiltinEffect::Pure),
    ("min", BuiltinEffect::Pure),
    ("max", BuiltinEffect::Pure),
    ("round", BuiltinEffect::Pure),
    ("floor", BuiltinEffect::Pure),
    ("ceil", BuiltinEffect::Pure),
    ("=", BuiltinEffect::Pure),
    ("not=", BuiltinEffect::Pure),
    ("<", BuiltinEffect::Pure),
    (">", BuiltinEffect::Pure),
    ("<=", BuiltinEffect::Pure),
    (">=", BuiltinEffect::Pure),
    ("compare", BuiltinEffect::Pure),
    ("not", BuiltinEffect::Pure),
    ("nil?", BuiltinEffect::Pure),
    ("some?", BuiltinEffect::Pure),
    ("number?", BuiltinEffect::Pure),
    ("integer?", BuiltinEffect::Pure),
    ("string?", BuiltinEffect::Pure),
    ("keyword?", BuiltinEffect::Pure),
    ("map?", BuiltinEffect::Pure),
    ("vector?", BuiltinEffect::Pure),
    ("fn?", BuiltinEffect::Pure),
    ("boolean?", BuiltinEffect::Pure),
    ("empty?", BuiltinEffect::Pure),
    ("zero?", BuiltinEffect::Pure),
    ("pos?", BuiltinEffect::Pure),
    ("neg?", BuiltinEffect::Pure),
    ("even?", BuiltinEffect::Pure),
    ("odd?", BuiltinEffect::Pure),
    ("contains?", BuiltinEffect::Pure),
    ("type", BuiltinEffect::Pure),
    ("str", BuiltinEffect::Pure),
    ("pr-str", BuiltinEffect::Pure),
    ("subs", BuiltinEffect::Pure),
    ("upper-case", BuiltinEffect::Pure),
    ("lower-case", BuiltinEffect::Pure),
    ("trim", BuiltinEffect::Pure),
    ("split", BuiltinEffect::Pure),
    ("join", BuiltinEffect::Pure),
    ("replace", BuiltinEffect::Pure),
    ("includes?", BuiltinEffect::Pure),
    ("starts-with?", BuiltinEffect::Pure),
    ("ends-with?", BuiltinEffect::Pure),
    ("parse-int", BuiltinEffect::Pure),
    ("parse-float", BuiltinEffect::Pure),
    ("keyword", BuiltinEffect::Pure),
    ("name", BuiltinEffect::Pure),
    ("list", BuiltinEffect::Pure),
    ("vector", BuiltinEffect::Pure),
    ("vec", BuiltinEffect::Pure),
    ("hash-map", BuiltinEffect::Pure),
    ("count", BuiltinEffect::Pure),
    ("first", BuiltinEffect::Pure),
    ("second", BuiltinEffect::Pure),
    ("last", BuiltinEffect::Pure),
    ("rest", BuiltinEffect::Pure),
    ("next", BuiltinEffect::Pure),
    ("nth", BuiltinEffect::Pure),
    ("get", BuiltinEffect::Pure),
    ("get-in", BuiltinEffect::Pure),
    ("assoc", BuiltinEffect::Pure),
    ("assoc-in", BuiltinEffect::Pure),
    ("dissoc", BuiltinEffect::Pure),
    ("update", BuiltinEffect::Pure),
    ("update-in", BuiltinEffect::Pure),
    ("conj", BuiltinEffect::Pure),
    ("cons", BuiltinEffect::Pure),
    ("concat", BuiltinEffect::Pure),
    ("into", BuiltinEffect::Pure),
    ("keys", BuiltinEffect::Pure),
    ("vals", BuiltinEffect::Pure),
    ("merge", BuiltinEffect::Pure),
    ("select-keys", BuiltinEffect::Pure),
    ("zipmap", BuiltinEffect::Pure),
    ("range", BuiltinEffect::Pure),
    ("take", BuiltinEffect::Pure),
    ("drop", BuiltinEffect::Pure),
    ("reverse", BuiltinEffect::Pure),
    ("sort", BuiltinEffect::Pure),
    ("sort-by", BuiltinEffect::Pure),
    ("distinct", BuiltinEffect::Pure),
    ("frequencies", BuiltinEffect::Pure),
    ("group-by", BuiltinEffect::Pure),
    ("map", BuiltinEffect::Pure),
    ("mapcat", BuiltinEffect::Pure),
    ("filter", BuiltinEffect::Pure),
    ("remove", BuiltinEffect::Pure),
    ("keep", BuiltinEffect::Pure),
    ("reduce", BuiltinEffect::Pure),
    ("some", BuiltinEffect::Pure),
    ("every?", BuiltinEffect::Pure),
    ("apply", BuiltinEffect::Pure),
    ("identity", BuiltinEffect::Pure),
    ("fail", BuiltinEffect::Pure),
    ("now-ms", BuiltinEffect::Pure),
    ("state-get", BuiltinEffect::ReadsState),
    ("state-has?", BuiltinEffect::ReadsState),
    ("state-keys", BuiltinEffect::ReadsState),
    ("state-put!", BuiltinEffect::WritesState),
    ("state-update!", BuiltinEffect::WritesState),
    ("state-delete!", BuiltinEffect::WritesState),
];

/// The static name of a builtin, if `name` is one.
pub fn lookup(name: &str) -> Option<&'static str> {
    BUILTINS.iter().find(|(n, _)| *n == name).map(|(n, _)| *n)
}

pub fn effect_of(name: &str) -> Option<BuiltinEffect> {
    BUILTINS.iter().find(|(n, _)| *n == name).map(|(_, e)| *e)
}

fn arity(name: &str, args: &[Value], min: usize, max: Option<usize>) -> Result<(), WorldError> {
    let ok = args.len() >= min && max.is_none_or(|m| args.len() <= m);
    if ok {
        return Ok(());
    }
    let expected = match max {
        Some(m) if m == min => format!("{min}"),
        Some(m) => format!("{min}-{m}"),
        None => format!("at least {min}"),
    };
    Err(WorldError::arity(format!(
        "{name} takes {expected} argument(s), got {}",
        args.len()
    )))
}

fn check_len(len: usize) -> Result<(), WorldError> {
    if len > MAX_COLLECTION {
        return Err(WorldError::new(
            ErrorKind::Limit,
            format!("collections are limited to {MAX_COLLECTION} elements"),
        ));
    }
    Ok(())
}

fn vec_out(items: Vec<Value>) -> Result<Value, WorldError> {
    check_len(items.len())?;
    Ok(Value::vector(items))
}

fn string_out(s: String) -> Result<Value, WorldError> {
    if s.len() > MAX_STRING_BYTES {
        return Err(WorldError::new(
            ErrorKind::Limit,
            format!("strings are limited to {MAX_STRING_BYTES} bytes"),
        ));
    }
    Ok(Value::Str(Rc::from(s)))
}

fn map_of(value: &Value, name: &str) -> Result<Map, WorldError> {
    match value {
        Value::Nil => Ok(Map::new()),
        Value::Map(m) => Ok(m.as_ref().clone()),
        other => Err(WorldError::type_error(format!(
            "{name} expects a map, got {}",
            other.type_name()
        ))),
    }
}

fn key_name(value: &Value) -> Result<String, WorldError> {
    match value {
        Value::Str(s) | Value::Keyword(s) | Value::Symbol(s) => Ok(s.to_string()),
        other => Err(WorldError::type_error(format!(
            "expected a string or keyword, got {}",
            other.type_name()
        ))),
    }
}

fn int_value(n: Option<i64>, what: &str) -> Result<Value, WorldError> {
    n.map(Value::Int).ok_or_else(|| {
        WorldError::new(ErrorKind::Arithmetic, format!("integer overflow in {what}"))
    })
}

fn arith(name: &str, args: &[Value]) -> Result<Value, WorldError> {
    let all_int = args.iter().all(|a| matches!(a, Value::Int(_)));
    for a in args {
        a.as_number()?;
    }
    match name {
        "+" | "*" => {
            if all_int {
                let mut acc: i64 = if name == "+" { 0 } else { 1 };
                for a in args {
                    let n = a.as_int()?;
                    let next = if name == "+" {
                        acc.checked_add(n)
                    } else {
                        acc.checked_mul(n)
                    };
                    acc = match next {
                        Some(v) => v,
                        None => return int_value(None, name),
                    };
                }
                Ok(Value::Int(acc))
            } else {
                let mut acc = if name == "+" { 0.0 } else { 1.0 };
                for a in args {
                    let n = a.as_number()?;
                    acc = if name == "+" { acc + n } else { acc * n };
                }
                Ok(Value::Float(acc))
            }
        }
        "-" => {
            arity(name, args, 1, None)?;
            if args.len() == 1 {
                return match &args[0] {
                    Value::Int(n) => int_value(n.checked_neg(), "-"),
                    other => Ok(Value::Float(-other.as_number()?)),
                };
            }
            if all_int {
                let mut acc = args[0].as_int()?;
                for a in &args[1..] {
                    acc = match acc.checked_sub(a.as_int()?) {
                        Some(v) => v,
                        None => return int_value(None, "-"),
                    };
                }
                Ok(Value::Int(acc))
            } else {
                let mut acc = args[0].as_number()?;
                for a in &args[1..] {
                    acc -= a.as_number()?;
                }
                Ok(Value::Float(acc))
            }
        }
        "/" => {
            arity(name, args, 1, None)?;
            let (mut acc, rest) = if args.len() == 1 {
                (Value::Int(1), args)
            } else {
                (args[0].clone(), &args[1..])
            };
            for d in rest {
                if d.as_number()? == 0.0 {
                    return Err(WorldError::new(ErrorKind::Arithmetic, "division by zero"));
                }
                acc = match (&acc, d) {
                    (Value::Int(a), Value::Int(b)) if a % b == 0 => {
                        int_value(a.checked_div(*b), "/")?
                    }
                    _ => Value::Float(acc.as_number()? / d.as_number()?),
                };
            }
            Ok(acc)
        }
        _ => unreachable!("arith called with {name}"),
    }
}

fn int_div(name: &str, args: &[Value]) -> Result<Value, WorldError> {
    arity(name, args, 2, Some(2))?;
    let (a, b) = (args[0].as_int()?, args[1].as_int()?);
    if b == 0 {
        return Err(WorldError::new(ErrorKind::Arithmetic, "division by zero"));
    }
    let r = match name {
        "quot" => a.checked_div(b),
        "rem" => a.checked_rem(b),
        _ => a
            .checked_rem_euclid(b)
            .map(|r| if b < 0 && r != 0 { r + b } else { r }),
    };
    int_value(r, name)
}

fn compare_chain(name: &str, args: &[Value]) -> Result<Value, WorldError> {
    arity(name, args, 1, None)?;
    for pair in args.windows(2) {
        let ord = compare(&pair[0], &pair[1])?;
        let ok = match name {
            "<" => ord == Ordering::Less,
            ">" => ord == Ordering::Greater,
            "<=" => ord != Ordering::Greater,
            _ => ord != Ordering::Less,
        };
        if !ok {
            return Ok(Value::Bool(false));
        }
    }
    Ok(Value::Bool(true))
}

/// Rounds half away from zero at `places` decimals, on the shortest decimal
/// form of `x`, so that `(round 2.345 2)` is 2.35 as a person expects rather
/// than 2.34 from the binary value 2.34499999….
fn round_to(x: f64, places: i64) -> f64 {
    let places = places.clamp(0, 15) as usize;
    if !x.is_finite() {
        return x;
    }
    let text = x.abs().to_string();
    let (int_part, frac_part) = text.split_once('.').unwrap_or((&text, ""));
    if frac_part.len() <= places {
        return x;
    }
    let digits = format!("{int_part}{}", &frac_part[..places]);
    let Ok(mut n) = digits.parse::<u128>() else {
        let factor = 10f64.powi(places as i32);
        return (x * factor).round() / factor;
    };
    if frac_part.as_bytes()[places] >= b'5' {
        n += 1;
    }
    let rounded = n as f64 / 10f64.powi(places as i32);
    if x < 0.0 {
        -rounded
    } else {
        rounded
    }
}

fn get(coll: &Value, key: &Value) -> Result<Option<Value>, WorldError> {
    Ok(match coll {
        Value::Nil => None,
        Value::Map(m) => match MapKey::from_value(key) {
            Ok(k) => m.get(&k).cloned(),
            Err(_) => None,
        },
        Value::Vector(items) | Value::List(items) => match key {
            Value::Int(i) if *i >= 0 => items.get(*i as usize).cloned(),
            _ => None,
        },
        Value::Str(s) => match key {
            Value::Int(i) if *i >= 0 => s
                .chars()
                .nth(*i as usize)
                .map(|c| Value::str(&c.to_string())),
            _ => None,
        },
        _ => None,
    })
}

fn assoc(coll: &Value, key: &Value, value: Value) -> Result<Value, WorldError> {
    match coll {
        Value::Nil | Value::Map(_) => {
            let mut m = map_of(coll, "assoc")?;
            m.insert(MapKey::from_value(key)?, value);
            check_len(m.len())?;
            Ok(Value::map(m))
        }
        Value::Vector(items) | Value::List(items) => {
            let i = key.as_int()?;
            let mut out = items.as_ref().clone();
            if i < 0 || i as usize > out.len() {
                return Err(WorldError::new(
                    ErrorKind::Index,
                    format!("index {i} is out of bounds"),
                ));
            }
            if i as usize == out.len() {
                out.push(value);
            } else {
                out[i as usize] = value;
            }
            vec_out(out)
        }
        other => Err(WorldError::type_error(format!(
            "cannot assoc into {}",
            other.type_name()
        ))),
    }
}

fn path_of(value: &Value) -> Result<Vec<Value>, WorldError> {
    let path = value.as_seq()?;
    if path.is_empty() {
        return Err(WorldError::type_error("a path needs at least one key"));
    }
    Ok(path)
}

fn assoc_in(coll: &Value, path: &[Value], value: Value) -> Result<Value, WorldError> {
    let (first, rest) = path.split_first().expect("non-empty path");
    if rest.is_empty() {
        return assoc(coll, first, value);
    }
    let inner = get(coll, first)?.unwrap_or(Value::Nil);
    let updated = assoc_in(&inner, rest, value)?;
    assoc(coll, first, updated)
}

fn sort_values(
    interp: &mut Interp,
    items: Vec<Value>,
    keys: Option<Vec<Value>>,
) -> Result<Vec<Value>, WorldError> {
    let n = items.len() as u64;
    interp.tick(n.saturating_mul(64 - n.leading_zeros() as u64).max(1))?;
    let keys = keys.unwrap_or_else(|| items.clone());
    let mut order: Vec<usize> = (0..items.len()).collect();
    let mut failure = None;
    order.sort_by(|&a, &b| match compare(&keys[a], &keys[b]) {
        Ok(ord) => ord,
        Err(e) => {
            failure.get_or_insert(e);
            Ordering::Equal
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(order.into_iter().map(|i| items[i].clone()).collect())
}

fn require_writes(interp: &Interp, name: &str) -> Result<(), WorldError> {
    if !interp.allow_writes {
        return Err(WorldError::new(
            ErrorKind::Effect,
            format!("{name} writes world state, which is not allowed in this call"),
        ));
    }
    Ok(())
}

fn state_value(interp: &Interp, key: &str) -> Value {
    interp
        .state
        .get(key)
        .map(Value::from_json)
        .unwrap_or(Value::Nil)
}

/// Calls the builtin `name`.
pub fn call(interp: &mut Interp, name: &str, args: Vec<Value>) -> Result<Value, WorldError> {
    match name {
        "+" | "-" | "*" | "/" => arith(name, &args),
        "quot" | "rem" | "mod" => int_div(name, &args),
        "inc" | "dec" => {
            arity(name, &args, 1, Some(1))?;
            let delta = if name == "inc" { 1 } else { -1 };
            arith("+", &[args[0].clone(), Value::Int(delta)])
        }
        "abs" => {
            arity(name, &args, 1, Some(1))?;
            match &args[0] {
                Value::Int(n) => int_value(n.checked_abs(), "abs"),
                other => Ok(Value::Float(other.as_number()?.abs())),
            }
        }
        "min" | "max" => {
            arity(name, &args, 1, None)?;
            let mut best = args[0].clone();
            best.as_number()?;
            for a in &args[1..] {
                let ord = compare(a, &best)?;
                if (name == "min" && ord == Ordering::Less)
                    || (name == "max" && ord == Ordering::Greater)
                {
                    best = a.clone();
                }
            }
            Ok(best)
        }
        "round" => {
            arity(name, &args, 1, Some(2))?;
            let x = args[0].as_number()?;
            match args.get(1) {
                None => {
                    let r = x.round();
                    if r.abs() < 9.0e15 {
                        Ok(Value::Int(r as i64))
                    } else {
                        Err(WorldError::new(
                            ErrorKind::Arithmetic,
                            "round result is too large",
                        ))
                    }
                }
                Some(places) => Ok(Value::Float(round_to(x, places.as_int()?))),
            }
        }
        "floor" | "ceil" => {
            arity(name, &args, 1, Some(1))?;
            let x = args[0].as_number()?;
            let r = if name == "floor" { x.floor() } else { x.ceil() };
            if r.abs() < 9.0e15 {
                Ok(Value::Int(r as i64))
            } else {
                Err(WorldError::new(
                    ErrorKind::Arithmetic,
                    format!("{name} result is too large"),
                ))
            }
        }
        "=" => {
            arity(name, &args, 1, None)?;
            Ok(Value::Bool(args.windows(2).all(|p| p[0] == p[1])))
        }
        "not=" => {
            arity(name, &args, 1, None)?;
            Ok(Value::Bool(!args.windows(2).all(|p| p[0] == p[1])))
        }
        "<" | ">" | "<=" | ">=" => compare_chain(name, &args),
        "compare" => {
            arity(name, &args, 2, Some(2))?;
            Ok(Value::Int(match compare(&args[0], &args[1])? {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            }))
        }
        "not" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::Bool(!args[0].truthy()))
        }
        "nil?" | "some?" | "number?" | "integer?" | "string?" | "keyword?" | "map?" | "vector?"
        | "fn?" | "boolean?" => {
            arity(name, &args, 1, Some(1))?;
            let v = &args[0];
            Ok(Value::Bool(match name {
                "nil?" => matches!(v, Value::Nil),
                "some?" => !matches!(v, Value::Nil),
                "number?" => matches!(v, Value::Int(_) | Value::Float(_)),
                "integer?" => matches!(v, Value::Int(_)),
                "string?" => matches!(v, Value::Str(_)),
                "keyword?" => matches!(v, Value::Keyword(_)),
                "map?" => matches!(v, Value::Map(_)),
                "vector?" => matches!(v, Value::Vector(_) | Value::List(_)),
                "boolean?" => matches!(v, Value::Bool(_)),
                _ => matches!(
                    v,
                    Value::Lambda(_) | Value::Builtin(_) | Value::Definition(_)
                ),
            }))
        }
        "empty?" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::Bool(match &args[0] {
                Value::Str(s) => s.is_empty(),
                other => other.as_seq()?.is_empty(),
            }))
        }
        "zero?" | "pos?" | "neg?" => {
            arity(name, &args, 1, Some(1))?;
            let x = args[0].as_number()?;
            Ok(Value::Bool(match name {
                "zero?" => x == 0.0,
                "pos?" => x > 0.0,
                _ => x < 0.0,
            }))
        }
        "even?" | "odd?" => {
            arity(name, &args, 1, Some(1))?;
            let even = args[0].as_int()? % 2 == 0;
            Ok(Value::Bool(even == (name == "even?")))
        }
        "contains?" => {
            arity(name, &args, 2, Some(2))?;
            Ok(Value::Bool(match &args[0] {
                Value::Map(m) => MapKey::from_value(&args[1])
                    .map(|k| m.contains_key(&k))
                    .unwrap_or(false),
                Value::Nil => false,
                coll => get(coll, &args[1])?.is_some(),
            }))
        }
        "type" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::str(args[0].type_name()))
        }
        "str" => {
            let mut out = String::new();
            for a in &args {
                out.push_str(&display_str(a));
                if out.len() > MAX_STRING_BYTES {
                    return string_out(out);
                }
            }
            string_out(out)
        }
        "pr-str" => {
            let parts: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            string_out(parts.join(" "))
        }
        "subs" => {
            arity(name, &args, 2, Some(3))?;
            let s: Vec<char> = args[0].as_str()?.chars().collect();
            let start = args[1].as_int()?;
            let end = match args.get(2) {
                Some(e) => e.as_int()?,
                None => s.len() as i64,
            };
            if start < 0 || end < start || end as usize > s.len() {
                return Err(WorldError::new(
                    ErrorKind::Index,
                    format!(
                        "subs range {start}..{end} is outside a string of length {}",
                        s.len()
                    ),
                ));
            }
            string_out(s[start as usize..end as usize].iter().collect())
        }
        "upper-case" | "lower-case" | "trim" => {
            arity(name, &args, 1, Some(1))?;
            let s = args[0].as_str()?;
            string_out(match name {
                "upper-case" => s.to_uppercase(),
                "lower-case" => s.to_lowercase(),
                _ => s.trim().to_string(),
            })
        }
        "split" => {
            arity(name, &args, 2, Some(2))?;
            let (s, sep) = (args[0].as_str()?, args[1].as_str()?);
            if sep.is_empty() {
                return Err(WorldError::type_error("split needs a non-empty separator"));
            }
            interp.tick(s.len() as u64 / 16 + 1)?;
            vec_out(s.split(sep).map(Value::str).collect())
        }
        "join" => {
            arity(name, &args, 1, Some(2))?;
            let (sep, coll) = if args.len() == 2 {
                (args[0].as_str()?.to_string(), &args[1])
            } else {
                (String::new(), &args[0])
            };
            let items = coll.as_seq()?;
            interp.tick(items.len() as u64)?;
            string_out(items.iter().map(display_str).collect::<Vec<_>>().join(&sep))
        }
        "replace" => {
            arity(name, &args, 3, Some(3))?;
            let (s, from, to) = (args[0].as_str()?, args[1].as_str()?, args[2].as_str()?);
            if from.is_empty() {
                return Err(WorldError::type_error("replace needs a non-empty pattern"));
            }
            interp.tick(s.len() as u64 / 16 + 1)?;
            string_out(s.replace(from, to))
        }
        "includes?" | "starts-with?" | "ends-with?" => {
            arity(name, &args, 2, Some(2))?;
            let (s, part) = (args[0].as_str()?, args[1].as_str()?);
            Ok(Value::Bool(match name {
                "includes?" => s.contains(part),
                "starts-with?" => s.starts_with(part),
                _ => s.ends_with(part),
            }))
        }
        "parse-int" => {
            arity(name, &args, 1, Some(1))?;
            Ok(args[0]
                .as_str()?
                .trim()
                .parse::<i64>()
                .map(Value::Int)
                .unwrap_or(Value::Nil))
        }
        "parse-float" => {
            arity(name, &args, 1, Some(1))?;
            Ok(match args[0].as_str()?.trim().parse::<f64>() {
                Ok(x) if x.is_finite() => Value::Float(x),
                _ => Value::Nil,
            })
        }
        "keyword" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::Keyword(Rc::from(key_name(&args[0])?)))
        }
        "name" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::str(&key_name(&args[0])?))
        }
        "list" | "vector" => vec_out(args),
        "vec" => {
            arity(name, &args, 1, Some(1))?;
            vec_out(args[0].as_seq()?)
        }
        "hash-map" => map_from_pairs(&args),
        "count" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::Int(match &args[0] {
                Value::Str(s) => s.chars().count(),
                Value::Map(m) => m.len(),
                other => other.as_seq()?.len(),
            } as i64))
        }
        "first" | "second" | "last" => {
            arity(name, &args, 1, Some(1))?;
            let items = args[0].as_seq()?;
            Ok(match name {
                "first" => items.first().cloned(),
                "second" => items.get(1).cloned(),
                _ => items.last().cloned(),
            }
            .unwrap_or(Value::Nil))
        }
        "rest" | "next" => {
            arity(name, &args, 1, Some(1))?;
            let items = args[0].as_seq()?;
            if items.len() <= 1 && name == "next" {
                return Ok(Value::Nil);
            }
            vec_out(items.into_iter().skip(1).collect())
        }
        "nth" => {
            arity(name, &args, 2, Some(3))?;
            match get(&args[0], &args[1])? {
                Some(v) => Ok(v),
                None => match args.get(2) {
                    Some(default) => Ok(default.clone()),
                    None => Err(WorldError::new(
                        ErrorKind::Index,
                        format!("index {} is out of bounds", args[1]),
                    )),
                },
            }
        }
        "get" => {
            arity(name, &args, 2, Some(3))?;
            Ok(get(&args[0], &args[1])?
                .unwrap_or_else(|| args.get(2).cloned().unwrap_or(Value::Nil)))
        }
        "get-in" => {
            arity(name, &args, 2, Some(3))?;
            let mut cur = args[0].clone();
            for key in args[1].as_seq()? {
                match get(&cur, &key)? {
                    Some(v) => cur = v,
                    None => return Ok(args.get(2).cloned().unwrap_or(Value::Nil)),
                }
            }
            Ok(cur)
        }
        "assoc" => {
            arity(name, &args, 3, None)?;
            if (args.len() - 1) % 2 != 0 {
                return Err(WorldError::arity("assoc needs key/value pairs"));
            }
            let mut out = args[0].clone();
            for pair in args[1..].chunks(2) {
                out = assoc(&out, &pair[0], pair[1].clone())?;
            }
            Ok(out)
        }
        "assoc-in" => {
            arity(name, &args, 3, Some(3))?;
            let path = path_of(&args[1])?;
            assoc_in(&args[0], &path, args[2].clone())
        }
        "dissoc" => {
            arity(name, &args, 1, None)?;
            let mut m = map_of(&args[0], "dissoc")?;
            for k in &args[1..] {
                if let Ok(k) = MapKey::from_value(k) {
                    m.remove(&k);
                }
            }
            Ok(Value::map(m))
        }
        "update" => {
            arity(name, &args, 3, None)?;
            let current = get(&args[0], &args[1])?.unwrap_or(Value::Nil);
            let mut call_args = vec![current];
            call_args.extend(args[3..].iter().cloned());
            let updated = interp.apply(&args[2], call_args)?;
            assoc(&args[0], &args[1], updated)
        }
        "update-in" => {
            arity(name, &args, 3, None)?;
            let path = path_of(&args[1])?;
            let mut current = args[0].clone();
            for key in &path {
                current = get(&current, key)?.unwrap_or(Value::Nil);
            }
            let mut call_args = vec![current];
            call_args.extend(args[3..].iter().cloned());
            let updated = interp.apply(&args[2], call_args)?;
            assoc_in(&args[0], &path, updated)
        }
        "conj" => {
            arity(name, &args, 1, None)?;
            match &args[0] {
                Value::Map(_) => {
                    let mut m = map_of(&args[0], "conj")?;
                    for pair in &args[1..] {
                        let kv = pair.as_seq()?;
                        if kv.len() != 2 {
                            return Err(WorldError::type_error(
                                "conj onto a map takes [key value] pairs",
                            ));
                        }
                        m.insert(MapKey::from_value(&kv[0])?, kv[1].clone());
                    }
                    check_len(m.len())?;
                    Ok(Value::map(m))
                }
                coll => {
                    let mut items = coll.as_seq()?;
                    items.extend(args[1..].iter().cloned());
                    vec_out(items)
                }
            }
        }
        "cons" => {
            arity(name, &args, 2, Some(2))?;
            let mut items = vec![args[0].clone()];
            items.extend(args[1].as_seq()?);
            vec_out(items)
        }
        "concat" => {
            let mut items = Vec::new();
            for a in &args {
                items.extend(a.as_seq()?);
                check_len(items.len())?;
            }
            interp.tick(items.len() as u64)?;
            vec_out(items)
        }
        "into" => {
            arity(name, &args, 2, Some(2))?;
            let mut call_args = vec![args[0].clone()];
            call_args.extend(args[1].as_seq()?);
            interp.tick(call_args.len() as u64)?;
            if matches!(args[0], Value::Nil) {
                call_args[0] = Value::vector(Vec::new());
            }
            call(interp, "conj", call_args)
        }
        "keys" | "vals" => {
            arity(name, &args, 1, Some(1))?;
            let m = map_of(&args[0], name)?;
            vec_out(if name == "keys" {
                m.keys().map(MapKey::to_value).collect()
            } else {
                m.into_values().collect()
            })
        }
        "merge" => {
            let mut out = Map::new();
            for a in &args {
                out.extend(map_of(a, "merge")?);
            }
            check_len(out.len())?;
            Ok(Value::map(out))
        }
        "select-keys" => {
            arity(name, &args, 2, Some(2))?;
            let m = map_of(&args[0], "select-keys")?;
            let mut out = Map::new();
            for k in args[1].as_seq()? {
                let k = MapKey::from_value(&k)?;
                if let Some(v) = m.get(&k) {
                    out.insert(k, v.clone());
                }
            }
            Ok(Value::map(out))
        }
        "zipmap" => {
            arity(name, &args, 2, Some(2))?;
            let mut out = Map::new();
            for (k, v) in args[0].as_seq()?.iter().zip(args[1].as_seq()?) {
                out.insert(MapKey::from_value(k)?, v);
            }
            Ok(Value::map(out))
        }
        "range" => {
            arity(name, &args, 1, Some(3))?;
            let (start, end, step) = match args.len() {
                1 => (0, args[0].as_int()?, 1),
                2 => (args[0].as_int()?, args[1].as_int()?, 1),
                _ => (args[0].as_int()?, args[1].as_int()?, args[2].as_int()?),
            };
            if step == 0 {
                return Err(WorldError::type_error("range step cannot be zero"));
            }
            let len = if (step > 0 && end > start) || (step < 0 && end < start) {
                ((end as i128 - start as i128).abs() + step.unsigned_abs() as i128 - 1)
                    / step.unsigned_abs() as i128
            } else {
                0
            };
            check_len(len as usize)?;
            interp.tick(len as u64)?;
            vec_out(
                (0..len as i64)
                    .map(|i| Value::Int(start + i * step))
                    .collect(),
            )
        }
        "take" | "drop" => {
            arity(name, &args, 2, Some(2))?;
            let n = args[0].as_int()?.max(0) as usize;
            let items = args[1].as_seq()?;
            vec_out(if name == "take" {
                items.into_iter().take(n).collect()
            } else {
                items.into_iter().skip(n).collect()
            })
        }
        "reverse" => {
            arity(name, &args, 1, Some(1))?;
            let mut items = args[0].as_seq()?;
            items.reverse();
            vec_out(items)
        }
        "sort" => {
            arity(name, &args, 1, Some(1))?;
            let items = args[0].as_seq()?;
            vec_out(sort_values(interp, items, None)?)
        }
        "sort-by" => {
            arity(name, &args, 2, Some(2))?;
            let items = args[1].as_seq()?;
            let mut keys = Vec::with_capacity(items.len());
            for item in &items {
                keys.push(interp.apply(&args[0], vec![item.clone()])?);
            }
            vec_out(sort_values(interp, items, Some(keys))?)
        }
        "distinct" => {
            arity(name, &args, 1, Some(1))?;
            let items = args[0].as_seq()?;
            interp.tick((items.len() as u64).saturating_mul(items.len() as u64) / 64 + 1)?;
            let mut out: Vec<Value> = Vec::new();
            for item in items {
                if !out.contains(&item) {
                    out.push(item);
                }
            }
            vec_out(out)
        }
        "frequencies" => {
            arity(name, &args, 1, Some(1))?;
            let items = args[0].as_seq()?;
            interp.tick(items.len() as u64)?;
            let mut out: BTreeMap<MapKey, Value> = BTreeMap::new();
            for item in items {
                let k = MapKey::from_value(&item)?;
                let n = out.get(&k).map(|v| v.as_int().unwrap_or(0)).unwrap_or(0);
                out.insert(k, Value::Int(n + 1));
            }
            Ok(Value::map(out))
        }
        "group-by" => {
            arity(name, &args, 2, Some(2))?;
            let mut groups: BTreeMap<MapKey, Vec<Value>> = BTreeMap::new();
            for item in args[1].as_seq()? {
                let k = MapKey::from_value(&interp.apply(&args[0], vec![item.clone()])?)?;
                groups.entry(k).or_default().push(item);
            }
            Ok(Value::map(
                groups
                    .into_iter()
                    .map(|(k, v)| (k, Value::vector(v)))
                    .collect(),
            ))
        }
        "map" => {
            arity(name, &args, 2, None)?;
            let colls: Vec<Vec<Value>> = args[1..]
                .iter()
                .map(Value::as_seq)
                .collect::<Result<_, _>>()?;
            let len = colls.iter().map(Vec::len).min().unwrap_or(0);
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let call_args = colls.iter().map(|c| c[i].clone()).collect();
                out.push(interp.apply(&args[0], call_args)?);
            }
            vec_out(out)
        }
        "mapcat" => {
            arity(name, &args, 2, Some(2))?;
            let mut out = Vec::new();
            for item in args[1].as_seq()? {
                out.extend(interp.apply(&args[0], vec![item])?.as_seq()?);
                check_len(out.len())?;
            }
            vec_out(out)
        }
        "filter" | "remove" | "keep" => {
            arity(name, &args, 2, Some(2))?;
            let mut out = Vec::new();
            for item in args[1].as_seq()? {
                let r = interp.apply(&args[0], vec![item.clone()])?;
                match name {
                    "filter" if r.truthy() => out.push(item),
                    "remove" if !r.truthy() => out.push(item),
                    "keep" if !matches!(r, Value::Nil) => out.push(r),
                    _ => {}
                }
            }
            vec_out(out)
        }
        "reduce" => {
            arity(name, &args, 2, Some(3))?;
            let (mut acc, items) = if args.len() == 3 {
                (args[1].clone(), args[2].as_seq()?)
            } else {
                let mut items = args[1].as_seq()?;
                if items.is_empty() {
                    return interp.apply(&args[0], Vec::new());
                }
                let first = items.remove(0);
                (first, items)
            };
            for item in items {
                acc = interp.apply(&args[0], vec![acc, item])?;
            }
            Ok(acc)
        }
        "some" => {
            arity(name, &args, 2, Some(2))?;
            for item in args[1].as_seq()? {
                let r = interp.apply(&args[0], vec![item])?;
                if r.truthy() {
                    return Ok(r);
                }
            }
            Ok(Value::Nil)
        }
        "every?" => {
            arity(name, &args, 2, Some(2))?;
            for item in args[1].as_seq()? {
                if !interp.apply(&args[0], vec![item])?.truthy() {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        "apply" => {
            arity(name, &args, 2, None)?;
            let mut call_args: Vec<Value> = args[1..args.len() - 1].to_vec();
            call_args.extend(args[args.len() - 1].as_seq()?);
            interp.apply(&args[0], call_args)
        }
        "identity" => {
            arity(name, &args, 1, Some(1))?;
            Ok(args[0].clone())
        }
        "fail" => {
            arity(name, &args, 1, Some(2))?;
            let mut err = WorldError::new(ErrorKind::User, display_str(&args[0]));
            if let Some(data) = args.get(1) {
                err.data = data.to_json().ok();
            }
            Err(err)
        }
        "now-ms" => {
            arity(name, &args, 0, Some(0))?;
            Ok(Value::Int(interp.now_ms))
        }
        "state-get" => {
            arity(name, &args, 1, Some(2))?;
            let key = key_name(&args[0])?;
            match interp.state.get(&key) {
                Some(v) => Ok(Value::from_json(v)),
                None => Ok(args.get(1).cloned().unwrap_or(Value::Nil)),
            }
        }
        "state-has?" => {
            arity(name, &args, 1, Some(1))?;
            Ok(Value::Bool(
                interp.state.get(&key_name(&args[0])?).is_some(),
            ))
        }
        "state-keys" => {
            arity(name, &args, 0, Some(1))?;
            let prefix = match args.first() {
                Some(p) => key_name(p)?,
                None => String::new(),
            };
            let keys = interp.state.keys(&prefix);
            interp.tick(keys.len() as u64)?;
            vec_out(keys.iter().map(|k| Value::str(k)).collect())
        }
        "state-put!" => {
            arity(name, &args, 2, Some(2))?;
            require_writes(interp, name)?;
            let key = key_name(&args[0])?;
            interp.state.put(&key, args[1].to_json()?)?;
            Ok(args[1].clone())
        }
        "state-update!" => {
            arity(name, &args, 2, None)?;
            require_writes(interp, name)?;
            let key = key_name(&args[0])?;
            let mut call_args = vec![state_value(interp, &key)];
            call_args.extend(args[2..].iter().cloned());
            let updated = interp.apply(&args[1], call_args)?;
            interp.state.put(&key, updated.to_json()?)?;
            Ok(updated)
        }
        "state-delete!" => {
            arity(name, &args, 1, Some(1))?;
            require_writes(interp, name)?;
            interp.state.delete(&key_name(&args[0])?)?;
            Ok(Value::Nil)
        }
        other => Err(WorldError::new(
            ErrorKind::Unbound,
            format!("unknown builtin '{other}'"),
        )),
    }
}
