//! Runtime values of the world language and their JSON boundary.
//!
//! Values cross into and out of the world only as JSON. Map keys are either
//! integers or strings; a keyword used as a key is the same key as the string
//! with the same name, so `(get line :qty)` reads the `"qty"` field of a JSON
//! object.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use crate::eval::Lambda;
use crate::WorldError;

/// A map key. Keywords normalise to strings.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MapKey {
    Int(i64),
    Str(Rc<str>),
}

impl MapKey {
    pub fn from_value(value: &Value) -> Result<MapKey, WorldError> {
        match value {
            Value::Int(n) => Ok(MapKey::Int(*n)),
            Value::Str(s) | Value::Keyword(s) => Ok(MapKey::Str(s.clone())),
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Ok(MapKey::Int(*f as i64)),
            other => Err(WorldError::type_error(format!(
                "map keys must be strings, keywords or integers, got {}",
                other.type_name()
            ))),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            MapKey::Int(n) => Value::Int(*n),
            MapKey::Str(s) => Value::Str(s.clone()),
        }
    }

    fn json_key(&self) -> String {
        match self {
            MapKey::Int(n) => n.to_string(),
            MapKey::Str(s) => s.to_string(),
        }
    }
}

pub type Map = BTreeMap<MapKey, Value>;

/// A world value.
#[derive(Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Keyword(Rc<str>),
    Symbol(Rc<str>),
    List(Rc<Vec<Value>>),
    Vector(Rc<Vec<Value>>),
    Map(Rc<Map>),
    Lambda(Rc<Lambda>),
    /// A builtin function, by name.
    Builtin(&'static str),
    /// An accepted world definition, by name.
    Definition(Rc<str>),
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Rc::from(s))
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::List(Rc::new(items))
    }

    pub fn vector(items: Vec<Value>) -> Value {
        Value::Vector(Rc::new(items))
    }

    pub fn map(map: Map) -> Value {
        Value::Map(Rc::new(map))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "integer",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::Keyword(_) => "keyword",
            Value::Symbol(_) => "symbol",
            Value::List(_) => "list",
            Value::Vector(_) => "vector",
            Value::Map(_) => "map",
            Value::Lambda(_) | Value::Builtin(_) | Value::Definition(_) => "function",
        }
    }

    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    pub fn is_callable(&self) -> bool {
        matches!(
            self,
            Value::Lambda(_) | Value::Builtin(_) | Value::Definition(_) | Value::Keyword(_) | Value::Map(_)
        )
    }

    /// The elements of a sequential value; `nil` is the empty sequence and a
    /// map yields `[key value]` pairs.
    pub fn as_seq(&self) -> Result<Vec<Value>, WorldError> {
        match self {
            Value::Nil => Ok(Vec::new()),
            Value::List(items) | Value::Vector(items) => Ok(items.as_ref().clone()),
            Value::Map(map) => Ok(map
                .iter()
                .map(|(k, v)| Value::vector(vec![k.to_value(), v.clone()]))
                .collect()),
            Value::Str(s) => Ok(s.chars().map(|c| Value::Str(Rc::from(c.to_string()))).collect()),
            other => Err(WorldError::type_error(format!(
                "expected a sequence, got {}",
                other.type_name()
            ))),
        }
    }

    pub fn as_number(&self) -> Result<f64, WorldError> {
        match self {
            Value::Int(n) => Ok(*n as f64),
            Value::Float(f) => Ok(*f),
            other => Err(WorldError::type_error(format!(
                "expected a number, got {}",
                other.type_name()
            ))),
        }
    }

    pub fn as_int(&self) -> Result<i64, WorldError> {
        match self {
            Value::Int(n) => Ok(*n),
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Ok(*f as i64),
            other => Err(WorldError::type_error(format!(
                "expected an integer, got {}",
                other.type_name()
            ))),
        }
    }

    pub fn as_str(&self) -> Result<&str, WorldError> {
        match self {
            Value::Str(s) => Ok(s),
            other => Err(WorldError::type_error(format!(
                "expected a string, got {}",
                other.type_name()
            ))),
        }
    }

    /// Converts JSON into a world value. Objects become maps with string keys,
    /// arrays become vectors.
    pub fn from_json(json: &serde_json::Value) -> Value {
        match json {
            serde_json::Value::Null => Value::Nil,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            serde_json::Value::String(s) => Value::str(s),
            serde_json::Value::Array(items) => Value::vector(items.iter().map(Value::from_json).collect()),
            serde_json::Value::Object(fields) => Value::map(
                fields
                    .iter()
                    .map(|(k, v)| (MapKey::Str(Rc::from(k.as_str())), Value::from_json(v)))
                    .collect(),
            ),
        }
    }

    /// Converts a world value to JSON. Functions and non-finite floats cannot
    /// leave the world.
    pub fn to_json(&self) -> Result<serde_json::Value, WorldError> {
        Ok(match self {
            Value::Nil => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Int(n) => serde_json::Value::from(*n),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map(serde_json::Value::Number)
                .ok_or_else(|| WorldError::type_error("a non-finite number cannot leave the world"))?,
            Value::Str(s) | Value::Keyword(s) | Value::Symbol(s) => serde_json::Value::String(s.to_string()),
            Value::List(items) | Value::Vector(items) => {
                serde_json::Value::Array(items.iter().map(Value::to_json).collect::<Result<_, _>>()?)
            }
            Value::Map(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map.iter() {
                    out.insert(k.json_key(), v.to_json()?);
                }
                serde_json::Value::Object(out)
            }
            Value::Lambda(_) | Value::Builtin(_) | Value::Definition(_) => {
                return Err(WorldError::type_error("a function cannot leave the world as data"))
            }
        })
    }
}

