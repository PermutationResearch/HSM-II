//! Per-turn context assembly stats (tiers, bytes, truncation) for debugging and cost control.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Rough lifecycle tier (hot = always try to keep; cold = cut first under budget pressure — today used for manifest only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextTier {
    Hot,
    Warm,
    Cold,
}

/// One prompt section after assembly.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextSectionStat {
    pub key: String,
    pub tier: ContextTier,
    /// UTF-8 length before cap/truncation.
    pub raw_bytes: usize,
    /// Bytes actually concatenated into the system prompt.
    pub emitted_bytes: usize,
    pub truncated: bool,
    pub included: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest_sha256: Option<String>,
    /// Why the section was left out or cut. `None` when `included && !truncated`.
    /// Stable, machine-readable, e.g. `empty`, `disabled:HSM_X`, `no_agent_binding`,
    /// `policy_discard`, `budget_cap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omission_reason: Option<String>,
    /// Where the content came from when that is not obvious from the key, e.g.
    /// `hybrid_search` vs `recent_fallback` for memory sections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Full snapshot for a single `assemble` call.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ContextManifest {
    pub sections: Vec<ContextSectionStat>,
    pub total_raw_bytes: usize,
    pub total_emitted_bytes: usize,
}

/// One candidate section offered to the context compiler, before the
/// include/omit decision is recorded.
#[derive(Clone, Debug)]
pub struct ContextSectionInput<'a> {
    pub key: &'a str,
    pub content: &'a str,
    /// Set when the section was not produced at all (feature disabled, no
    /// binding, policy discard). An empty `content` with no reason is
    /// recorded as `empty`.
    pub omission_reason: Option<String>,
    pub source: Option<String>,
}

impl<'a> ContextSectionInput<'a> {
    pub fn new(key: &'a str, content: &'a str) -> Self {
        Self {
            key,
            content,
            omission_reason: None,
            source: None,
        }
    }

    pub fn omitted(key: &'a str, reason: impl Into<String>) -> Self {
        Self {
            key,
            content: "",
            omission_reason: Some(reason.into()),
            source: None,
        }
    }

    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

impl ContextManifest {
    pub fn included_count(&self) -> usize {
        self.sections.iter().filter(|s| s.included).count()
    }

    pub fn omitted_count(&self) -> usize {
        self.sections.iter().filter(|s| !s.included).count()
    }

    pub fn truncated_count(&self) -> usize {
        self.sections.iter().filter(|s| s.truncated).count()
    }

