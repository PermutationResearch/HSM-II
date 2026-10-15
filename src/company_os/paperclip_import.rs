//! Import Paperclip-style **company packs** from `hsmii_home` on disk into `company_agents` + context index.
//!
//! **Canonical path:** roster and skills land in **Postgres** for the given `company_id` (`company_agents`,
//! optional context append). This is the supported bridge from pack layout → Company OS.
//!
//! The optional in-process Paperclip `IntelligenceLayer` (`/api/paperclip/*`, `paperclip-experiments` feature) is a **global demo**;
//! do not treat it as a second goal registry — use `goals` / `tasks` in Company OS and `tasks.capability_refs`
//! to link work to skills and SOPs.
//!
//! Layout (e.g. `paperclipai/companies` packs):
//! - `{hsmii_home}/agents/{id}/AGENTS.md` — YAML front matter + markdown briefing
//! - `{hsmii_home}/skills/**/SKILL.md` — optional; nested paths become slugs (e.g. `devops/webhook-subscriptions`)
//!
//! **Shared skill libraries** (usable by every agent once imported): set `HSM_SKILL_EXTERNAL_DIRS` to
//! comma-separated roots (same as personal-agent `skill_markdown`), e.g. a clone of
//! [NousResearch/hermes-agent/skills](https://github.com/NousResearch/hermes-agent/tree/main/skills).
//! Those skills are upserted first; the company pack’s `skills/` tree **overrides** on matching slug.
//!
//! `reportsTo` in front matter may be folder id (any case), display `name`, or a rough slug from name;
//! we normalize lookups. If `agents/` is missing at the stored root but exists under one child
//! directory (some installers nest one level), we use that child as the pack root.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::json;
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::skill_markdown::{enumerate_skill_md_under_root, external_skill_dir_roots_from_env};

const MAX_CONTEXT_APPEND_BYTES: usize = 512 * 1024;

