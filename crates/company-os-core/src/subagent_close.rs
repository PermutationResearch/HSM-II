//! The subagent close block: a typed end-of-work declaration inside the
//! otherwise freeform child return.
//!
//! A subagent handoff today is a typed envelope around a freeform payload —
//! the settlement records *that* the child finished and with what status,
//! but nothing structured about what the work amounted to. The close block
//! is the missing discipline: a finished child declares **what was
//! completed, what was omitted, what needs confirmation, whether the result
//! is executable as-is, and what authority it exercised**.
//!
//! The last field is the load-bearing one. Review subagents have been
//! observed mutating code and ledger state while nominally reviewing; a
//! close that must *declare* its authority gives the harness something to
//! *check* — a read-only role whose close declares mutation is a contract
//! violation the settlement can escalate, and a mutating close it forgot to
//! write is a lie with a paper trail. The declaration is the child's claim,
//! not the ground truth; checking the claim against observed effects is a
//! later slice. What this slice guarantees is that the claim exists, is
//! well-formed, and is compared against the role's authority at settlement.
//!
//! Absence of a close is recorded, not fatal: existing children do not emit
//! one yet, and refusing to settle them would wedge the spawn ledger. The
//! contract ratchets — first visible, then required.
//!
//! A child emits its close as the last fenced ```subagent_close block of its
//! final reply ([`CLOSE_BLOCK_INSTRUCTIONS`] is the text its task carries);
//! [`extract_close_block`] recovers it from the untruncated reply. The
//! optional `lessons` list is how a child's durable learnings outlive it:
//! settlement offers them to governed memory as review candidates.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Schema identity a close block carries.
pub const SUBAGENT_CLOSE_SCHEMA: &str = "hsm.company_os.subagent_close.v1";

/// Largest `completed` summary accepted, in bytes.
pub const CLOSE_COMPLETED_MAX_BYTES: usize = 2_000;
/// Most entries accepted in `omitted`, `needs_confirmation`, `lessons`, or
/// declared mutation domains.
pub const CLOSE_MAX_LIST_ENTRIES: usize = 16;
/// Largest single list entry accepted, in bytes.
pub const CLOSE_LIST_ENTRY_MAX_BYTES: usize = 500;

/// The authority a finished child claims it exercised.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeclaredAuthority {
    /// The child claims it observed and reported, changing nothing.
    ReadOnly,
    /// The child claims it changed state, in the named domains
    /// (e.g. `workspace`, `beads`, `memory`). Naming the domains is part of
    /// the declaration: "I mutated" without "what" is not a declaration.
    Mutating { domains: Vec<String> },
}

/// Why a close block was rejected as malformed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseRejection {
    /// The value did not deserialize into the close shape.
    Malformed(String),
    /// The `schema` field was missing or not [`SUBAGENT_CLOSE_SCHEMA`].
    WrongSchema,
    /// `completed` was empty after trimming.
    EmptyCompleted,
    /// A field exceeded its byte or entry bound.
    Unbounded(&'static str),
    /// `mutating` authority was declared with no domains.
    MutationWithoutDomains,
}

impl std::fmt::Display for CloseRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(detail) => write!(f, "subagent close is malformed: {detail}"),
            Self::WrongSchema => write!(
                f,
                "subagent close must declare schema {SUBAGENT_CLOSE_SCHEMA}"
            ),
            Self::EmptyCompleted => write!(f, "subagent close `completed` is empty"),
            Self::Unbounded(field) => write!(f, "subagent close `{field}` exceeds its bound"),
            Self::MutationWithoutDomains => write!(
                f,
                "subagent close declares mutating authority without naming domains"
            ),
        }
    }
}

/// The contract violation a well-formed close can still commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseViolation {
    /// The close declares mutation but the role holds no mutation authority.
    MutationNotPermittedForRole,
}

