//! Company OS living world kernel.
//!
//! A company grows its application by prompting: a model proposes a small
//! function definition, the kernel checks it (parse, names, examples, and the
//! examples of every definition that depends on it), a person accepts it, and
//! from then on anyone authorised can call it with no model in the loop.
//!
//! The kernel is pure. It reads source text, JSON arguments and a snapshot of
//! world state, and returns JSON results plus the state writes a call wants to
//! make. It performs no I/O; persistence, approval and audit belong to the
//! host (`src/company_os/world` in the root crate). Every evaluation runs under
//! a fuel budget, a nesting bound and size limits, so a definition cannot hang
//! or exhaust the host.
//!
//! The language is a small Clojure-flavoured Lisp; see [`LANGUAGE_GUIDE`].

pub mod builtins;
pub mod eval;
pub mod reader;
pub mod state;
pub mod value;
pub mod world;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use builtins::BuiltinEffect;
pub use eval::CallOptions;
pub use state::{StateTxn, StateWrite};
pub use value::Value;
pub use world::{
    CallOutcome, CheckIssue, CheckReport, DefinitionSummary, Effect, Example, ExampleResult,
    ParsedDefinition, RegressionResult, World,
};

/// What went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Parse,
    Syntax,
    Unbound,
    Type,
    Arity,
    Arithmetic,
    Index,
    Limit,
    Fuel,
    Depth,
    Effect,
    /// Raised by the program itself with `fail`.
    User,
    NotFound,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::Parse => "parse",
            ErrorKind::Syntax => "syntax",
            ErrorKind::Unbound => "unbound",
            ErrorKind::Type => "type",
            ErrorKind::Arity => "arity",
            ErrorKind::Arithmetic => "arithmetic",
            ErrorKind::Index => "index",
            ErrorKind::Limit => "limit",
            ErrorKind::Fuel => "fuel",
            ErrorKind::Depth => "depth",
            ErrorKind::Effect => "effect",
            ErrorKind::User => "user",
            ErrorKind::NotFound => "not_found",
        }
    }
}

/// An error raised while reading, checking or running a program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldError {
    pub kind: ErrorKind,
    pub message: String,
    /// The world definitions that were running, innermost first.
    #[serde(default)]
    pub stack: Vec<String>,
    /// Data attached by `(fail message data)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl WorldError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        WorldError {
            kind,
            message: message.into(),
            stack: Vec::new(),
            data: None,
        }
    }

    pub fn type_error(message: impl Into<String>) -> Self {
        WorldError::new(ErrorKind::Type, message)
    }

    pub fn arity(message: impl Into<String>) -> Self {
        WorldError::new(ErrorKind::Arity, message)
    }

    pub fn syntax(message: impl Into<String>) -> Self {
        WorldError::new(ErrorKind::Syntax, message)
    }
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} error: {}", self.kind.as_str(), self.message)?;
        if !self.stack.is_empty() {
            write!(f, " (in {})", self.stack.join(" <- "))?;
        }
        Ok(())
    }
}

impl std::error::Error for WorldError {}

/// The language reference handed to models that write definitions.
pub const LANGUAGE_GUIDE: &str = include_str!("language_guide.md");
