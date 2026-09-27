//! Forward Skill Generator — produces SKILL.md contracts from a spec.
//!
//! This is the **forward** direction: given a description of what a skill or
//! sub-agent should do, generate the SKILL.md.  The reverse direction
//! (inferring skills from execution traces) lives in `trace2skill/`.
//!
//! ## Output format
//!
//! Matches the canonical instruction format used across the company packs:
//!
//! ```markdown
//! ---
//! name: <slug>
//! description: >
//!   <one-line description>
//! ---
//!
//! # <Display Name>
//!
//! <Holistic paragraph>
//!
//! ## DO
//! - <positive rule>
//!
//! ## DON'T
//! - <negative rule>
//!
//! ## RULES          (only if if/then conditions were provided)
//! - IF <condition>: <action>
//!
//! ## INPUTS
//! - <input>: <description>
//!
//! ## OUTPUTS
//! - <output>: <description>
//! ```

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// A single input or output parameter for a skill.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillParam {
    pub name: String,
    pub description: String,
    pub required: bool,
}

/// An if/then rule for the RULES section.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRule {
    pub condition: String,
    pub action: String,
}

/// Full specification for a skill or sub-agent contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillSpec {
    /// Machine-readable slug (used in YAML frontmatter and file names).
    pub slug: String,
    /// Human display name (used as `# Heading`).
    pub display_name: String,
    /// Short one-line description (YAML frontmatter).
    pub description: String,
    /// Holistic paragraph: what this skill IS and why it exists.
    pub holistic: String,
    /// Positive rules (DO section).
    pub dos: Vec<String>,
    /// Negative rules (DON'T section).
    pub donts: Vec<String>,
    /// If/then rules (RULES section — omitted if empty).
    pub rules: Vec<SkillRule>,
    /// Input parameters.
    pub inputs: Vec<SkillParam>,
    /// Output parameters.
    pub outputs: Vec<SkillParam>,
    /// Agent that owns this skill (used in `reportsTo`/`skills` YAML).
    pub agent_slug: Option<String>,
    /// Sub-agents this skill may spawn.
    pub sub_agents: Vec<String>,
}

impl SkillSpec {
    /// Quick builder with only the required fields.
    pub fn new(slug: &str, display_name: &str, description: &str, holistic: &str) -> Self {
        Self {
            slug: slug.to_string(),
            display_name: display_name.to_string(),
            description: description.to_string(),
            holistic: holistic.to_string(),
            dos: Vec::new(),
            donts: Vec::new(),
            rules: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            agent_slug: None,
            sub_agents: Vec::new(),
        }
    }

    pub fn with_do(mut self, rule: &str) -> Self {
        self.dos.push(rule.to_string());
        self
    }

    pub fn with_dont(mut self, rule: &str) -> Self {
        self.donts.push(rule.to_string());
        self
    }

    pub fn with_rule(mut self, condition: &str, action: &str) -> Self {
        self.rules.push(SkillRule {
            condition: condition.to_string(),
            action: action.to_string(),
        });
        self
    }

    pub fn with_input(mut self, name: &str, desc: &str, required: bool) -> Self {
        self.inputs.push(SkillParam {
            name: name.to_string(),
            description: desc.to_string(),
            required,
        });
        self
    }

    pub fn with_output(mut self, name: &str, desc: &str, required: bool) -> Self {
        self.outputs.push(SkillParam {
            name: name.to_string(),
            description: desc.to_string(),
            required,
        });
        self
    }
}

// ---------------------------------------------------------------------------
// Generator
// ---------------------------------------------------------------------------

/// Render a [`SkillSpec`] to a SKILL.md string.
pub fn generate(spec: &SkillSpec) -> String {
    let mut out = String::new();

    // ── YAML frontmatter ────────────────────────────────────────────────────
    out.push_str("---\n");
    out.push_str(&format!("name: {}\n", spec.slug));
    out.push_str("description: >\n");
    for line in textwrap(&spec.description, 78, "  ") {
        out.push_str(&format!("{line}\n"));
    }
    if let Some(agent) = &spec.agent_slug {
        out.push_str(&format!("reportsTo: {agent}\n"));
    }
    if !spec.sub_agents.is_empty() {
        out.push_str("subAgents:\n");
        for sa in &spec.sub_agents {
            out.push_str(&format!("  - {sa}\n"));
        }
    }
    out.push_str("---\n\n");

    // ── Title ────────────────────────────────────────────────────────────────
    out.push_str(&format!("# {}\n\n", spec.display_name));

    // ── Holistic paragraph ──────────────────────────────────────────────────
    for line in textwrap(&spec.holistic, 90, "") {
        out.push_str(&format!("{line}\n"));
    }
    out.push('\n');

    // ── DO ──────────────────────────────────────────────────────────────────
    if !spec.dos.is_empty() {
        out.push_str("## DO\n");
        for rule in &spec.dos {
            out.push_str(&format!("- {rule}\n"));
        }
        out.push('\n');
    }

    // ── DON'T ───────────────────────────────────────────────────────────────
    if !spec.donts.is_empty() {
        out.push_str("## DON'T\n");
        for rule in &spec.donts {
            out.push_str(&format!("- {rule}\n"));
        }
        out.push('\n');
    }

    // ── RULES (if/then) ─────────────────────────────────────────────────────
    if !spec.rules.is_empty() {
        out.push_str("## RULES\n");
        for rule in &spec.rules {
            out.push_str(&format!("- IF {}: {}\n", rule.condition, rule.action));
        }
        out.push('\n');
    }

    // ── INPUTS ──────────────────────────────────────────────────────────────
    if !spec.inputs.is_empty() {
        out.push_str("## INPUTS\n");
        for p in &spec.inputs {
            let req = if p.required { " *(required)*" } else { "" };
            out.push_str(&format!("- **{}**{}: {}\n", p.name, req, p.description));
        }
        out.push('\n');
    }

    // ── OUTPUTS ─────────────────────────────────────────────────────────────
    if !spec.outputs.is_empty() {
        out.push_str("## OUTPUTS\n");
        for p in &spec.outputs {
            let req = if p.required {
                " *(always present)*"
            } else {
                " *(optional)*"
            };
            out.push_str(&format!("- **{}**{}: {}\n", p.name, req, p.description));
        }
        out.push('\n');
    }

    out
}