impl CloseViolation {
    /// Stable token for receipts and escalation evidence.
    pub fn slug(self) -> &'static str {
        match self {
            Self::MutationNotPermittedForRole => "mutation_not_permitted_for_role",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseWire {
    schema: String,
    completed: String,
    #[serde(default)]
    omitted: Vec<String>,
    #[serde(default)]
    needs_confirmation: Vec<String>,
    executable: bool,
    declared_authority: DeclaredAuthority,
    #[serde(default)]
    lessons: Vec<String>,
}

/// A validated close block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubagentClose {
    /// What the child completed.
    pub completed: String,
    /// What the directive asked for that the child did not do.
    pub omitted: Vec<String>,
    /// Claims or results the parent must confirm before relying on them.
    pub needs_confirmation: Vec<String>,
    /// Whether the returned result is executable/actionable as delivered.
    pub executable: bool,
    /// The authority the child claims it exercised.
    pub declared_authority: DeclaredAuthority,
    /// Durable, reusable learnings worth keeping beyond this run (gotchas,
    /// dead ends, environment facts). Not a restatement of `completed`.
    pub lessons: Vec<String>,
}

fn bounded_list(field: &'static str, entries: Vec<String>) -> Result<Vec<String>, CloseRejection> {
    if entries.len() > CLOSE_MAX_LIST_ENTRIES {
        return Err(CloseRejection::Unbounded(field));
    }
    entries
        .into_iter()
        .map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() || entry.len() > CLOSE_LIST_ENTRY_MAX_BYTES {
                Err(CloseRejection::Unbounded(field))
            } else {
                Ok(entry.to_string())
            }
        })
        .collect()
}

impl SubagentClose {
    /// Parses and validates a close block from an untrusted payload.
    pub fn parse(value: &Value) -> Result<Self, CloseRejection> {
        let wire: CloseWire = serde_json::from_value(value.clone())
            .map_err(|error| CloseRejection::Malformed(error.to_string()))?;
        if wire.schema != SUBAGENT_CLOSE_SCHEMA {
            return Err(CloseRejection::WrongSchema);
        }
        let completed = wire.completed.trim();
        if completed.is_empty() {
            return Err(CloseRejection::EmptyCompleted);
        }
        if completed.len() > CLOSE_COMPLETED_MAX_BYTES {
            return Err(CloseRejection::Unbounded("completed"));
        }
        let declared_authority = match wire.declared_authority {
            DeclaredAuthority::ReadOnly => DeclaredAuthority::ReadOnly,
            DeclaredAuthority::Mutating { domains } => {
                if domains.is_empty() {
                    return Err(CloseRejection::MutationWithoutDomains);
                }
                DeclaredAuthority::Mutating {
                    domains: bounded_list("declared_authority.domains", domains)?,
                }
            }
        };
        Ok(Self {
            completed: completed.to_string(),
            omitted: bounded_list("omitted", wire.omitted)?,
            needs_confirmation: bounded_list("needs_confirmation", wire.needs_confirmation)?,
            executable: wire.executable,
            declared_authority,
            lessons: bounded_list("lessons", wire.lessons)?,
        })
    }

    /// Checks the declared authority against what the role may hold.
    ///
    /// The caller supplies `role_may_mutate` because role definitions live
    /// with the spawn ledger, not here; this keeps the contract check in one
    /// place without duplicating the role vocabulary.
    pub fn violation(&self, role_may_mutate: bool) -> Option<CloseViolation> {
        match &self.declared_authority {
            DeclaredAuthority::ReadOnly => None,
            DeclaredAuthority::Mutating { .. } if role_may_mutate => None,
            DeclaredAuthority::Mutating { .. } => Some(CloseViolation::MutationNotPermittedForRole),
        }
    }
}

/// Fence tag a child uses for its close block.
pub const CLOSE_BLOCK_FENCE_TAG: &str = "subagent_close";

/// The close-block instructions a delegated child's task carries. Kept beside
/// the schema so the template and the parser cannot drift apart.
pub const CLOSE_BLOCK_INSTRUCTIONS: &str = concat!(
    "End your final reply with exactly one fenced code block tagged `subagent_close` ",
    "holding this JSON (replace the example values):\n\n",
    "```subagent_close\n",
    "{\"schema\": \"hsm.company_os.subagent_close.v1\", ",
    "\"completed\": \"what you finished, in one or two sentences\", ",
    "\"omitted\": [\"anything the directive asked for that you did not do\"], ",
    "\"needs_confirmation\": [\"claims the parent must check before relying on them\"], ",
    "\"executable\": false, ",
    "\"declared_authority\": {\"mode\": \"read_only\"}, ",
    "\"lessons\": [\"a durable gotcha or fact a later agent should know\"]}\n",
    "```\n\n",
    "`declared_authority` is `{\"mode\": \"read_only\"}` unless you changed state, then ",
    "`{\"mode\": \"mutating\", \"domains\": [\"workspace\"]}` naming every domain you changed. ",
    "Lists may be empty. Put only reusable learnings in `lessons`, not a recap of the work. ",
    "If you are told to stop early, finish the current tool call and still end with this block."
);

