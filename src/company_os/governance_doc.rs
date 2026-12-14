//! GOVERNANCE.md generator (bead hsm-doctrine-generated-governance-md-aai3).
//!
//! Decision rights in this repo are ENFORCED in code — operator verb
//! dispositions, per-effect approval classes, subagent lane authority, the
//! risk-posture dial, the CCIR registry. What was missing is the legible
//! projection a human can read without grepping enforcement sites. This
//! module renders `GOVERNANCE.md` FROM those tables; the document is
//! generated one-way (code → doc) and a hand edit outside the human-owned
//! block is drift the test below fails.
//!
//! Discipline borrowed from the tasks-index drift guard: hand-written policy
//! files rot and read as regressions, so the only hand-written part is the
//! intent block between the human markers, preserved byte-for-byte across
//! regenerations. Every enumeration below goes through an exhaustive `match`
//! on the source enum — adding a variant breaks this build until the
//! generator (and therefore the document) knows about it.
//!
//! Regenerate with:
//! `HSM_REGENERATE_GOVERNANCE_MD=1 cargo test --lib governance_doc`

use company_os_api::operator::operator_vocabulary;
use hsm_api_contract::extension::EffectClass;

use super::ccir_registry::CcirAction;
use super::risk_posture::RiskPosture;
use super::subagent_delegation::SubagentRole;
use super::worker_lane::WorkerLane;

/// Marker opening the only hand-written section.
pub const HUMAN_BEGIN: &str = "<!-- human:begin -->";
/// Marker closing the only hand-written section.
pub const HUMAN_END: &str = "<!-- human:end -->";

/// Seed intent block used when no document exists yet. Operators edit the
/// text between the markers; regeneration preserves it byte-for-byte.
const DEFAULT_HUMAN_SECTION: &str = "\
## Intent and non-goals (human-owned)

_Edit this section between the markers; everything else is generated._

Company OS is a governed control plane: the model proposes, the harness
enforces, and a human or a narrow policy gate commands. Non-goals: this
document grants nothing — it describes what the code refuses.";

/// The hand-written block of an existing document, markers excluded.
pub fn extract_human_section(existing: &str) -> Option<&str> {
    let start = existing.find(HUMAN_BEGIN)? + HUMAN_BEGIN.len();
    let end = existing[start..].find(HUMAN_END)? + start;
    Some(existing[start..end].trim_matches('\n'))
}

fn effect_class_row(class: EffectClass) -> String {
    // Exhaustive: a new EffectClass variant fails this build until the
    // generator learns it.
    let name = match class {
        EffectClass::Pure => "pure",
        EffectClass::ReadOnly => "read_only",
        EffectClass::LocalArtifact => "local_artifact",
        EffectClass::DatabaseMutation => "database_mutation",
        EffectClass::WorkspaceMutation => "workspace_mutation",
        EffectClass::ExternalMutation => "external_mutation",
        EffectClass::FinancialEffect => "financial_effect",
        EffectClass::CommunicationEffect => "communication_effect",
        EffectClass::IdentityOrPermissionChange => "identity_or_permission_change",
        EffectClass::DestructiveEffect => "destructive_effect",
    };
    let yes_no = |flag: bool| if flag { "yes" } else { "no" };
    format!(
        "| `{name}` | {} | {} | {} |",
        yes_no(class.requires_receipt()),
        yes_no(class.requires_verification()),
        yes_no(class.requires_idempotency()),
    )
}

const ALL_EFFECT_CLASSES: [EffectClass; 10] = [
    EffectClass::Pure,
    EffectClass::ReadOnly,
    EffectClass::LocalArtifact,
    EffectClass::DatabaseMutation,
    EffectClass::WorkspaceMutation,
    EffectClass::ExternalMutation,
    EffectClass::FinancialEffect,
    EffectClass::CommunicationEffect,
    EffectClass::IdentityOrPermissionChange,
    EffectClass::DestructiveEffect,
];

const ALL_SUBAGENT_ROLES: [SubagentRole; 5] = [
    SubagentRole::Scout,
    SubagentRole::Researcher,
    SubagentRole::Reviewer,
    SubagentRole::Oracle,
    SubagentRole::Worker,
];

