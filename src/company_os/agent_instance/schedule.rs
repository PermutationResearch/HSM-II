//! `schedule.yaml` at the root of a company's git workspace: the rules that
//! wake instances. The file is read from the committed `HEAD`, never from the
//! working tree, so a half-saved edit cannot change what runs.
//!
//! ```yaml
//! version: 1
//! rules:
//!   - id: morning-digest
//!     agent: specter
//!     at: "0 9 * * 1-5"            # cron (UTC), or an RFC 3339 instant for a one-shot
//!     prompt: Send the morning digest to email:adam@example.com.
//!   - id: answer-mail
//!     agent: specter
//!     on: message                  # wake when a message reaches the agent
//!     prompt: Triage the new message and reply if it needs an answer.
//! ```
//!
//! A file that does not validate is rejected whole: the previously compiled
//! rules stay in force and the rejection is recorded with its reason.

use std::collections::HashSet;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use cron::Schedule;
use serde::Deserialize;

use crate::company_os::daemon_scheduler::{due_occurrence, extract_cron_expr};

pub(crate) const SCHEDULE_FILE: &str = "schedule.yaml";
const MAX_RULES: usize = 100;
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_PROMPT_CHARS: usize = 4000;
/// The only event an `on:` rule can name today: a message delivered to the
/// agent through an instance address.
pub(crate) const ON_MESSAGE: &str = "message";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuleTrigger {
    /// Normalised 6/7-field cron expression, evaluated in UTC.
    Cron(String),
    Once(DateTime<Utc>),
    On(String),
}