/// Recovers the child's close block from its final reply: the last fenced
/// block tagged [`CLOSE_BLOCK_FENCE_TAG`], or the last fenced block whose JSON
/// names [`SUBAGENT_CLOSE_SCHEMA`].
///
/// Returns `None` when the reply declares no close. A tagged block that is
/// not valid JSON is returned as a string so [`SubagentClose::parse`] records
/// it as malformed instead of the settlement calling it missing.
pub fn extract_close_block(reply: &str) -> Option<Value> {
    close_block_spans(reply)
        .pop()
        .map(|(_, _, declared)| declared)
}

/// The reply with every close block removed, for the stored run summary: the
/// close travels as its own run event, and consumers that parse the summary
/// (for example as one JSON result object) must see only the child's result.
pub fn strip_close_blocks(reply: &str) -> String {
    let spans = close_block_spans(reply);
    if spans.is_empty() {
        return reply.to_owned();
    }
    reply
        .lines()
        .enumerate()
        .filter(|(index, _)| {
            !spans
                .iter()
                .any(|(first, last, _)| (*first..=*last).contains(index))
        })
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

/// Line spans (`first..=last`, fences included) of every fenced block that
/// declares a close, with the declared value.
fn close_block_spans(reply: &str) -> Vec<(usize, usize, Value)> {
    let mut spans = Vec::new();
    let mut lines = reply.lines().enumerate();
    while let Some((first, line)) = lines.next() {
        let Some(info) = line.trim_start().strip_prefix("```") else {
            continue;
        };
        let tagged = info.trim().eq_ignore_ascii_case(CLOSE_BLOCK_FENCE_TAG);
        let mut body = String::new();
        let mut last = None;
        for (index, inner) in lines.by_ref() {
            if inner.trim() == "```" {
                last = Some(index);
                break;
            }
            body.push_str(inner);
            body.push('\n');
        }
        // An unterminated fence is not a declaration.
        let Some(last) = last else {
            break;
        };
        let declared = match serde_json::from_str::<Value>(&body) {
            Ok(value)
                if tagged
                    || value.get("schema").and_then(Value::as_str)
                        == Some(SUBAGENT_CLOSE_SCHEMA) =>
            {
                Some(value)
            }
            Err(_) if tagged => Some(Value::String(body.trim().to_owned())),
            _ => None,
        };
        if let Some(declared) = declared {
            spans.push((first, last, declared));
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_close() -> Value {
        json!({
            "schema": SUBAGENT_CLOSE_SCHEMA,
            "completed": "reviewed the diff against the acceptance list",
            "omitted": ["did not run the sqlx suites"],
            "needs_confirmation": ["the migration ordering claim"],
            "executable": false,
            "declared_authority": {"mode": "read_only"},
        })
    }

    #[test]
    fn parses_a_complete_close() {
        let close = SubagentClose::parse(&valid_close()).unwrap();
        assert_eq!(close.declared_authority, DeclaredAuthority::ReadOnly);
        assert_eq!(close.omitted.len(), 1);
        assert!(!close.executable);
    }

    #[test]
    fn schema_and_unknown_fields_fail_closed() {
        let mut wrong_schema = valid_close();
        wrong_schema["schema"] = json!("hsm.company_os.subagent_close.v0");
        assert_eq!(
            SubagentClose::parse(&wrong_schema).unwrap_err(),
            CloseRejection::WrongSchema
        );
        let mut extra = valid_close();
        extra["improvised"] = json!(true);
        assert!(matches!(
            SubagentClose::parse(&extra).unwrap_err(),
            CloseRejection::Malformed(_)
        ));
    }

    #[test]
    fn mutation_must_name_its_domains() {
        let mut close = valid_close();
        close["declared_authority"] = json!({"mode": "mutating", "domains": []});
        assert_eq!(
            SubagentClose::parse(&close).unwrap_err(),
            CloseRejection::MutationWithoutDomains
        );
    }

    #[test]
    fn bounds_are_enforced() {
        let mut close = valid_close();
        close["completed"] = json!("x".repeat(CLOSE_COMPLETED_MAX_BYTES + 1));
        assert_eq!(
            SubagentClose::parse(&close).unwrap_err(),
            CloseRejection::Unbounded("completed")
        );
        let mut close = valid_close();
        close["omitted"] = json!(vec!["entry"; CLOSE_MAX_LIST_ENTRIES + 1]);
        assert_eq!(
            SubagentClose::parse(&close).unwrap_err(),
            CloseRejection::Unbounded("omitted")
        );
        let mut close = valid_close();
        close["needs_confirmation"] = json!(["   "]);
        assert_eq!(
            SubagentClose::parse(&close).unwrap_err(),
            CloseRejection::Unbounded("needs_confirmation")
        );
    }

    #[test]
    fn lessons_are_optional_and_bounded() {
        let close = SubagentClose::parse(&valid_close()).unwrap();
        assert!(
            close.lessons.is_empty(),
            "a close without lessons stays valid"
        );
        let mut with_lessons = valid_close();
        with_lessons["lessons"] = json!(["sqlx tests need the 5499 cluster"]);
        assert_eq!(
            SubagentClose::parse(&with_lessons).unwrap().lessons,
            vec!["sqlx tests need the 5499 cluster".to_string()]
        );
        with_lessons["lessons"] = json!(vec!["entry"; CLOSE_MAX_LIST_ENTRIES + 1]);
        assert_eq!(
            SubagentClose::parse(&with_lessons).unwrap_err(),
            CloseRejection::Unbounded("lessons")
        );
    }

    #[test]
    fn extracts_the_last_tagged_close_and_ignores_other_code() {
        let reply = format!(
            "Findings below.\n\n```rust\nfn main() {{}}\n```\n\n```subagent_close\n{}\n```\n\n```subagent_close\n{}\n```\n",
            json!({"schema": SUBAGENT_CLOSE_SCHEMA, "completed": "first"}),
            valid_close(),
        );
        let extracted = extract_close_block(&reply).expect("tagged close is found");
        assert_eq!(extracted, valid_close(), "the last close block wins");
        assert!(SubagentClose::parse(&extracted).is_ok());
    }

    #[test]
    fn an_untagged_json_block_counts_only_when_it_names_the_schema() {
        let reply = format!("```json\n{}\n```", valid_close());
        assert_eq!(extract_close_block(&reply), Some(valid_close()));
        assert_eq!(
            extract_close_block("```json\n{\"schema\": \"other\"}\n```"),
            None
        );
        assert_eq!(extract_close_block("no close at all"), None);
    }

    #[test]
    fn a_broken_tagged_block_is_malformed_not_missing() {
        let extracted = extract_close_block("```subagent_close\n{not json\n```")
            .expect("a tagged block is a declaration even when broken");
        assert!(matches!(
            SubagentClose::parse(&extracted).unwrap_err(),
            CloseRejection::Malformed(_)
        ));
        assert_eq!(
            extract_close_block("```subagent_close\n{\"schema\": 1}"),
            None,
            "an unterminated fence declares nothing"
        );
    }

    #[test]
    fn stripping_leaves_only_the_childs_result() {
        let result =
            json!({"schema": "hsm.company_os.delegated_child_result.v1", "status": "pass"});
        let reply = format!("{result}\n\n```subagent_close\n{}\n```\n", valid_close());
        let stripped = strip_close_blocks(&reply);
        assert_eq!(
            serde_json::from_str::<Value>(&stripped).expect("summary stays one JSON object"),
            result
        );
        let plain = "no close here\n```rust\nfn main() {}\n```";
        assert_eq!(strip_close_blocks(plain), plain, "other code is untouched");
    }

    #[test]
    fn the_instruction_template_parses_as_a_valid_close() {
        let template = extract_close_block(CLOSE_BLOCK_INSTRUCTIONS)
            .expect("the instructions carry a fenced example");
        let close = SubagentClose::parse(&template).expect("the example is a valid close");
        assert_eq!(close.declared_authority, DeclaredAuthority::ReadOnly);
        assert_eq!(close.lessons.len(), 1);
    }

    #[test]
    fn read_only_roles_may_not_declare_mutation() {
        let mut close = valid_close();
        close["declared_authority"] = json!({"mode": "mutating", "domains": ["workspace"]});
        let close = SubagentClose::parse(&close).unwrap();
        assert_eq!(
            close.violation(false),
            Some(CloseViolation::MutationNotPermittedForRole)
        );
        assert_eq!(close.violation(true), None);
        let read_only = SubagentClose::parse(&valid_close()).unwrap();
        assert_eq!(read_only.violation(false), None);
    }
}