/// Largest byte length `<= max_bytes` that lands on a UTF-8 char boundary of
/// `s`. `String::truncate` panics when its argument splits a multi-byte
/// character, and this codebase's own pack-matching code explicitly handles
/// accented/French text, so `context_markdown` + an imported `skills_block`
/// crossing `MAX_CONTEXT_APPEND_BYTES` at a non-boundary byte is reachable.
fn char_boundary_at_or_before(s: &str, max_bytes: usize) -> usize {
    let mut end = max_bytes.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[derive(Debug, Deserialize)]
struct AgentFrontmatter {
    name: Option<String>,
    title: Option<String>,
    #[serde(default, alias = "reportsTo", alias = "reports_to")]
    reports_to: Option<String>,
    #[serde(default)]
    skills: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct SkillFrontmatter {
    name: Option<String>,
    description: Option<String>,
}

struct ParsedAgent {
    dir_id: String,
    fm: AgentFrontmatter,
    briefing: String,
}

struct ParsedSkill {
    slug: String,
    name: String,
    description: String,
    body: String,
}

/// Stable key for agent identity lookups (DB `name` = folder id; reportsTo is usually lowercased in packs).
fn agent_key(s: &str) -> String {
    s.trim().to_lowercase()
}

fn hyphen_slug_from_words(name: &str) -> String {
    name.split_whitespace()
        .map(|w| {
            w.trim()
                .trim_matches(|c| c == '-' || c == '_')
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn split_front_matter(raw: &str) -> Result<(String, String)> {
    let s = raw.trim_start();
    if !s.starts_with("---") {
        return Err(anyhow!("missing YAML front matter"));
    }
    let rest = &s[3..];
    let end = rest
        .find("\n---")
        .ok_or_else(|| anyhow!("unclosed front matter"))?;
    let yaml_part = rest[..end].trim();
    let body = rest[end + 4..].trim_start().to_string();
    Ok((yaml_part.to_string(), body))
}

fn parse_agents_md(path: &Path) -> Result<(AgentFrontmatter, String)> {
    let raw = fs::read_to_string(path)?;
    let (yaml, body) = split_front_matter(&raw)?;
    let fm: AgentFrontmatter = serde_yaml::from_str(&yaml).context("agent front matter YAML")?;
    Ok((fm, body))
}

fn parse_skill_md(path: &Path) -> Result<(SkillFrontmatter, String)> {
    let raw = fs::read_to_string(path)?;
    let (yaml, body) = split_front_matter(&raw)?;
    let fm: SkillFrontmatter = serde_yaml::from_str(&yaml).context("skill front matter YAML")?;
    Ok((fm, body))
}

fn strip_paperclip_skills_block(md: &str) -> String {
    let start = "<!-- hsm-paperclip-skills-start -->";
    let end = "<!-- hsm-paperclip-skills-end -->";
    if let (Some(i), Some(j)) = (md.find(start), md.find(end)) {
        if j > i {
            let before = md[..i].trim_end();
            let after = md[j + end.len()..].trim_start();
            if before.is_empty() {
                return after.to_string();
            }
            if after.is_empty() {
                return before.to_string();
            }
            return format!("{before}\n\n{after}");
        }
    }
    md.to_string()
}

/// Use `home_path` if it already contains `agents/`; else if exactly one subdir contains `agents/`, use that.
fn resolve_pack_root(home_path: &Path) -> Result<PathBuf> {
    let direct = home_path.join("agents");
    if direct.is_dir() {
        return Ok(home_path.to_path_buf());
    }

    let mut nested: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(home_path).with_context(|| format!("read {}", home_path.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if entry.path().join("agents").is_dir() {
            nested.push(entry.path());
        }
    }

    match nested.len() {
        0 => Err(anyhow!(
            "no agents/ directory under {} (or under one immediate subfolder)",
            home_path.display()
        )),
        1 => Ok(nested.pop().expect("one element")),
        _ => Err(anyhow!(
            "ambiguous pack layout under {}: multiple subfolders contain agents/. Point hsmii_home at the folder that directly contains agents/.",
            home_path.display()
        )),
    }
}

/// Map normalized `reportsTo` strings -> canonical agent key (lowercase folder id).
fn build_reports_alias_map(parsed: &[ParsedAgent]) -> HashMap<String, String> {
    let mut m: HashMap<String, String> = HashMap::new();
    for p in parsed {
        let canon = agent_key(&p.dir_id);
        m.insert(canon.clone(), canon.clone());
        if let Some(n) =
            p.fm.name
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
        {
            m.entry(agent_key(n)).or_insert_with(|| canon.clone());
            let slug = hyphen_slug_from_words(n);
            if !slug.is_empty() {
                m.entry(slug).or_insert_with(|| canon.clone());
            }
        }
    }
    m
}

/// Reads `hsmii_home`, inserts agents from `agents/*/AGENTS.md`, appends skills index to `context_markdown`.
/// Everything phase A of the import produces: the pack contents parsed from the filesystem and
/// the environment, with no database write yet performed.
pub struct PaperclipImportPlan {
    pack_root: PathBuf,
    external_roots: Vec<PathBuf>,
    parsed: Vec<ParsedAgent>,
    merged_vec: Vec<(ParsedSkill, &'static str)>,
    skills_block: String,
}

/// Phase A of the pack import: read `hsmii_home`, refresh the pack from upstream, and parse every
/// agent and skill off disk. None of it depends on the writes in [`apply_paperclip_import_tx`], so
/// it is deliberately hoisted out of the transaction — the import must not hold the company
/// authority lock across a `python3` upstream fetch or a recursive directory walk.
pub async fn plan_paperclip_import(pool: &PgPool, company_id: Uuid) -> Result<PaperclipImportPlan> {
    let home: Option<String> = sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await?
        .flatten();

    let home = home
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("company has no hsmii_home; install the pack first"))?;

    let home_path = PathBuf::from(home.trim());
    if !home_path.is_dir() {
        return Err(anyhow!(
            "hsmii_home is not a directory: {}",
            home_path.display()
        ));
    }

    // Auto-fetch latest files from upstream before reading the pack (non-fatal).
    if let Some(slug) = home_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
    {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join("update_company_packs.py");
        if script.is_file() {
            tracing::info!(slug = %slug, "auto-fetch: refreshing company pack from upstream");
            match std::process::Command::new("python3")
                .arg(&script)
                .arg("--fetch")
                .arg(&slug)
                .output()
            {
                Ok(out) => {
                    let detail = String::from_utf8_lossy(&out.stderr);
                    let detail = detail.trim();
                    if !detail.is_empty() {
                        tracing::info!(slug = %slug, "auto-fetch: {}", detail);
                    }
                }
                Err(e) => tracing::warn!(slug = %slug, "auto-fetch skipped: {}", e),
            }
        }
    }

    let pack_root = resolve_pack_root(&home_path)?;
    let agents_dir = pack_root.join("agents");

    let mut parsed: Vec<ParsedAgent> = Vec::new();
    for entry in
        fs::read_dir(&agents_dir).with_context(|| format!("read {}", agents_dir.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir_id = entry.file_name().to_string_lossy().to_string();
        if dir_id.starts_with('.') {
            continue;
        }
        let agents_md = entry.path().join("AGENTS.md");
        if !agents_md.is_file() {
            continue;
        }
        let (fm, briefing) =
            parse_agents_md(&agents_md).with_context(|| format!("{}", agents_md.display()))?;
        parsed.push(ParsedAgent {
            dir_id,
            fm,
            briefing,
        });
    }

    if parsed.is_empty() {
        return Err(anyhow!(
            "no agents with AGENTS.md under {}",
            agents_dir.display()
        ));
    }

    let skills_dir = pack_root.join("skills");
    let external_roots = external_skill_dir_roots_from_env();
    let mut merged: HashMap<String, (ParsedSkill, &'static str)> = HashMap::new();

    for root in &external_roots {
        if !root.is_dir() {
            tracing::warn!(
                path = %root.display(),
                "HSM_SKILL_EXTERNAL_DIRS entry missing or not a directory (company skills import)"
            );
            continue;
        }
        let listed = enumerate_skill_md_under_root(root).unwrap_or_else(|e| {
            tracing::warn!(
                path = %root.display(),
                error = %e,
                "enumerate_skill_md_under_root failed"
            );
            Vec::new()
        });
        for (slug, path) in listed {
            match parse_skill_md(&path) {
                Ok((fm, body)) => {
                    let name = fm.name.unwrap_or_else(|| {
                        slug.split('/')
                            .next_back()
                            .unwrap_or(slug.as_str())
                            .to_string()
                    });
                    let desc = fm.description.unwrap_or_default();
                    merged.insert(
                        slug.clone(),
                        (
                            ParsedSkill {
                                slug,
                                name,
                                description: desc,
                                body,
                            },
                            "shared-skills/v1",
                        ),
                    );
                }
                Err(e) => tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "skip SKILL.md for company_skills (shared dir)"
                ),
            }
        }
    }

    if skills_dir.is_dir() {
        let listed = enumerate_skill_md_under_root(&skills_dir).unwrap_or_else(|e| {
            tracing::warn!(
                path = %skills_dir.display(),
                error = %e,
                "enumerate pack skills/ failed"
            );
            Vec::new()
        });
        for (slug, path) in listed {
            match parse_skill_md(&path) {
                Ok((fm, body)) => {
                    let name = fm.name.unwrap_or_else(|| {
                        slug.split('/')
                            .next_back()
                            .unwrap_or(slug.as_str())
                            .to_string()
                    });
                    let desc = fm.description.unwrap_or_default();
                    merged.insert(
                        slug.clone(),
                        (
                            ParsedSkill {
                                slug,
                                name,
                                description: desc,
                                body,
                            },
                            "paperclip/v1",
                        ),
                    );
                }
                Err(e) => tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "skip SKILL.md for company_skills (pack)"
                ),
            }
        }
    }

    let mut merged_vec: Vec<(ParsedSkill, &'static str)> = merged.into_values().collect();
    merged_vec.sort_by(|a, b| a.0.slug.cmp(&b.0.slug));

    let mut skills_block = String::new();
    if !merged_vec.is_empty() {
        let mut lines: Vec<String> = vec![
            String::new(),
            "<!-- hsm-paperclip-skills-start -->".to_string(),
            "## Workspace skills (imported)".to_string(),
            String::new(),
            format!(
                "Pack root: `{}`. Nested `skills/**/SKILL.md` plus optional `HSM_SKILL_EXTERNAL_DIRS` (shared libraries). Pack skills override shared entries when slugs match.",
                pack_root.display()
            ),
            String::new(),
        ];
        if !external_roots.is_empty() {
            lines.push(format!(
                "**Shared libraries** (`HSM_SKILL_EXTERNAL_DIRS`): {}",
                external_roots
                    .iter()
                    .map(|p| format!("`{}`", p.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            lines.push(String::new());
        }
        for (skill, _src) in &merged_vec {
            let one_line: String = skill
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let short: String = one_line.chars().take(240).collect();
            lines.push(format!(
                "- **`{}`** (`skills/{}/`) — {}",
                skill.name, skill.slug, short
            ));
        }
        lines.push("<!-- hsm-paperclip-skills-end -->".to_string());
        skills_block = lines.join("\n");
    }

    Ok(PaperclipImportPlan {
        pack_root,
        external_roots,
        parsed,
        merged_vec,
        skills_block,
    })
}

/// Phase B of the pack import: every database write, in one transaction, so a failed import
/// leaves no half-imported roster behind.
pub async fn apply_paperclip_import_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    plan: &PaperclipImportPlan,
) -> Result<serde_json::Value> {
    let reports_alias = build_reports_alias_map(&plan.parsed);

    let agents_existing: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT name, id FROM company_agents WHERE company_id = $1")
            .bind(company_id)
            .fetch_all(&mut **tx)
            .await?;

    let mut id_map: HashMap<String, Uuid> = HashMap::new();
    for (name, id) in agents_existing {
        id_map.insert(agent_key(&name), id);
    }

    let mut pending: Vec<&ParsedAgent> = plan
        .parsed
        .iter()
        .filter(|p| !id_map.contains_key(&agent_key(&p.dir_id)))
        .collect();
    let skipped_existing = plan.parsed.len() - pending.len();

    let guard = pending.len().saturating_mul(5).max(1);
    let mut iterations = 0usize;
    let mut inserted = 0usize;

    while !pending.is_empty() {
        iterations += 1;
        if iterations > guard {
            return Err(anyhow!(
                "agent import stalled: check reportsTo references form a valid tree"
            ));
        }
        let mut next: Vec<&ParsedAgent> = Vec::new();
        let mut made_progress = false;

        for a in pending {
            let mgr_raw =
                a.fm.reports_to
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s.to_lowercase() != "null");

            let mgr_key = mgr_raw.as_ref().map(|s| {
                let k = agent_key(s);
                reports_alias.get(&k).cloned().unwrap_or(k)
            });

            let ready = match &mgr_key {
                None => true,
                Some(k) => id_map.contains_key(k),
            };
            if !ready {
                next.push(a);
                continue;
            }

            let reports_uuid = mgr_key.as_ref().and_then(|k| id_map.get(k).copied());
            let role =
                a.fm.title
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "paperclip_agent".to_string());
            let title = a.fm.name.clone().or_else(|| Some(a.dir_id.clone()));
            let caps = if a.fm.skills.is_empty() {
                None
            } else {
                Some(a.fm.skills.join(", "))
            };
            let adapter = json!({
                "paperclip": {
                    "agent_dir": format!("agents/{}", a.dir_id),
                    "skills": a.fm.skills,
                }
            });

            let new_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_agents (
                    company_id, name, role, title, capabilities, reports_to,
                    adapter_type, adapter_config, budget_monthly_cents, briefing, sort_order
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8::jsonb,$9,$10,$11)
                RETURNING id"#,
            )
            .bind(company_id)
            .bind(&a.dir_id)
            .bind(&role)
            .bind(&title)
            .bind(&caps)
            .bind(reports_uuid)
            .bind(Some("paperclip/v1"))
            .bind(SqlxJson(adapter))
            .bind(None::<i32>)
            .bind(&a.briefing)
            .bind(inserted as i32)
            .fetch_one(&mut **tx)
            .await
            .with_context(|| format!("insert agent {}", a.dir_id))?;

            id_map.insert(agent_key(&a.dir_id), new_id);
            inserted += 1;
            made_progress = true;
        }

        if !made_progress && !next.is_empty() {
            return Err(anyhow!(
                "cannot resolve manager references (reportsTo) for: {:?}. If those values are not folder ids under agents/, set reportsTo to the agent directory name (see AGENTS.md).",
                next.iter().map(|x| &x.dir_id).collect::<Vec<_>>()
            ));
        }
        pending = next;
    }

    let mut skills_saved = 0usize;
    for (skill, source) in &plan.merged_vec {
        let skill_path = format!("skills/{}/", skill.slug);
        sqlx::query(
            r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               ON CONFLICT (company_id, slug) DO UPDATE SET
                   name        = EXCLUDED.name,
                   description = EXCLUDED.description,
                   body        = EXCLUDED.body,
                   skill_path  = EXCLUDED.skill_path,
                   source      = EXCLUDED.source,
                   updated_at  = now()"#,
        )
        .bind(company_id)
        .bind(&skill.slug)
        .bind(&skill.name)
        .bind(&skill.description)
        .bind(&skill.body)
        .bind(&skill_path)
        .bind(source)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("upsert skill {}", skill.slug))?;
        skills_saved += 1;
    }

    if !plan.skills_block.is_empty() {
        let current: Option<String> =
            sqlx::query_scalar("SELECT context_markdown FROM companies WHERE id = $1")
                .bind(company_id)
                .fetch_one(&mut **tx)
                .await?;
        let base = current.unwrap_or_default();
        let stripped = strip_paperclip_skills_block(&base);
        let mut merged = format!("{}{}", stripped.trim_end(), plan.skills_block);
        if merged.len() > MAX_CONTEXT_APPEND_BYTES {
            let cut = char_boundary_at_or_before(&merged, MAX_CONTEXT_APPEND_BYTES);
            merged.truncate(cut);
            merged.push_str("\n\n_(context truncated to size limit)_\n");
        }
        sqlx::query("UPDATE companies SET context_markdown = $2 WHERE id = $1")
            .bind(company_id)
            .bind(&merged)
            .execute(&mut **tx)
            .await?;
    }

    Ok(json!({
        "agents_inserted": inserted,
        "agents_skipped_existing": skipped_existing,
        "skills_saved": skills_saved,
        "pack_root_resolved": plan.pack_root.display().to_string(),
        "external_skill_dirs": plan.external_roots.iter().map(|p| p.display().to_string()).collect::<Vec<String>>(),
    }))
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, contents).expect("write");
    }

    fn agent_md(name: &str, title: &str, reports_to: Option<&str>) -> String {
        let reports = reports_to
            .map(|r| format!("reportsTo: {r}\n"))
            .unwrap_or_default();
        format!(
            "---\nname: {name}\ntitle: {title}\n{reports}skills:\n  - alpha\n---\n\nBriefing for {name}.\n"
        )
    }

    /// Builds a pack whose roster forms a valid tree. `orphan` adds one agent whose manager does
    /// not exist, which makes the import fail after other agents have already been inserted.
    fn seed_pack(root: &Path, orphan: bool) {
        write_file(
            &root.join("agents/founder/AGENTS.md"),
            &agent_md("Founder", "Chief", None),
        );
        write_file(
            &root.join("agents/engineer/AGENTS.md"),
            &agent_md("Engineer", "Builder", Some("founder")),
        );
        if orphan {
            write_file(
                &root.join("agents/ghost/AGENTS.md"),
                &agent_md("Ghost", "Phantom", Some("nobody-here")),
            );
        }
        write_file(
            &root.join("skills/devops/webhooks/SKILL.md"),
            "---\nname: Webhooks\ndescription: Subscribe to webhooks.\n---\n\nBody.\n",
        );
    }

    async fn company_with_home(pool: &PgPool, home: &Path) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Paperclip Import Co', $2, '{}') RETURNING id"#,
        )
        .bind(format!("paperclip-import-{}", Uuid::new_v4()))
        .bind(home.to_string_lossy().to_string())
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn agent_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM company_agents WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("agent count")
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hsm-paperclip-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn plan_and_apply_import_roster_and_skills(pool: PgPool) {
        let home = scratch("ok");
        seed_pack(&home, false);
        let company_id = company_with_home(&pool, &home).await;

        let plan = plan_paperclip_import(&pool, company_id)
            .await
            .expect("plan pack");
        assert_eq!(plan.parsed.len(), 2);
        assert_eq!(plan.merged_vec.len(), 1);
        assert!(plan.skills_block.contains("devops/webhooks"));

        let mut tx = pool.begin().await.expect("begin");
        let report = apply_paperclip_import_tx(&mut tx, company_id, &plan)
            .await
            .expect("apply import");
        tx.commit().await.expect("commit");

        assert_eq!(report["agents_inserted"], json!(2));
        assert_eq!(report["skills_saved"], json!(1));
        assert_eq!(agent_count(&pool, company_id).await, 2);

        // The manager edge resolves to the founder that was inserted in the same pass.
        let reports_to: Option<Uuid> =
            sqlx::query_scalar("SELECT reports_to FROM company_agents WHERE name = 'engineer'")
                .fetch_one(&pool)
                .await
                .expect("engineer row");
        let founder: Uuid =
            sqlx::query_scalar("SELECT id FROM company_agents WHERE name = 'founder'")
                .fetch_one(&pool)
                .await
                .expect("founder row");
        assert_eq!(reports_to, Some(founder));

        let context: Option<String> =
            sqlx::query_scalar("SELECT context_markdown FROM companies WHERE id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("context");
        assert!(context
            .unwrap_or_default()
            .contains("Workspace skills (imported)"));
        fs::remove_dir_all(&home).ok();
    }

    /// The import used to write each agent on its own connection, so a roster that failed halfway
    /// left the successfully inserted agents behind. Phase B is now one transaction.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_import_leaves_no_partial_roster(pool: PgPool) {
        let home = scratch("orphan");
        seed_pack(&home, true);
        let company_id = company_with_home(&pool, &home).await;

        let plan = plan_paperclip_import(&pool, company_id)
            .await
            .expect("plan pack");
        assert_eq!(plan.parsed.len(), 3);

        let mut tx = pool.begin().await.expect("begin");
        let error = apply_paperclip_import_tx(&mut tx, company_id, &plan)
            .await
            .expect_err("unresolvable manager must fail the import");
        assert!(
            error
                .to_string()
                .contains("cannot resolve manager references"),
            "unexpected error: {error}"
        );
        drop(tx);

        assert_eq!(
            agent_count(&pool, company_id).await,
            0,
            "a failed import must not leave the agents it managed to insert first"
        );
        fs::remove_dir_all(&home).ok();
    }

    /// Regression test: `merged.truncate(MAX_CONTEXT_APPEND_BYTES)` used to
    /// slice at a raw byte offset, which panics when that offset falls
    /// inside a multi-byte character (accented/French text is explicitly
    /// handled elsewhere in this codebase's pack-matching code, so it is
    /// realistic here too).
    #[test]
    fn char_boundary_at_or_before_never_splits_a_multibyte_char() {
        for text in ["中".repeat(400), "🙂".repeat(400), "é".repeat(400)] {
            for budget in [1, 2, 3, 4, 5, text.len() - 1, text.len(), text.len() + 10] {
                let cut = char_boundary_at_or_before(&text, budget);
                assert!(
                    text.is_char_boundary(cut),
                    "cut {cut} for budget {budget} on {text:?} is not a char boundary"
                );
                assert!(cut <= budget.min(text.len()));
            }
        }
    }

    #[test]
    fn char_boundary_at_or_before_keeps_short_strings_whole() {
        assert_eq!(char_boundary_at_or_before("hi", 120), 2);
    }
}