    pub fn summary_line(&self) -> String {
        let mut hot = 0usize;
        let mut warm = 0usize;
        let mut cold = 0usize;
        for s in &self.sections {
            if !s.included {
                continue;
            }
            match s.tier {
                ContextTier::Hot => hot += s.emitted_bytes,
                ContextTier::Warm => warm += s.emitted_bytes,
                ContextTier::Cold => cold += s.emitted_bytes,
            }
        }
        format!(
            "sections={} raw_bytes={} emitted_bytes={} (hot={} warm={} cold={})",
            self.sections.len(),
            self.total_raw_bytes,
            self.total_emitted_bytes,
            hot,
            warm,
            cold
        )
    }
}

/// Logical sections for [`GET /api/company/tasks/:task_id/llm-context`](crate::company_os::agents).
/// Keys are stable: `company`, `document_profile`, `vision_alignment`, `shared_memory`, `agent_memory`, `task`, `agent_profile`.
pub fn company_task_llm_context_manifest<F>(
    chunks: Vec<(&str, usize)>,
    tier_for: F,
) -> ContextManifest
where
    F: Fn(&str) -> ContextTier,
{
    let mut manifest = ContextManifest::default();
    for (key, bytes) in chunks {
        let tier = tier_for(key);
        manifest.total_raw_bytes += bytes;
        manifest.total_emitted_bytes += bytes;
        manifest.sections.push(ContextSectionStat {
            key: key.to_string(),
            tier,
            raw_bytes: bytes,
            emitted_bytes: bytes,
            truncated: false,
            included: true,
            digest_sha256: None,
            omission_reason: None,
            source: None,
        });
    }
    manifest
}

/// Content-bearing Company OS manifest. Each emitted section is addressable by
/// a digest of the exact UTF-8 text supplied to the model.
pub fn company_task_llm_context_manifest_with_content<F>(
    chunks: Vec<(&str, &str)>,
    tier_for: F,
) -> ContextManifest
where
    F: Fn(&str) -> ContextTier,
{
    company_task_llm_context_manifest_with_sections(
        chunks
            .into_iter()
            .map(|(key, content)| ContextSectionInput::new(key, content))
            .collect(),
        tier_for,
    )
}

/// Content-bearing manifest that also records what was *not* given to the
/// model and why. An omitted section still appears, with `included: false`,
/// zero emitted bytes, and its reason, so a later reader can tell "the
/// compiler chose to leave this out" from "nobody ever asked for it".
pub fn company_task_llm_context_manifest_with_sections<F>(
    sections: Vec<ContextSectionInput<'_>>,
    tier_for: F,
) -> ContextManifest
where
    F: Fn(&str) -> ContextTier,
{
    let mut manifest = ContextManifest::default();
    for section in sections {
        let tier = tier_for(section.key);
        let bytes = section.content.len();
        let included = section.omission_reason.is_none() && bytes > 0;
        let omission_reason = if included {
            None
        } else {
            Some(
                section
                    .omission_reason
                    .unwrap_or_else(|| "empty".to_string()),
            )
        };
        manifest.total_raw_bytes += bytes;
        if included {
            manifest.total_emitted_bytes += bytes;
        }
        manifest.sections.push(ContextSectionStat {
            key: section.key.to_string(),
            tier,
            raw_bytes: bytes,
            emitted_bytes: if included { bytes } else { 0 },
            truncated: false,
            included,
            digest_sha256: included
                .then(|| format!("sha256:{:x}", Sha256::digest(section.content.as_bytes()))),
            omission_reason,
            source: section.source,
        });
    }
    manifest
}

/// Digest of the exact rendered text handed to the model.
pub fn rendered_digest(rendered: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(rendered.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_sections_are_recorded_with_a_reason_and_no_bytes() {
        let manifest = company_task_llm_context_manifest_with_sections(
            vec![
                ContextSectionInput::new("task", "hello"),
                ContextSectionInput::omitted("vision_alignment", "disabled:HSM_VISION"),
                ContextSectionInput::new("agent_memory", ""),
            ],
            |_| ContextTier::Warm,
        );
        assert_eq!(manifest.included_count(), 1);
        assert_eq!(manifest.omitted_count(), 2);
        assert_eq!(manifest.total_emitted_bytes, 5);
        let vision = &manifest.sections[1];
        assert!(!vision.included);
        assert_eq!(
            vision.omission_reason.as_deref(),
            Some("disabled:HSM_VISION")
        );
        assert_eq!(vision.digest_sha256, None);
        let agent = &manifest.sections[2];
        assert_eq!(agent.omission_reason.as_deref(), Some("empty"));
    }

    #[test]
    fn omission_reason_is_absent_from_included_sections_on_the_wire() {
        let manifest = company_task_llm_context_manifest_with_sections(
            vec![ContextSectionInput::new("task", "x").with_source("inline")],
            |_| ContextTier::Hot,
        );
        let json = serde_json::to_value(&manifest).unwrap();
        assert!(json["sections"][0].get("omission_reason").is_none());
        assert_eq!(json["sections"][0]["source"], "inline");
    }

    #[test]
    fn content_manifest_digests_exact_emitted_sections() {
        let manifest =
            company_task_llm_context_manifest_with_content(vec![("task", "hello")], |_| {
                ContextTier::Hot
            });
        assert_eq!(manifest.total_emitted_bytes, 5);
        assert_eq!(
            manifest.sections[0].digest_sha256.as_deref(),
            Some("sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
    }
}
