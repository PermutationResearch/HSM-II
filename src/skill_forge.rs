//! Forward Skill Generator — produce a SKILL.md contract from a user-supplied specification.
//!
//! This complements [`crate::trace2skill`] (backward inference from execution traces) with a
//! **forward** path: given a human-readable spec for a new skill, generate a spec-compliant
//! `SKILL.md` file ready to be placed under `skills/<slug>/SKILL.md`.
//!
//! ## AgentSkills SKILL.md format
//!
//! The output follows the [AgentSkills specification](https://agentskills.io/specification)
//! as read by [`crate::skill_markdown::SkillMdCatalog`]:
//!
//! ```markdown
//! ---
//! name: my-skill
//! description: "Short one-liner"
//! version: "1.0.0"
//! allowed-tools: bash read_file write_file
//! ---
//!
//! # My Skill
//! …
//! ```
//!
//! ## Usage
//!
//! ```no_run
//! use hyper_stigmergy::skill_forge::{SkillSpec, SkillForge};
//!
//! let spec = SkillSpec::builder("summarise-emails")
//!     .description("Summarise unread emails and post a digest.")
//!     .tools(["bash", "read_file", "web_search"])
//!     .input("mailbox_path", "Path to the mbox/Maildir folder")
//!     .output("digest_md", "Markdown-formatted email digest")
//!     .example("Summarise /home/user/Maildir", "## Email Digest\n…")
//!     .constraint("Only read; never delete or send messages.")
//!     .build();
//!
//! let md = SkillForge::render(&spec);
//! std::fs::create_dir_all("skills/summarise-emails").unwrap();
//! std::fs::write("skills/summarise-emails/SKILL.md", &md).unwrap();
//! ```

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use chrono::Utc;

// ─── SkillSpec ────────────────────────────────────────────────────────────────

/// A structured specification for a new skill.
#[derive(Debug, Clone)]
pub struct SkillSpec {
    /// Slug — kebab-case identifier, used as directory name and `name:` front-matter value.
    pub slug: String,
    /// One-line description (required by the AgentSkills spec).
    pub description: String,
    /// Optional longer overview paragraph.
    pub overview: Option<String>,
    /// Tools this skill is permitted to use (space-joined in front matter).
    pub tools: Vec<String>,
    /// Input parameters: (name, description).
    pub inputs: Vec<(String, String)>,
    /// Output values: (name, description).
    pub outputs: Vec<(String, String)>,
    /// Worked examples: (prompt, expected-output-sketch).
    pub examples: Vec<SkillExample>,
    /// Hard constraints / invariants the skill must respect.
    pub constraints: Vec<String>,
    /// Optional semver; defaults to "1.0.0".
    pub version: String,
    /// Optional SPDX license identifier; defaults to none (proprietary).
    pub license: Option<String>,
    /// Optional compatibility string (e.g. "claude-3 claude-code").
    pub compatibility: Option<String>,
    /// Free-form extra metadata key→value pairs.
    pub metadata: Vec<(String, String)>,
}

/// One worked example inside a skill.
#[derive(Debug, Clone)]
pub struct SkillExample {
    pub prompt: String,
    pub expected: String,
}

// ─── Builder ─────────────────────────────────────────────────────────────────

/// Fluent builder for [`SkillSpec`].
pub struct SkillSpecBuilder {
    inner: SkillSpec,
}

impl SkillSpec {
    /// Start building a new spec with the given slug.
    pub fn builder(slug: impl Into<String>) -> SkillSpecBuilder {
        let slug = slug.into();
        SkillSpecBuilder {
            inner: SkillSpec {
                slug,
                description: String::new(),
                overview: None,
                tools: Vec::new(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                examples: Vec::new(),
                constraints: Vec::new(),
                version: "1.0.0".into(),
                license: None,
                compatibility: None,
                metadata: Vec::new(),
            },
        }
    }
}

impl SkillSpecBuilder {
    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.inner.description = desc.into();
        self
    }

    pub fn overview(mut self, text: impl Into<String>) -> Self {
        self.inner.overview = Some(text.into());
        self
    }

    pub fn tools<I, S>(mut self, tools: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.inner.tools = tools.into_iter().map(|s| s.into()).collect();
        self
    }

    pub fn input(mut self, name: impl Into<String>, desc: impl Into<String>) -> Self {
        self.inner.inputs.push((name.into(), desc.into()));
        self
    }

    pub fn output(mut self, name: impl Into<String>, desc: impl Into<String>) -> Self {
        self.inner.outputs.push((name.into(), desc.into()));
        self
    }

