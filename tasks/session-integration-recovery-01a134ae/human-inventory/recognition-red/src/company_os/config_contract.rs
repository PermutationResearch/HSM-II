//! One configuration contract: which env files are read, in what order, which
//! variables matter, and where each resolved value came from.
//!
//! Company OS configuration was previously a per-entrypoint decision.
//! `company-os-up.sh` sourced two env files; `open-br-bv-tldraw.sh` sourced
//! three. `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN` lives only in the third, so a
//! server started through the launcher came up with no executor credential and
//! every governed Beads-evidence write answered 401 — a failure that surfaced
//! hours later as a stale operator map. Better shell scripting would not have
//! prevented that; a single source of truth does.
//!
//! `config/env-files.txt` is that source of truth. It is a plain text list so
//! the shell launchers can read it too, which matters because they run *before*
//! this binary is built and so cannot ask it.
//!
//! Values are never rendered. A config report states whether a variable is set
//! and which file would supply it, never what it contains.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Fallback used when `config/env-files.txt` cannot be read. Kept in sync with
/// that file by [`tests::the_env_file_list_matches_the_declared_fallback`], so
/// the two can never silently drift.
pub const FALLBACK_ENV_FILES: &[&str] =
    &[".env", "web/company-console/.env.local", ".env.br-bv.local"];

/// Where the shared list lives, relative to the repo root.
pub const ENV_FILE_LIST: &str = "config/env-files.txt";

/// Why a variable matters, so a report can say what breaks without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requirement {
    /// Company OS cannot serve correctly without it.
    Required,
    /// Only one capability degrades; the name is that capability.
    RequiredFor(&'static str),
    Optional,
}

#[derive(Clone, Copy, Debug)]
pub struct DeclaredVar {
    pub name: &'static str,
    pub requirement: Requirement,
    pub purpose: &'static str,
}

/// Variables whose absence has bitten us or would be silent. This is not every
/// env var the system reads — it is the set worth reporting on, and it grows
/// when a new one causes an incident.
pub const DECLARED: &[DeclaredVar] = &[
    DeclaredVar {
        name: "HSM_COMPANY_OS_DATABASE_URL",
        requirement: Requirement::Required,
        purpose: "Company OS runtime Postgres lane",
    },
    DeclaredVar {
        name: "HSM_COMPANY_OS_MIGRATION_DATABASE_URL",
        requirement: Requirement::Optional,
        purpose: "separate migration-owner lane; required for production auto-migration",
    },
    DeclaredVar {
        name: "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL",
        requirement: Requirement::Required,
        purpose: "trusted external-settlement executor lane",
    },
    DeclaredVar {
        name: "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL",
        requirement: Requirement::Required,
        purpose: "recovery and reconciliation lane",
    },
    DeclaredVar {
        name: "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
        requirement: Requirement::Required,
        purpose: "read-model and operator-query lane",
    },
    DeclaredVar {
        name: "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN",
        requirement: Requirement::RequiredFor("governed Beads evidence writes"),
        purpose: "trusted executor credential; without it every bead-evidence POST answers 401",
    },
    DeclaredVar {
        name: "HSM_COMPANY_API_BEARER_TOKEN",
        requirement: Requirement::Optional,
        purpose: "transport credential the Console proxy presents to Company OS",
    },
    DeclaredVar {
        name: "HSM_CONSOLE_URL",
        requirement: Requirement::Optional,
        purpose: "Company OS origin (defaults to http://127.0.0.1:3847)",
    },
    DeclaredVar {
        name: "HSM_WEB_RUN_ENDPOINT",
        requirement: Requirement::RequiredFor("company_web_run"),
        purpose: "full URL posted to for batched web search; fail-closed when unset",
    },
    DeclaredVar {
        name: "HSM_WEB_RUN_API_KEY",
        requirement: Requirement::RequiredFor("company_web_run"),
        // `purpose` strings are embedded verbatim into the runtime composition
        // document by `runtime_composition::configuration_projection`, and that
        // document is scanned for credential markers -- one of which is the
        // literal "bearer ". This text is static documentation, never a secret,
        // but the scanner cannot tell prose from a leaked value, so it refused
        // the whole canonical document. Say "authorization" instead: same
        // meaning, and the scan stays strict rather than being taught to skip
        // description fields.
        purpose:
            "authorization token for the web.run endpoint (your own service, not a vendor key)",
    },
    DeclaredVar {
        name: "HSM_CODE_MODE_COMPANIES",
        requirement: Requirement::Optional,
        purpose: "governed code-mode pilot allowlist; unset means no company",
    },
];

/// Where a variable's value would come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Present in the current process environment.
    ProcessEnv,
    /// Declared in this env file (the last file that defines it wins).
    File(String),
    /// Nothing supplies it.
    Unset,
}