fn subagent_role_row(role: SubagentRole) -> String {
    let name = match role {
        SubagentRole::Scout => "scout",
        SubagentRole::Researcher => "researcher",
        SubagentRole::Reviewer => "reviewer",
        SubagentRole::Oracle => "oracle",
        SubagentRole::Worker => "worker",
    };
    let lane = match role.worker_lane() {
        WorkerLane::Full => "full (mutating)",
        WorkerLane::Lite => "lite (read-only)",
    };
    format!(
        "| `{name}` | {lane} | {} |",
        if role.may_declare_mutation() {
            "may declare mutation"
        } else {
            "mutation claim = contract violation"
        }
    )
}

/// Render the full document around the given human-owned block.
pub fn render_governance_md(human_section: &str) -> String {
    let vocabulary = serde_json::to_value(operator_vocabulary()).expect("vocabulary serializes");
    let mut doc = String::new();
    doc.push_str(
        "# Company OS Governance\n\n\
         **GENERATED — do not edit outside the human-owned block.** This document is\n\
         a projection of the enforcement tables in code; regenerate with\n\
         `HSM_REGENERATE_GOVERNANCE_MD=1 cargo test --lib governance_doc`. A hand edit\n\
         anywhere else fails the `governance_md_is_current` drift test.\n\n",
    );
    doc.push_str(HUMAN_BEGIN);
    doc.push('\n');
    doc.push_str(human_section);
    doc.push('\n');
    doc.push_str(HUMAN_END);
    doc.push_str("\n\n");

    // ── Operator verbs ─────────────────────────────────────────────────
    doc.push_str(&format!(
        "## Operator verb dispositions\n\nSource: `crates/company-os-api/src/operator.rs` \
         (`{}` v{}). Dispositions: `read_only` observes, `governed` mutates under\n\
         governance receipts, `preview_only` never executes, `unsupported` refuses.\n\n\
         | Verb | Disposition | Authority | Evidence family |\n|---|---|---|---|\n",
        vocabulary["schema"].as_str().unwrap_or("?"),
        vocabulary["version"],
    ));
    if let Some(verbs) = vocabulary["verbs"].as_array() {
        for verb in verbs {
            doc.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                verb["verb"].as_str().unwrap_or("?"),
                verb["disposition"].as_str().unwrap_or("?"),
                verb["authority"].as_str().unwrap_or("?"),
                verb["evidence"].as_str().unwrap_or("?"),
            ));
        }
    }

    // ── Effect classes ─────────────────────────────────────────────────
    doc.push_str(
        "\n## Tool effect classes\n\nSource: `crates/hsm-api-contract/src/extension.rs`. \
         Every extension tool call declares an effect class; approval is\n\
         `policy_controlled` by default, and an authoritative policy decision of\n\
         `require_human_approval` or `deny` cannot be overridden by the model.\n\n\
         | Effect class | Receipt required | Verification required | Idempotency required |\n\
         |---|---|---|---|\n",
    );
    for class in ALL_EFFECT_CLASSES {
        doc.push_str(&effect_class_row(class));
        doc.push('\n');
    }

    // ── Subagent lanes ─────────────────────────────────────────────────
    doc.push_str(
        "\n## Subagent role lanes\n\nSource: `src/company_os/subagent_delegation.rs`. The lane, \
         not the charter prose, is the authority boundary; a read-only role whose close block\n\
         declares mutation is a checkable contract violation at settlement.\n\n\
         | Role | Worker lane | Close-contract authority |\n|---|---|---|\n",
    );
    for role in ALL_SUBAGENT_ROLES {
        doc.push_str(&subagent_role_row(role));
        doc.push('\n');
    }

    // ── Posture and CCIR ───────────────────────────────────────────────
    doc.push_str(&format!(
        "\n## Risk posture and CCIR halt registry\n\nSources: `src/company_os/risk_posture.rs`, \
         `src/company_os/ccir_registry.rs`,\n`docs/company-os/CCIR_REGISTRY.md`.\n\n\
         Posture levels (floors, never relaxations): `{}` → `{}` → `{}`. An unknown\n\
         stored level reads as `{}` (fail closed). Under `elevated`, HITL `auto` is\n\
         treated as `ask`; under `lockdown`, every HITL decision surfaces to a human\n\
         and worker dispatch refuses with HTTP 423 `posture_lockdown`, receipted.\n\n\
         CCIR conditions match escalation envelopes and act with `{}`, `{}`, or `{}`;\n\
         a trip may only raise posture, and lowering is always a human act on the\n\
         governed posture endpoint. Arming, disarming, and trips are receipted\n\
         governance events.\n",
        RiskPosture::Normal.slug(),
        RiskPosture::Elevated.slug(),
        RiskPosture::Lockdown.slug(),
        RiskPosture::Lockdown.slug(),
        CcirAction::Advise.slug(),
        CcirAction::RaisePostureElevated.slug(),
        CcirAction::RaisePostureLockdown.slug(),
    ));

    // ── Standing defaults ──────────────────────────────────────────────
    doc.push_str(
        r#"
## Standing fail-closed defaults

- Delegation enforcement is ON by default (`enforce_delegation`); a live
principal token is not authority on its own — it needs a scoped delegation
from an owner/admin (see `require_governed_principal_tx`).
- `company_agents.role` is a job title; only `owner`/`admin` carry authority.
- Refusals are receipted, never silent (`hsm-refusal-receipts-g3ki`).
- Task evidence is class-typed; `repo_grounded` citations are validated
against the workspace at record time (`src/company_os/task_evidence.rs`).
- The three operating rules (`docs/company-os/OPERATING_RULES.md`) are enforced
at admission:
  - **Adversarial-client spiral**: a customer with any failed task gets no new
    task started (`counterparty_failure_history`) until an operator releases
    that task.
  - **Memory loss**: after a reported context wipe, an agent's governed tool
    calls are refused (`state_readback_required`) until it reads the task state
    back.
  - **Split staffing**: an agent holding `max_active_tasks_per_agent` live
    leases (default 1) is refused another task (`agent_at_task_limit`).

## Related documents

- `docs/company-os/OPERATING_RULES.md`
- `docs/company-os/CCIR_REGISTRY.md`
- `docs/company-os/COMPANY_OS_GOVERNANCE_LEDGER_RUNTIME_AND_RESILIENCE.md`
- `docs/company-os/MODEL_GOVERNANCE.md`
- `docs/company-os/LLM_GOVERNANCE_BOUNDARY_CONTRACT.md`
"#,
    );
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const DOC_PATH: &str = "GOVERNANCE.md";

    /// Drift guard in the tasks-index style: the committed document must be
    /// byte-identical to what the enforcement tables render (human block
    /// preserved). Regenerate with `HSM_REGENERATE_GOVERNANCE_MD=1`.
    #[test]
    fn governance_md_is_current() {
        let existing = std::fs::read_to_string(DOC_PATH).ok();
        let human = existing
            .as_deref()
            .and_then(extract_human_section)
            .unwrap_or(DEFAULT_HUMAN_SECTION);
        let rendered = render_governance_md(human);
        let regenerate = std::env::var("HSM_REGENERATE_GOVERNANCE_MD").as_deref() == Ok("1");
        if regenerate {
            std::fs::write(DOC_PATH, &rendered).expect("write GOVERNANCE.md");
            return;
        }
        let Some(existing) = existing else {
            panic!(
                "GOVERNANCE.md is missing; generate it with \
                 HSM_REGENERATE_GOVERNANCE_MD=1 cargo test --lib governance_doc"
            );
        };
        assert_eq!(
            existing, rendered,
            "GOVERNANCE.md has drifted from the enforcement tables; regenerate with \
             HSM_REGENERATE_GOVERNANCE_MD=1 cargo test --lib governance_doc"
        );
    }

    #[test]
    fn human_section_survives_regeneration_byte_for_byte() {
        let human = "## Intent\n\nWe the operators, in order to form a more governed union.";
        let first = render_governance_md(human);
        let extracted = extract_human_section(&first).expect("markers present");
        assert_eq!(extracted, human);
        let second = render_governance_md(extracted);
        assert_eq!(first, second, "regeneration must be a fixed point");
    }

    #[test]
    fn generated_doc_covers_every_table() {
        let doc = render_governance_md(DEFAULT_HUMAN_SECTION);
        for needle in [
            "Operator verb dispositions",
            "Tool effect classes",
            "Subagent role lanes",
            "Risk posture and CCIR halt registry",
            "`destructive_effect`",
            "`worker` | full (mutating)",
            "posture_lockdown",
        ] {
            assert!(doc.contains(needle), "generated doc missing {needle:?}");
        }
        assert!(Path::new("docs/company-os/CCIR_REGISTRY.md").exists());
    }
}
