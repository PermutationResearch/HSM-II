//! Worker kill switches (bead `hsm-typed-worker-external-lane-5dq`).
//!
//! An operator's emergency brake on the external coding-worker lane. Any of
//! five scopes can disable a run before it starts — global, one company, one
//! adapter/backend, one worker version, or one specific run id. The check is
//! **fail-closed**: a killed scope refuses the run rather than degrading it, and
//! the decision names the scope so the refusal receipt says WHY.
//!
//! The switches are loaded from the process environment
//! ([`WorkerKillSwitches::from_env`]) so an operator flips them WITHOUT a
//! deploy — the same posture as the sandbox and egress opt-outs. Construction
//! from explicit sets ([`WorkerKillSwitches::builder`]) keeps the policy
//! deterministic under test.
//!
//! This is a pure policy type: it holds no pool and performs no I/O. The wiring
//! layer evaluates it immediately before minting or using run authority and
//! turns a [`KillDecision::Killed`] into a refused-run receipt.

use std::collections::BTreeSet;

use uuid::Uuid;

/// Which scope tripped the kill switch. Ordered most-general to most-specific;
/// evaluation reports the FIRST match in this order, so "the whole lane is off"
/// is reported ahead of "this one run is off".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KillScope {
    Global,
    Company(Uuid),
    Adapter(String),
    Version(String),
    Run(Uuid),
}

impl KillScope {
    /// Stable wire name for receipts/logs.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Company(_) => "company",
            Self::Adapter(_) => "adapter",
            Self::Version(_) => "version",
            Self::Run(_) => "run",
        }
    }
}

/// Outcome of a kill-switch check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KillDecision {
    /// No scope matched — the run may proceed.
    Allowed,
    /// A scope is disabled; the run must be refused.
    Killed { scope: KillScope },
}

impl KillDecision {
    #[must_use]
    pub fn is_killed(&self) -> bool {
        matches!(self, Self::Killed { .. })
    }
}

/// The identity of a run being checked.
#[derive(Clone, Copy, Debug)]
pub struct WorkerRunIdentity<'a> {
    pub company_id: Uuid,
    /// Adapter/backend name (e.g. "coding_worker", "rlm_repl").
    pub adapter: &'a str,
    /// Worker build/version string, if known.
    pub version: Option<&'a str>,
    pub run_id: Uuid,
}

/// The operator-controlled brake set.
#[derive(Clone, Debug, Default)]
pub struct WorkerKillSwitches {
    global: bool,
    companies: BTreeSet<Uuid>,
    adapters: BTreeSet<String>,
    versions: BTreeSet<String>,
    runs: BTreeSet<Uuid>,
}

impl WorkerKillSwitches {
    #[must_use]
    pub fn builder() -> WorkerKillSwitchBuilder {
        WorkerKillSwitchBuilder::default()
    }