/// Generate a skill and write it to `dir/<slug>/SKILL.md`, creating the
/// directory if needed.  Returns the path written.
pub fn write_skill(
    spec: &SkillSpec,
    skills_dir: &std::path::Path,
) -> anyhow::Result<std::path::PathBuf> {
    let dir = skills_dir.join(&spec.slug);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("SKILL.md");
    std::fs::write(&path, generate(spec))?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Simple word-wrapper (no external dep)
// ---------------------------------------------------------------------------

fn textwrap(text: &str, width: usize, indent: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = indent.to_string();
    for word in text.split_whitespace() {
        if current == indent {
            // Fresh line: always place the word here, even if it alone
            // overflows `width` — there is nothing to wrap it against, and
            // pushing `current` (== indent, i.e. blank) would emit a
            // spurious empty line.
            current.push_str(word);
        } else if current.len() + word.len() + 1 > width {
            lines.push(current.trim_end().to_string());
            current = format!("{indent}{word}");
        } else {
            current.push(' ');
            current.push_str(word);
        }
    }
    if !current.trim().is_empty() {
        lines.push(current.trim_end().to_string());
    }
    lines
}

// ---------------------------------------------------------------------------
// Built-in templates for common credential-related skills
// ---------------------------------------------------------------------------

/// Generate a `credential-check` skill for an agent that needs to verify its
/// own API keys before starting work.
pub fn credential_check_skill(agent_slug: &str, cred_names: &[&str]) -> SkillSpec {
    let creds_list = cred_names.join(", ");
    SkillSpec::new(
        "credential-check",
        "Credential Check",
        "Verify all required credentials are valid before starting any task.",
        &format!(
            "The credential-check skill ensures that all API keys and secrets required by \
             this agent ({agent_slug}) are present and valid before any task execution begins. \
             Required credentials: {creds_list}. This skill uses the HSM vault broker to \
             materialise credentials and the verifier to confirm each one."
        ),
    )
    .with_do("Call hsm_creds verify for each required credential before accepting any task")
    .with_do("Log the verification result with timestamp to the agent scratchpad")
    .with_do("Proceed only when all credentials return valid=true")
    .with_dont("Cache verification results for longer than 1 hour")
    .with_dont("Expose raw credential values in logs or outputs")
    .with_dont("Accept tasks if any credential returns recommend_reauth=true")
    .with_rule(
        "any credential returns valid=false",
        "HALT — log the failure and request re-auth before resuming",
    )
    .with_rule(
        "credential TTL < 300 seconds remaining",
        "re-materialise via broker before proceeding",
    )
    .with_input("cred_names", "List of credential names to verify", true)
    .with_output(
        "all_valid",
        "true if every credential passed verification",
        true,
    )
    .with_output(
        "failures",
        "List of credential names that failed verification",
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_skill_md() {
        let spec = SkillSpec::new(
            "test-skill",
            "Test Skill",
            "A test skill for unit testing.",
            "This skill exists to verify that the generator produces well-formed output.",
        )
        .with_do("Always produce output in the declared format")
        .with_dont("Return empty outputs on success")
        .with_rule("input is empty", "return an error immediately")
        .with_input("query", "The input query string", true)
        .with_output("result", "The processed result", true);

        let md = generate(&spec);
        assert!(md.contains("name: test-skill"));
        assert!(md.contains("# Test Skill"));
        assert!(md.contains("## DO"));
        assert!(md.contains("## DON'T"));
        assert!(md.contains("## RULES"));
        assert!(md.contains("## INPUTS"));
        assert!(md.contains("## OUTPUTS"));
        assert!(md.contains("IF input is empty:"));
    }
}