/// Structural equality. Integers and floats compare numerically; lists and
/// vectors with the same elements are equal.
impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
                self.as_number().ok() == other.as_number().ok()
            }
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Keyword(a), Value::Keyword(b)) => a == b,
            (Value::Symbol(a), Value::Symbol(b)) => a == b,
            (Value::List(a) | Value::Vector(a), Value::List(b) | Value::Vector(b)) => a == b,
            (Value::Map(a), Value::Map(b)) => a == b,
            (Value::Lambda(a), Value::Lambda(b)) => Rc::ptr_eq(a, b),
            (Value::Builtin(a), Value::Builtin(b)) => a == b,
            (Value::Definition(a), Value::Definition(b)) => a == b,
            _ => false,
        }
    }
}

/// Total order used by `sort`, `compare`, `<` on strings and `min`/`max`.
pub fn compare(a: &Value, b: &Value) -> Result<Ordering, WorldError> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(x.cmp(y)),
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            let (x, y) = (a.as_number()?, b.as_number()?);
            x.partial_cmp(&y)
                .ok_or_else(|| WorldError::type_error("cannot compare NaN"))
        }
        (Value::Str(x), Value::Str(y)) | (Value::Keyword(x), Value::Keyword(y)) => Ok(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Ok(x.cmp(y)),
        (Value::Nil, Value::Nil) => Ok(Ordering::Equal),
        (Value::Nil, _) => Ok(Ordering::Less),
        (_, Value::Nil) => Ok(Ordering::Greater),
        (Value::List(x) | Value::Vector(x), Value::List(y) | Value::Vector(y)) => {
            for (l, r) in x.iter().zip(y.iter()) {
                let ord = compare(l, r)?;
                if ord != Ordering::Equal {
                    return Ok(ord);
                }
            }
            Ok(x.len().cmp(&y.len()))
        }
        _ => Err(WorldError::type_error(format!(
            "cannot compare {} with {}",
            a.type_name(),
            b.type_name()
        ))),
    }
}

fn write_seq(f: &mut fmt::Formatter<'_>, open: &str, items: &[Value], close: &str) -> fmt::Result {
    f.write_str(open)?;
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(" ")?;
        }
        write!(f, "{item}")?;
    }
    f.write_str(close)
}

/// The printed (readable) form of a value.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Nil => f.write_str("nil"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(n) => write!(f, "{n}"),
            Value::Float(x) => {
                if x.fract() == 0.0 && x.is_finite() && x.abs() < 1e15 {
                    write!(f, "{x:.1}")
                } else {
                    write!(f, "{x}")
                }
            }
            Value::Str(s) => write!(f, "{}", serde_json::Value::String(s.to_string())),
            Value::Keyword(k) => write!(f, ":{k}"),
            Value::Symbol(s) => f.write_str(s),
            Value::List(items) => write_seq(f, "(", items, ")"),
            Value::Vector(items) => write_seq(f, "[", items, "]"),
            Value::Map(map) => {
                f.write_str("{")?;
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{} {v}", k.to_value())?;
                }
                f.write_str("}")
            }
            Value::Lambda(l) => match &l.name {
                Some(name) => write!(f, "#<fn {name}>"),
                None => f.write_str("#<fn>"),
            },
            Value::Builtin(name) => write!(f, "#<builtin {name}>"),
            Value::Definition(name) => write!(f, "#<definition {name}>"),
        }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The text form used by `str`: strings print raw, `nil` prints empty.
pub fn display_str(value: &Value) -> String {
    match value {
        Value::Nil => String::new(),
        Value::Str(s) => s.to_string(),
        Value::Keyword(k) => format!(":{k}"),
        other => other.to_string(),
    }
}