    /// Loads switches from the environment:
    /// - `HSM_WORKER_KILL_GLOBAL=1` — disable the entire lane;
    /// - `HSM_WORKER_KILL_COMPANIES` / `_ADAPTERS` / `_VERSIONS` / `_RUNS` —
    ///   comma-separated lists. Company/run entries that are not valid UUIDs
    ///   are ignored (a malformed brake must not silently widen coverage, but
    ///   it also must not crash the lane).
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_getter(|key| std::env::var(key).ok())
    }

    /// Parses switches from an arbitrary key→value lookup. `from_env` delegates
    /// here; tests use a fake map so they never touch — or race on — process
    /// env (the codebase's known `set_var`/`getenv` concurrency hazard).
    #[must_use]
    pub fn from_getter(get: impl Fn(&str) -> Option<String>) -> Self {
        let list = |key: &str| -> Vec<String> {
            get(key)
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let uuids = |key: &str| -> BTreeSet<Uuid> {
            list(key)
                .into_iter()
                .filter_map(|s| Uuid::parse_str(&s).ok())
                .collect()
        };
        Self {
            global: matches!(
                get("HSM_WORKER_KILL_GLOBAL").unwrap_or_default().trim(),
                "1" | "true" | "yes" | "on"
            ),
            companies: uuids("HSM_WORKER_KILL_COMPANIES"),
            adapters: list("HSM_WORKER_KILL_ADAPTERS").into_iter().collect(),
            versions: list("HSM_WORKER_KILL_VERSIONS").into_iter().collect(),
            runs: uuids("HSM_WORKER_KILL_RUNS"),
        }
    }

    /// Evaluates a run against the switches, reporting the most-general matching
    /// scope.
    #[must_use]
    pub fn evaluate(&self, run: WorkerRunIdentity<'_>) -> KillDecision {
        if self.global {
            return KillDecision::Killed {
                scope: KillScope::Global,
            };
        }
        if self.companies.contains(&run.company_id) {
            return KillDecision::Killed {
                scope: KillScope::Company(run.company_id),
            };
        }
        if self.adapters.contains(run.adapter) {
            return KillDecision::Killed {
                scope: KillScope::Adapter(run.adapter.to_owned()),
            };
        }
        if let Some(version) = run.version {
            if self.versions.contains(version) {
                return KillDecision::Killed {
                    scope: KillScope::Version(version.to_owned()),
                };
            }
        }
        if self.runs.contains(&run.run_id) {
            return KillDecision::Killed {
                scope: KillScope::Run(run.run_id),
            };
        }
        KillDecision::Allowed
    }

    /// Whether any switch is set. A wiring layer can skip the per-run check when
    /// nothing is armed.
    #[must_use]
    pub fn any_armed(&self) -> bool {
        self.global
            || !self.companies.is_empty()
            || !self.adapters.is_empty()
            || !self.versions.is_empty()
            || !self.runs.is_empty()
    }
}

/// Deterministic builder, for wiring and tests.
#[derive(Debug, Default)]
pub struct WorkerKillSwitchBuilder {
    inner: WorkerKillSwitches,
}

impl WorkerKillSwitchBuilder {
    #[must_use]
    pub fn global(mut self, on: bool) -> Self {
        self.inner.global = on;
        self
    }

    #[must_use]
    pub fn company(mut self, company_id: Uuid) -> Self {
        self.inner.companies.insert(company_id);
        self
    }

    #[must_use]
    pub fn adapter(mut self, adapter: impl Into<String>) -> Self {
        self.inner.adapters.insert(adapter.into());
        self
    }

