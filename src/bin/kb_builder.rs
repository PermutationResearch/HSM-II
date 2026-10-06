use anyhow::{Context, Result};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};

fn boilerplate(title: &str, body: &str) -> String {
    format!(
        "# {title}\n\n*Last updated:* {date}\n\n{body}\n",
        title = title,
        date = Utc::now().format("%Y-%m-%d"),
        body = body
    )
}

/// Writes a knowledge-base scaffold file. Existing files are treated as
/// hand-maintained (client_registry.md itself says to keep it current via
/// the admin workflow) and are left alone unless `force` is set, so a rerun
/// of this tool cannot silently destroy maintained data.
fn write_file(path: &Path, content: &str, force: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create dir {}", parent.display()))?;
    }
    if path.exists() {
        if !force {
            println!(
                "SKIP {} already exists (use --force to overwrite)",
                path.display()
            );
            return Ok(());
        }
        println!("WARN overwrite {}", path.display());
    }
    fs::write(path, content).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn main() -> Result<()> {
    let force = std::env::args().any(|a| a == "--force");
    // Honor the same env var scripts/kb-builder-via-srt.sh derives CF_DIR from
    // and allowlists for writes, so the sandboxed and unsandboxed runs agree
    // on where the knowledge base actually gets written.
    let kb_root_buf = std::env::var("HSM_COMPANY_FILES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("company-files"));
    let kb_root = kb_root_buf.as_path();
    fs::create_dir_all(kb_root).with_context(|| format!("create dir {}", kb_root.display()))?;

    let client_registry = boilerplate(
        "Client Registry",
        r#"This is a blank scaffold, not real client data. Replace the row below
via the client-registry admin workflow before use.

| Client ID | Name | Industry | Revenue/hr | Tasks Failed | Status |
|-----------|------|----------|------------|--------------|--------|
| <ID> | <replace: client name> | <industry> | <TBD> | <TBD> | <TBD> |

Keep this file up to date via the client-registry admin workflow."#,
    );
    write_file(&kb_root.join("client_registry.md"), &client_registry, force)?;

    let onboarding = boilerplate(
        "Onboarding Checklist",
        r#"### Core Steps
- [ ] Verify KYC/AML compliance (Compliance Analyst)
- [ ] Sign Master Services Agreement
- [ ] Capture revenue-per-hour estimate
- [ ] Add to `client_registry.md`
- [ ] Assign primary point-of-contact (Research, Crypto, or Engineering)

### Quick Links
- `client_registry.md`
- `sop/research_sop.md`
- `sop/crypto_sop.md`
- `sop/engineering_sop.md`"#,
    );
    write_file(&kb_root.join("onboarding_checklist.md"), &onboarding, force)?;

    let research_sop = boilerplate(
        "Research SOP",
        r#"1. Pull latest topics from `research-brief` feed.
2. Allocate one analyst per topic.
3. Draft 800-word brief, review, then publish to `research-hub`.
4. Repurpose into LinkedIn carousel and X thread (see `content_calendar.md`)."#,
    );
    write_file(&kb_root.join("sop").join("research_sop.md"), &research_sop, force)?;

    let crypto_sop = boilerplate(
        "Crypto SOP",
        r#"1. Run `defi-monitor` nightly.
2. Flag any transfer above $500k or protocol risk event.
3. Draft alert, post internally, then emit client digest.
4. Log event in `on_chain_log.md`."#,
    );
    write_file(&kb_root.join("sop").join("crypto_sop.md"), &crypto_sop, force)?;

    let engineering_sop = boilerplate(
        "Engineering SOP",
        r#"1. Triage incoming GitHub issues via `issue-triage`.
2. Prioritize by impact score and client SLA.
3. Assign to sprint backlog, run CI, merge via `pr-review`.
4. Update `release_notes.md` after deployment."#,
    );
    write_file(
        &kb_root.join("sop").join("engineering_sop.md"),
        &engineering_sop,
        force,
    )?;

    let compliance = boilerplate(
        "Compliance Matrix",
        r#"| Regulation | Scope | Owner | Review Frequency |
|------------|-------|-------|------------------|
| GDPR | EU data | <assign owner> | <set frequency> |
| CCPA | US data | <assign owner> | <set frequency> |
| SOC2 | Service Ops | <assign owner> | <set frequency> |
| AML/KYC | All clients | <assign owner> | <set frequency> |"#,
    );
    write_file(&kb_root.join("compliance_matrix.md"), &compliance, force)?;

    let kpi = boilerplate(
        "KPI Dashboard Template",
        r#"## Weekly KPI Dashboard

This is a blank template. Fill in Current/Status from real metrics before use.

| Metric | Target | Current | Status |
|--------|--------|---------|--------|
| ARR Growth | +8% | <fill in> | <fill in> |
| Revenue/hr per employee | $12 | <fill in> | <fill in> |
| Task Success Rate | 98% | <fill in> | <fill in> |
| On-time Delivery | 95% | <fill in> | <fill in> |
| Client churn | <2% | <fill in> | <fill in> |

Data source: `goal-tracker` and `heartbeat` logs."#,
    );
    write_file(&kb_root.join("kpi_dashboard_template.md"), &kpi, force)?;

    let manifest = r#"[[file]]
path = "client_registry.md"
type = "registry"

[[file]]
path = "onboarding_checklist.md"
type = "checklist"

[[file]]
path = "sop/research_sop.md"
type = "sop"

[[file]]
path = "sop/crypto_sop.md"
type = "sop"

[[file]]
path = "sop/engineering_sop.md"
type = "sop"

[[file]]
path = "compliance_matrix.md"
type = "compliance"

[[file]]
path = "kpi_dashboard_template.md"
type = "template"
"#;
    write_file(&kb_root.join("manifest.toml"), manifest, force)?;

    println!(
        "OK knowledge-base assets generated under {}",
        kb_root.display()
    );
    Ok(())
}