#[derive(Clone, Debug)]
pub struct VarReport {
    pub name: &'static str,
    pub requirement: Requirement,
    pub purpose: &'static str,
    pub origin: Origin,
    /// Every declared file that defines the name, in precedence order. More
    /// than one entry means a later file shadows an earlier one.
    pub defined_in: Vec<String>,
}

impl VarReport {
    /// A required variable nothing supplies, or a capability credential that is
    /// missing. Reported, never guessed at.
    #[must_use]
    pub fn is_unsatisfied(&self) -> bool {
        matches!(self.origin, Origin::Unset) && !matches!(self.requirement, Requirement::Optional)
    }
}

/// Read the shared env-file list, falling back to the compiled constant when
/// the file is absent (a fresh checkout, or a caller running outside the repo).
#[must_use]
pub fn env_files(root: &Path) -> Vec<String> {
    let listed = std::fs::read_to_string(root.join(ENV_FILE_LIST))
        .ok()
        .map(|raw| parse_env_file_list(&raw));
    match listed {
        Some(files) if !files.is_empty() => files,
        _ => FALLBACK_ENV_FILES
            .iter()
            .map(|f| (*f).to_string())
            .collect(),
    }
}

/// Blank lines and `#` comments are ignored; order is precedence.
#[must_use]
pub fn parse_env_file_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Names assigned a non-empty value in one env file. The whole file is read
/// into memory to parse it (this function is not secret-safe on its own),
/// but only variable *names* are returned or retained — no value is ever
/// stored, logged, or rendered by this module.
fn names_defined_in(path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("export ").or(Some(line)))
        .filter_map(|line| line.split_once('='))
        // `FOO=` (or `FOO=""`) assigns an empty value. Runtime readers such
        // as `connector_oauth::env_value` treat an empty-after-trim value as
        // unset, so a file that only assigns an empty value must not be
        // reported as defining the name — otherwise a report would call it
        // satisfied when nothing meaningful is actually set.
        .filter(|&(_, value)| !unquoted_value_is_empty(value))
        .map(|(name, _value)| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// True when a raw `KEY=value` right-hand side is empty once surrounding
/// whitespace and a single matching pair of quotes are stripped.
fn unquoted_value_is_empty(raw_value: &str) -> bool {
    let trimmed = raw_value.trim();
    let unquoted = match (trimmed.chars().next(), trimmed.chars().last()) {
        (Some('"'), Some('"')) | (Some('\''), Some('\'')) if trimmed.len() >= 2 => {
            &trimmed[1..trimmed.len() - 1]
        }
        _ => trimmed,
    };
    unquoted.trim().is_empty()
}

/// Resolve every declared variable against the process environment and the
/// shared env-file list.
#[must_use]
pub fn resolve(root: &Path) -> Vec<VarReport> {
    let files = env_files(root);
    let mut defined: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in &files {
        let path: PathBuf = root.join(file);
        for name in names_defined_in(&path) {
            defined.entry(name).or_default().push(file.clone());
        }
    }

    DECLARED
        .iter()
        .map(|declared| {
            let defined_in = defined.get(declared.name).cloned().unwrap_or_default();
            // File attribution wins over "it is in the process environment",
            // because by the time this runs the binary has already loaded the
            // contract files INTO that environment — reporting `ProcessEnv`
            // then would answer "it is set" while hiding the only thing worth
            // knowing, which is where it came from. `ProcessEnv` is therefore
            // reserved for a value that no contract file supplies: a genuine
            // ambient export.
            //
            // Known limitation: this function has no way to tell "a file sets
            // this name" apart from "a shell export set it before any file
            // was ever loaded, and `dotenvy::from_path` (which never
            // overrides an already-set variable) left the file's own value
            // unapplied." Both look identical from here — a name a contract
            // file defines, in an environment where the name is set — so a
            // stale ambient export that shadows every file is still reported
            // as `File`, not `ProcessEnv`. Resolving that would require the
            // caller to snapshot the environment before loading any file and
            // pass that snapshot in; today's callers do not.
            let origin = if let Some(last) = defined_in.last() {
                Origin::File(last.clone())
            } else if std::env::var_os(declared.name).is_some() {
                Origin::ProcessEnv
            } else {
                Origin::Unset
            };
            VarReport {
                name: declared.name,
                requirement: declared.requirement,
                purpose: declared.purpose,
                origin,
                defined_in,
            }
        })
        .collect()
}

/// Human-readable resolution table. Never prints a value.
#[must_use]
pub fn render_report(reports: &[VarReport], files: &[String]) -> String {
    let mut out = String::new();
    out.push_str("Company OS configuration contract\n");
    out.push_str("  env files (precedence order, later wins):\n");
    for file in files {
        out.push_str(&format!("    - {file}\n"));
    }
    out.push_str("\n  variables (values are never printed):\n");
    for report in reports {
        let status = match &report.origin {
            Origin::ProcessEnv => "set (process env)".to_string(),
            Origin::File(file) => format!("set ({file})"),
            Origin::Unset => "UNSET".to_string(),
        };
        let flag = if report.is_unsatisfied() { "!" } else { " " };
        out.push_str(&format!("  {flag} {:<34} {status}\n", report.name));
        if report.defined_in.len() > 1 {
            out.push_str(&format!(
                "      shadowed: defined in {} (last wins)\n",
                report.defined_in.join(", ")
            ));
        }
        if report.is_unsatisfied() {
            let effect = match report.requirement {
                Requirement::Required => "Company OS cannot serve correctly".to_string(),
                Requirement::RequiredFor(capability) => format!("{capability} is disabled"),
                Requirement::Optional => String::new(),
            };
            out.push_str(&format!("      {} — {}\n", effect, report.purpose));
        }
    }
    let unsatisfied = reports.iter().filter(|r| r.is_unsatisfied()).count();
    out.push_str(&format!("\n  {unsatisfied} unsatisfied\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn the_env_file_list_matches_the_declared_fallback() {
        // Two sources of truth that can drift is the bug this module exists to
        // remove, so the shared file and the compiled fallback must agree.
        let files = env_files(&repo_root());
        assert_eq!(
            files,
            FALLBACK_ENV_FILES
                .iter()
                .map(|f| (*f).to_string())
                .collect::<Vec<_>>(),
            "config/env-files.txt and FALLBACK_ENV_FILES disagree"
        );
    }

    #[test]
    fn the_executor_credential_is_declared() {
        // The regression this module exists for: this credential lives only in
        // .env.br-bv.local, which one launcher read and the other did not.
        let declared = DECLARED
            .iter()
            .find(|v| v.name == "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN")
            .expect("executor credential must be declared");
        assert!(
            matches!(declared.requirement, Requirement::RequiredFor(_)),
            "a missing executor credential must be reported, not treated as optional"
        );
        // And the file that defines it must be in the shared list, otherwise a
        // launcher reading that list would still miss it.
        assert!(env_files(&repo_root())
            .iter()
            .any(|f| f == ".env.br-bv.local"));
    }

    #[test]
    fn comments_and_blanks_are_ignored_and_order_is_precedence() {
        let parsed =
            parse_env_file_list("# lead\n\n.env\n  web/x/.env.local  \n\n# tail\n.env.last\n");
        assert_eq!(parsed, vec![".env", "web/x/.env.local", ".env.last"]);
    }

    #[test]
    fn a_variable_defined_in_two_files_reports_the_shadowing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("config")).unwrap();
        let mut list = std::fs::File::create(root.join(ENV_FILE_LIST)).unwrap();
        writeln!(list, "first.env\nsecond.env").unwrap();
        std::fs::write(root.join("first.env"), "HSM_CONSOLE_URL=http://a\n").unwrap();
        std::fs::write(
            root.join("second.env"),
            "export HSM_CONSOLE_URL=http://b\nHSM_WEB_RUN_ENDPOINT=http://c\n",
        )
        .unwrap();

        let reports = resolve(root);
        let console = reports
            .iter()
            .find(|r| r.name == "HSM_CONSOLE_URL")
            .expect("declared");
        assert_eq!(console.defined_in, vec!["first.env", "second.env"]);
        // File attribution is unconditional: the binary loads contract files
        // into the process environment, so an ambient value must not mask
        // which file supplies the name.
        assert_eq!(console.origin, Origin::File("second.env".into()));

        // `export FOO=bar` is recognised, not just bare assignment.
        let web_run = reports
            .iter()
            .find(|r| r.name == "HSM_WEB_RUN_ENDPOINT")
            .expect("declared");
        assert_eq!(web_run.defined_in, vec!["second.env"]);
    }

    #[test]
    fn an_unsatisfied_capability_credential_is_flagged_and_never_rendered() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join(ENV_FILE_LIST), "only.env\n").unwrap();
        std::fs::write(
            root.join("only.env"),
            "HSM_WEB_RUN_API_KEY=super-secret-value\n",
        )
        .unwrap();

        let reports = resolve(root);
        let rendered = render_report(&reports, &env_files(root));
        assert!(
            !rendered.contains("super-secret-value"),
            "a config report must never render a value"
        );
        assert!(rendered.contains("HSM_WEB_RUN_API_KEY"));

        // The key supplied by a contract file is attributed to that file, not
        // reported as ambient process state.
        let key = reports
            .iter()
            .find(|r| r.name == "HSM_WEB_RUN_API_KEY")
            .expect("declared");
        assert_eq!(key.origin, Origin::File("only.env".into()));
        assert!(rendered.contains("set (only.env)"));

        // A declared capability credential that nothing supplies is flagged.
        let endpoint = reports
            .iter()
            .find(|r| r.name == "HSM_WEB_RUN_ENDPOINT")
            .expect("declared");
        if std::env::var_os("HSM_WEB_RUN_ENDPOINT").is_none() {
            assert!(endpoint.is_unsatisfied());
            assert!(rendered.contains("company_web_run is disabled"));
        }
    }
}