    #[must_use]
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.inner.versions.insert(version.into());
        self
    }

    #[must_use]
    pub fn run(mut self, run_id: Uuid) -> Self {
        self.inner.runs.insert(run_id);
        self
    }

    #[must_use]
    pub fn build(self) -> WorkerKillSwitches {
        self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<'a>(
        company: Uuid,
        adapter: &'a str,
        version: Option<&'a str>,
        run: Uuid,
    ) -> WorkerRunIdentity<'a> {
        WorkerRunIdentity {
            company_id: company,
            adapter,
            version,
            run_id: run,
        }
    }

    #[test]
    fn nothing_armed_allows_everything() {
        let switches = WorkerKillSwitches::default();
        assert!(!switches.any_armed());
        assert_eq!(
            switches.evaluate(run(
                Uuid::from_u128(1),
                "coding_worker",
                Some("v1"),
                Uuid::from_u128(2)
            )),
            KillDecision::Allowed
        );
    }

    #[test]
    fn each_scope_kills_a_matching_run() {
        let company = Uuid::from_u128(10);
        let run_id = Uuid::from_u128(20);

        let by_company = WorkerKillSwitches::builder().company(company).build();
        assert_eq!(
            by_company.evaluate(run(company, "coding_worker", None, run_id)),
            KillDecision::Killed {
                scope: KillScope::Company(company)
            }
        );
        // A different company is unaffected.
        assert_eq!(
            by_company.evaluate(run(Uuid::from_u128(11), "coding_worker", None, run_id)),
            KillDecision::Allowed
        );

        let by_adapter = WorkerKillSwitches::builder()
            .adapter("coding_worker")
            .build();
        assert!(
            by_adapter
                .evaluate(run(company, "coding_worker", None, run_id))
                .is_killed()
        );
        assert!(
            !by_adapter
                .evaluate(run(company, "rlm_repl", None, run_id))
                .is_killed()
        );

        let by_version = WorkerKillSwitches::builder().version("bad-build").build();
        assert!(
            by_version
                .evaluate(run(company, "coding_worker", Some("bad-build"), run_id))
                .is_killed()
        );
        // A run with no known version cannot match a version switch.
        assert!(
            !by_version
                .evaluate(run(company, "coding_worker", None, run_id))
                .is_killed()
        );

        let by_run = WorkerKillSwitches::builder().run(run_id).build();
        assert!(
            by_run
                .evaluate(run(company, "coding_worker", None, run_id))
                .is_killed()
        );
    }

    #[test]
    fn global_reports_ahead_of_more_specific_scopes() {
        let company = Uuid::from_u128(10);
        let run_id = Uuid::from_u128(20);
        // Both global and run are armed; the most-general scope is reported.
        let switches = WorkerKillSwitches::builder()
            .global(true)
            .run(run_id)
            .build();
        assert_eq!(
            switches.evaluate(run(company, "coding_worker", None, run_id)),
            KillDecision::Killed {
                scope: KillScope::Global
            }
        );
    }

    #[test]
    fn company_reports_ahead_of_adapter_and_run() {
        let company = Uuid::from_u128(10);
        let run_id = Uuid::from_u128(20);
        let switches = WorkerKillSwitches::builder()
            .company(company)
            .adapter("coding_worker")
            .run(run_id)
            .build();
        assert_eq!(
            switches.evaluate(run(company, "coding_worker", None, run_id)),
            KillDecision::Killed {
                scope: KillScope::Company(company)
            }
        );
    }

    #[test]
    fn env_loading_parses_lists_and_ignores_malformed_uuids() {
        // No process-env mutation: a fake lookup keeps this deterministic and
        // free of the set_var/getenv concurrency hazard the codebase has hit.
        let company = Uuid::from_u128(42);
        let vars: std::collections::HashMap<&str, String> = [
            ("HSM_WORKER_KILL_GLOBAL", "0".to_owned()),
            (
                "HSM_WORKER_KILL_COMPANIES",
                format!("{company}, not-a-uuid"),
            ),
            ("HSM_WORKER_KILL_ADAPTERS", "coding_worker, ".to_owned()),
            ("HSM_WORKER_KILL_VERSIONS", String::new()),
            ("HSM_WORKER_KILL_RUNS", "also-not-a-uuid".to_owned()),
        ]
        .into_iter()
        .collect();
        let switches = WorkerKillSwitches::from_getter(|key| vars.get(key).cloned());

        assert!(switches.any_armed());
        assert!(
            switches
                .evaluate(run(company, "other", None, Uuid::from_u128(1)))
                .is_killed()
        );
        assert!(
            switches
                .evaluate(run(
                    Uuid::from_u128(99),
                    "coding_worker",
                    None,
                    Uuid::from_u128(1)
                ))
                .is_killed()
        );
        // The malformed run uuid was dropped, not treated as a wildcard.
        assert!(
            !switches
                .evaluate(run(Uuid::from_u128(99), "other", None, Uuid::from_u128(1)))
                .is_killed()
        );
    }

    #[test]
    fn global_flag_truthy_values_parse() {
        for on in ["1", "true", "yes", "on"] {
            let s = WorkerKillSwitches::from_getter(|k| {
                (k == "HSM_WORKER_KILL_GLOBAL").then(|| on.to_owned())
            });
            assert!(s.any_armed(), "{on} should arm global");
        }
        let off = WorkerKillSwitches::from_getter(|k| {
            (k == "HSM_WORKER_KILL_GLOBAL").then(|| "0".to_owned())
        });
        assert!(!off.any_armed());
    }
}
