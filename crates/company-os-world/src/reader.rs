//! The reader: source text to forms.
//!
//! Syntax is a small Clojure-flavoured S-expression language: `( )` lists,
//! `[ ]` vectors, `{ }` maps, `'x` quote, `"..."` strings, `:keyword`,
//! integers, floats, `nil`, `true`, `false`, `;` line comments, and commas as
//! whitespace.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::value::{MapKey, Value};
use crate::{ErrorKind, WorldError};

/// Deepest nesting the reader accepts.
pub const MAX_READ_DEPTH: usize = 128;

struct Reader<'a> {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
    _src: &'a str,
}

/// Reads every top-level form in `source`.
pub fn read_all(source: &str) -> Result<Vec<Value>, WorldError> {
    let mut reader = Reader {
        chars: source.chars().collect(),
        pos: 0,
        line: 1,
        col: 1,
        _src: source,
    };
    let mut forms = Vec::new();
    loop {
        reader.skip_ws();
        if reader.peek().is_none() {
            return Ok(forms);
        }
        forms.push(reader.read_form(0)?);
    }
}

/// Reads exactly one form.
pub fn read_one(source: &str) -> Result<Value, WorldError> {
    let mut forms = read_all(source)?;
    match forms.len() {
        1 => Ok(forms.remove(0)),
        0 => Err(WorldError::new(ErrorKind::Parse, "expected one form, found none")),
        n => Err(WorldError::new(ErrorKind::Parse, format!("expected one form, found {n}"))),
    }
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn err(&self, message: impl Into<String>) -> WorldError {
        WorldError::new(
            ErrorKind::Parse,
            format!("{} (line {}, column {})", message.into(), self.line, self.col),
        )
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() || c == ',' {
                self.bump();
            } else if c == ';' {
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn read_form(&mut self, depth: usize) -> Result<Value, WorldError> {
        if depth > MAX_READ_DEPTH {
            return Err(self.err("forms are nested too deeply"));
        }
        self.skip_ws();
        let Some(c) = self.peek() else {
            return Err(self.err("unexpected end of input"));
        };
        match c {
            '(' => {
                self.bump();
                Ok(Value::list(self.read_seq(')', depth)?))
            }
            '[' => {
                self.bump();
                Ok(Value::vector(self.read_seq(']', depth)?))
            }
            '{' => {
                self.bump();
                let items = self.read_seq('}', depth)?;
                if items.len() % 2 != 0 {
                    return Err(self.err("a map literal needs an even number of forms"));
                }
                // Map literals stay as a list of alternating forms tagged by a
                // `hash-map` call so that keys and values are evaluated.
                let mut call = vec![Value::Symbol(Rc::from("hash-map"))];
                call.extend(items);
                Ok(Value::list(call))
            }
            ')' | ']' | '}' => Err(self.err(format!("unexpected '{c}'"))),
            '\'' => {
                self.bump();
                let quoted = self.read_form(depth + 1)?;
                Ok(Value::list(vec![Value::Symbol(Rc::from("quote")), quoted]))
            }
            '"' => self.read_string(),
            _ => self.read_atom(),
        }
    }

    fn read_seq(&mut self, close: char, depth: usize) -> Result<Vec<Value>, WorldError> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => return Err(self.err(format!("missing '{close}'"))),
                Some(c) if c == close => {
                    self.bump();
                    return Ok(items);
                }
                Some(_) => items.push(self.read_form(depth + 1)?),
            }
        }
    }

    fn read_string(&mut self) -> Result<Value, WorldError> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(self.err("unterminated string")),
                Some('"') => return Ok(Value::str(&out)),
                Some('\\') => match self.bump() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => return Err(self.err(format!("unknown escape \\{other}"))),
                    None => return Err(self.err("unterminated string")),
                },
                Some(c) => out.push(c),
            }
        }
    }

    fn read_atom(&mut self) -> Result<Value, WorldError> {
        let mut token = String::new();
        while let Some(c) = self.peek() {
            if c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '"' | ';' | ',' | '\'') {
                break;
            }
            token.push(c);
            self.bump();
        }
        parse_atom(&token).map_err(|message| self.err(message))
    }
}

fn parse_atom(token: &str) -> Result<Value, String> {
    match token {
        "nil" => return Ok(Value::Nil),
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if let Some(name) = token.strip_prefix(':') {
        if name.is_empty() {
            return Err("empty keyword".into());
        }
        return Ok(Value::Keyword(Rc::from(name)));
    }
    let numeric_start = token
        .strip_prefix('-')
        .or_else(|| token.strip_prefix('+'))
        .unwrap_or(token)
        .starts_with(|c: char| c.is_ascii_digit());
    if numeric_start {
        if let Ok(n) = token.parse::<i64>() {
            return Ok(Value::Int(n));
        }
        if let Ok(x) = token.parse::<f64>() {
            if x.is_finite() {
                return Ok(Value::Float(x));
            }
        }
        return Err(format!("invalid number '{token}'"));
    }
    Ok(Value::Symbol(Rc::from(token)))
}

/// Builds a map value from alternating key/value values.
pub fn map_from_pairs(items: &[Value]) -> Result<Value, WorldError> {
    if items.len() % 2 != 0 {
        return Err(WorldError::arity("hash-map needs an even number of arguments"));
    }
    let mut map = BTreeMap::new();
    for pair in items.chunks(2) {
        map.insert(MapKey::from_value(&pair[0])?, pair[1].clone());
    }
    Ok(Value::map(map))
}