    pub fn example(mut self, prompt: impl Into<String>, expected: impl Into<String>) -> Self {
        self.inner.examples.push(SkillExample {
            prompt: prompt.into(),
            expected: expected.into(),
        });
        self
    }

    pub fn constraint(mut self, c: impl Into<String>) -> Self {
        self.inner.constraints.push(c.into());
        self
    }

    pub fn version(mut self, v: impl Into<String>) -> Self {
        self.inner.version = v.into();
        self
    }

    pub fn license(mut self, l: impl Into<String>) -> Self {
        self.inner.license = Some(l.into());
        self
    }

    pub fn compatibility(mut self, c: impl Into<String>) -> Self {
        self.inner.compatibility = Some(c.into());
        self
    }

    pub fn meta(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.inner.metadata.push((key.into(), value.into()));
        self
    }

    pub fn build(self) -> SkillSpec {
        self.inner
    }
}

// ─── Validation ───────────────────────────────────────────────────────────────

/// Validate a spec before rendering.
pub fn validate_spec(spec: &SkillSpec) -> Result<()> {
    if spec.slug.trim().is_empty() {
        bail!("skill slug must not be empty");
    }
    // Slugs must be kebab-case (letters, digits, hyphens; no spaces).
    if !spec
        .slug
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("slug '{}' must be alphanumeric/kebab-case (a-z 0-9 - _)", spec.slug);
    }
    if spec.description.trim().is_empty() {
        bail!("skill description must not be empty");
    }
    Ok(())
}

// ─── Renderer ─────────────────────────────────────────────────────────────────

/// Renders a [`SkillSpec`] to a SKILL.md string.
pub struct SkillForge;

impl SkillForge {
    /// Validate and render.  Returns an error if the spec is invalid.
    pub fn render_validated(spec: &SkillSpec) -> Result<String> {
        validate_spec(spec)?;
        Ok(Self::render(spec))
    }