impl RuleTrigger {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Cron(_) => "cron",
            Self::Once(_) => "once",
            Self::On(_) => "on",
        }
    }

    pub(crate) fn spec(&self) -> String {
        match self {
            Self::Cron(expr) => expr.clone(),
            Self::Once(at) => at.to_rfc3339(),
            Self::On(event) => event.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScheduleRule {
    pub(crate) id: String,
    pub(crate) agent: String,
    pub(crate) trigger: RuleTrigger,
    pub(crate) prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    version: u32,
    #[serde(default)]
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    id: String,
    agent: String,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    on: Option<String>,
    prompt: String,
}

pub(crate) fn parse_schedule(text: &str) -> Result<Vec<ScheduleRule>, String> {
    if text.len() > MAX_FILE_BYTES {
        return Err(format!("{SCHEDULE_FILE} exceeds {MAX_FILE_BYTES} bytes"));
    }
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let raw: RawFile =
        serde_yaml::from_str(text).map_err(|e| format!("{SCHEDULE_FILE} is not valid: {e}"))?;
    if raw.version != 1 {
        return Err(format!(
            "{SCHEDULE_FILE} version {} is not supported (expected 1)",
            raw.version
        ));
    }
    if raw.rules.len() > MAX_RULES {
        return Err(format!("{SCHEDULE_FILE} has more than {MAX_RULES} rules"));
    }
    let mut seen = HashSet::new();
    raw.rules
        .into_iter()
        .map(|rule| {
            let id = rule.id.trim().to_string();
            if !valid_rule_id(&id) {
                return Err(format!(
                    "rule id `{id}` must be 1-64 chars of a-z, 0-9, '-' or '_' starting with a letter or digit"
                ));
            }
            if !seen.insert(id.clone()) {
                return Err(format!("rule id `{id}` appears twice"));
            }
            let agent = rule.agent.trim().to_string();
            if agent.is_empty() {
                return Err(format!("rule `{id}` has no agent"));
            }
            let prompt = rule.prompt.trim().to_string();
            if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
                return Err(format!(
                    "rule `{id}` prompt must be 1-{MAX_PROMPT_CHARS} chars"
                ));
            }
            let trigger = match (rule.at.as_deref().map(str::trim), rule.on.as_deref().map(str::trim)) {
                (Some(at), None) => parse_at(&id, at)?,
                (None, Some(on)) if on == ON_MESSAGE => RuleTrigger::On(ON_MESSAGE.to_string()),
                (None, Some(on)) => {
                    return Err(format!(
                        "rule `{id}` on: `{on}` is not a supported event (supported: {ON_MESSAGE})"
                    ))
                }
                _ => return Err(format!("rule `{id}` needs exactly one of at: or on:")),
            };
            Ok(ScheduleRule {
                id,
                agent,
                trigger,
                prompt,
            })
        })
        .collect()
}

fn parse_at(id: &str, at: &str) -> Result<RuleTrigger, String> {
    if let Ok(instant) = DateTime::parse_from_rfc3339(at) {
        return Ok(RuleTrigger::Once(instant.with_timezone(&Utc)));
    }
    extract_cron_expr(at)
        .map(RuleTrigger::Cron)
        .ok_or_else(|| format!("rule `{id}` at: `{at}` is neither cron nor an RFC 3339 instant"))
}

fn valid_rule_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// The occurrence that makes a time rule due now, if any. Cron rules fire once
/// for the first occurrence after the watermark that is not in the future
/// (missed occurrences during downtime collapse into one). A one-shot fires
/// once when its instant has passed.
pub(crate) fn due_now(
    kind: &str,
    spec: &str,
    watermark: DateTime<Utc>,
    last_fired_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    match kind {
        "cron" => Schedule::from_str(spec)
            .ok()
            .and_then(|schedule| due_occurrence(&schedule, watermark, now)),
        "once" => DateTime::parse_from_rfc3339(spec)
            .ok()
            .map(|at| at.with_timezone(&Utc))
            .filter(|at| last_fired_at.is_none() && *at <= now),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_valid_file_compiles_every_rule_kind() {
        let rules = parse_schedule(
            r#"
version: 1
rules:
  - id: morning-digest
    agent: specter
    at: "0 9 * * 1-5"
    prompt: Send the digest.
  - id: launch
    agent: specter
    at: "2026-11-01T14:00:00Z"
    prompt: Announce the launch.
  - id: answer-mail
    agent: researcher
    on: message
    prompt: Triage it.
"#,
        )
        .expect("valid schedule");
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].trigger, RuleTrigger::Cron("0 0 9 * * 1-5".into()));
        assert_eq!(
            rules[1].trigger,
            RuleTrigger::Once(Utc.with_ymd_and_hms(2026, 11, 1, 14, 0, 0).unwrap())
        );
        assert_eq!(rules[2].trigger, RuleTrigger::On("message".into()));
        assert_eq!(rules[2].agent, "researcher");
    }

    #[test]
    fn an_empty_file_means_no_rules() {
        assert_eq!(parse_schedule("  \n"), Ok(Vec::new()));
        assert_eq!(parse_schedule("version: 1\n"), Ok(Vec::new()));
    }

    #[test]
    fn invalid_files_are_rejected_with_the_offending_rule_named() {
        let cases = [
            ("version: 2\nrules: []\n", "version 2"),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, prompt: p}\n",
                "exactly one of at: or on:",
            ),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, at: '0 9 * * *', on: message, prompt: p}\n",
                "exactly one of at: or on:",
            ),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, at: 'every morning', prompt: p}\n",
                "neither cron nor",
            ),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, on: email, prompt: p}\n",
                "not a supported event",
            ),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, on: message, prompt: p}\n  - {id: a, agent: y, on: message, prompt: q}\n",
                "appears twice",
            ),
            (
                "version: 1\nrules:\n  - {id: Bad!, agent: x, on: message, prompt: p}\n",
                "rule id",
            ),
            (
                "version: 1\nrules:\n  - {id: a, agent: x, on: message, prompt: p, extra: 1}\n",
                "unknown field",
            ),
        ];
        for (text, expected) in cases {
            let error = parse_schedule(text).expect_err(text);
            assert!(error.contains(expected), "{text:?} -> {error}");
        }
    }

    #[test]
    fn a_cron_rule_fires_once_for_missed_occurrences_and_not_before_the_next() {
        let at = |h, m| Utc.with_ymd_and_hms(2026, 10, 13, h, m, 0).unwrap();
        let spec = "0 0 9 * * *";
        assert_eq!(due_now("cron", spec, at(8, 0), None, at(8, 59)), None);
        assert_eq!(
            due_now("cron", spec, at(8, 0), None, at(9, 30)),
            Some(at(9, 0))
        );
        // After firing, the watermark moves to now: nothing again today.
        assert_eq!(
            due_now("cron", spec, at(9, 30), Some(at(9, 30)), at(23, 0)),
            None
        );
    }

    #[test]
    fn a_one_shot_fires_once_after_its_instant() {
        let at = |h| Utc.with_ymd_and_hms(2026, 10, 13, h, 0, 0).unwrap();
        let spec = at(12).to_rfc3339();
        assert_eq!(due_now("once", &spec, at(0), None, at(11)), None);
        assert_eq!(due_now("once", &spec, at(0), None, at(13)), Some(at(12)));
        assert_eq!(due_now("once", &spec, at(0), Some(at(13)), at(14)), None);
        assert_eq!(due_now("on", "message", at(0), None, at(14)), None);
    }
}