    /// Render without validation (for tests / programmatic use).
    pub fn render(spec: &SkillSpec) -> String {
        let mut out = String::with_capacity(2048);

        // ── Front matter ────────────────────────────────────────────────────
        out.push_str("---\n");
        out.push_str(&format!("name: {}\n", spec.slug));
        // Wrap description in quotes if it contains collon or hash characters.
        let desc = &spec.description;
        if desc.contains(':') || desc.contains('#') {
            out.push_str(&format!("description: \"{}\"\n", desc.replace('"', "\\\"")));
        } else {
            out.push_str(&format!("description: {desc}\n"));
        }
        out.push_str(&format!("version: \"{}\"\n", spec.version));
        if !spec.tools.is_empty() {
            out.push_str(&format!("allowed-tools: {}\n", spec.tools.join(" ")));
        }
        if let Some(lic) = &spec.license {
            out.push_str(&format!("license: {lic}\n"));
        }
        if let Some(compat) = &spec.compatibility {
            out.push_str(&format!("compatibility: {compat}\n"));
        }
        for (k, v) in &spec.metadata {
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push_str("---\n\n");

        // ── Title ────────────────────────────────────────────────────────────
        let display_name = slug_to_title(&spec.slug);
        out.push_str(&format!("# {display_name}\n\n"));

        // ── Overview ─────────────────────────────────────────────────────────
        if let Some(ov) = &spec.overview {
            out.push_str(&format!("{}\n\n", ov.trim()));
        } else {
            out.push_str(&format!("{}\n\n", spec.description.trim()));
        }

        // ── Inputs ────────────────────────────────────────────────────────────
        if !spec.inputs.is_empty() {
            out.push_str("## Inputs\n\n");
            for (name, desc) in &spec.inputs {
                out.push_str(&format!("- **`{name}`** — {desc}\n"));
            }
            out.push('\n');
        }

        // ── Outputs ───────────────────────────────────────────────────────────
        if !spec.outputs.is_empty() {
            out.push_str("## Outputs\n\n");
            for (name, desc) in &spec.outputs {
                out.push_str(&format!("- **`{name}`** — {desc}\n"));
            }
            out.push('\n');
        }

        // ── Allowed Tools ────────────────────────────────────────────────────
        if !spec.tools.is_empty() {
            out.push_str("## Allowed Tools\n\n");
            for tool in &spec.tools {
                out.push_str(&format!("- `{tool}`\n"));
            }
            out.push('\n');
        }

        // ── Constraints ───────────────────────────────────────────────────────
        if !spec.constraints.is_empty() {
            out.push_str("## Constraints\n\n");
            for c in &spec.constraints {
                out.push_str(&format!("- {c}\n"));
            }
            out.push('\n');
        }

        // ── Examples ─────────────────────────────────────────────────────────
        if !spec.examples.is_empty() {
            out.push_str("## Examples\n\n");
            for (i, ex) in spec.examples.iter().enumerate() {
                out.push_str(&format!("### Example {}\n\n", i + 1));
                out.push_str("**Prompt**\n\n");
                out.push_str(&format!("```\n{}\n```\n\n", ex.prompt.trim()));
                out.push_str("**Expected output sketch**\n\n");
                out.push_str(&format!("```\n{}\n```\n\n", ex.expected.trim()));
            }
        }

        // ── Footer ────────────────────────────────────────────────────────────
        let now = Utc::now().format("%Y-%m-%d");
        out.push_str(&format!(
            "---\n*Generated by `hsm_skills generate` on {now}.*\n"
        ));

        out
    }

    /// Write the SKILL.md to `<output_dir>/<slug>/SKILL.md`, creating the directory.
    pub fn write_to_dir(spec: &SkillSpec, skills_root: impl AsRef<Path>) -> Result<PathBuf> {
        validate_spec(spec)?;
        let skill_dir = skills_root.as_ref().join(&spec.slug);
        std::fs::create_dir_all(&skill_dir)?;
        let path = skill_dir.join("SKILL.md");
        std::fs::write(&path, Self::render(spec))?;
        Ok(path)
    }
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Convert a kebab-case slug to a Title Case display name.
///
/// `"summarise-emails"` → `"Summarise Emails"`
fn slug_to_title(slug: &str) -> String {
    slug.split(['-', '_'])
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    first.to_uppercase().to_string() + chars.as_str()
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ─── CLI helpers (used by hsm_skills generate) ───────────────────────────────

/// Parse a `KEY=VALUE` pair for `--meta` flags.
pub fn parse_meta_pair(s: &str) -> Result<(String, String)> {
    if let Some((k, v)) = s.split_once('=') {
        Ok((k.trim().to_string(), v.trim().to_string()))
    } else {
        bail!("--meta expects KEY=VALUE, got: {s}");
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_frontmatter_name() {
        let spec = SkillSpec::builder("my-skill")
            .description("Does something useful.")
            .build();
        let md = SkillForge::render(&spec);
        assert!(md.contains("name: my-skill"), "frontmatter name");
        assert!(md.contains("Does something useful"), "description in body");
    }

    #[test]
    fn renders_tools() {
        let spec = SkillSpec::builder("tool-skill")
            .description("Uses tools.")
            .tools(["bash", "read_file"])
            .build();
        let md = SkillForge::render(&spec);
        assert!(md.contains("allowed-tools: bash read_file"));
        assert!(md.contains("- `bash`"));
    }

    #[test]
    fn renders_io() {
        let spec = SkillSpec::builder("io-skill")
            .description("Has I/O.")
            .input("src", "Source path")
            .output("result", "Processed text")
            .build();
        let md = SkillForge::render(&spec);
        assert!(md.contains("## Inputs"));
        assert!(md.contains("**`src`**"));
        assert!(md.contains("## Outputs"));
        assert!(md.contains("**`result`**"));
    }

    #[test]
    fn renders_example() {
        let spec = SkillSpec::builder("ex-skill")
            .description("With examples.")
            .example("Summarise /tmp/mail", "## Digest\n- email 1")
            .build();
        let md = SkillForge::render(&spec);
        assert!(md.contains("## Examples"));
        assert!(md.contains("Summarise /tmp/mail"));
    }

    #[test]
    fn slug_to_title_works() {
        assert_eq!(slug_to_title("summarise-emails"), "Summarise Emails");
        assert_eq!(slug_to_title("my_skill"), "My Skill");
        assert_eq!(slug_to_title("single"), "Single");
    }

    #[test]
    fn validation_rejects_empty_slug() {
        let spec = SkillSpec::builder("").description("fine").build();
        assert!(validate_spec(&spec).is_err());
    }

    #[test]
    fn validation_rejects_empty_description() {
        let spec = SkillSpec::builder("ok-slug").build();
        assert!(validate_spec(&spec).is_err());
    }

    #[test]
    fn write_to_dir_creates_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let spec = SkillSpec::builder("test-skill")
            .description("A test skill.")
            .tools(["bash"])
            .build();
        let path = SkillForge::write_to_dir(&spec, dir.path()).unwrap();
        assert!(path.exists());
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("name: test-skill"));
    }
}
