use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LockedMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub manifest_path: PathBuf,
    pub policy_path: Option<PathBuf>,
    pub profile: String,
    pub locked: LockedMode,
    pub dry_run: bool,
    pub fail_fast: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Policy {
    pub version: u32,
    pub profiles: BTreeMap<String, Profile>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Profile {
    pub description: String,
    pub rules: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RuleDefinition {
    pub id: &'static str,
    pub title: &'static str,
    pub rationale: &'static str,
    pub gate: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl CommandSpec {
    #[must_use]
    pub fn rendered(&self) -> String {
        let environment = self
            .env
            .iter()
            .map(|(key, value)| format!("{key}={}", shell_quote(value)))
            .collect::<Vec<_>>();
        let command = std::iter::once(shell_quote(&self.program))
            .chain(self.args.iter().map(|argument| shell_quote(argument)))
            .collect::<Vec<_>>()
            .join(" ");
        if environment.is_empty() {
            command
        } else {
            format!("{} {command}", environment.join(" "))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    Failed,
    NotRun,
    Skipped,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckResult {
    pub id: String,
    pub gate: bool,
    pub status: CheckStatus,
    pub command: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    pub passed: usize,
    pub failed: usize,
    pub not_run: usize,
    pub skipped: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunReport {
    pub schema_version: u32,
    pub tool_version: &'static str,
    pub policy_version: u32,
    pub policy_source: String,
    pub profile: String,
    pub profile_description: String,
    pub manifest_path: String,
    pub dry_run: bool,
    pub checks: Vec<CheckResult>,
    pub summary: Summary,
    pub gate_passed: bool,
}

#[derive(Clone, Debug)]
pub struct Execution {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub trait Executor {
    fn execute(&self, command: &CommandSpec, working_directory: &Path) -> io::Result<Execution>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemExecutor;

impl Executor for SystemExecutor {
    fn execute(&self, command: &CommandSpec, working_directory: &Path) -> io::Result<Execution> {
        let mut process = Command::new(&command.program);
        process
            .args(&command.args)
            .envs(&command.env)
            .current_dir(working_directory);
        let output = process.output()?;
        Ok(Execution {
            exit_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

#[derive(Debug)]
pub enum Error {
    ReadPolicy { path: PathBuf, source: io::Error },
    ParsePolicy(toml::de::Error),
    UnsupportedPolicyVersion(u32),
    MissingProfile(String),
    UnknownRule { profile: String, rule: String },
    CurrentDirectory(io::Error),
    MissingManifest(PathBuf),
    ManifestHasNoParent(PathBuf),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadPolicy { path, source } => {
                write!(
                    formatter,
                    "could not read policy {}: {source}",
                    path.display()
                )
            }
            Self::ParsePolicy(source) => write!(formatter, "could not parse policy: {source}"),
            Self::UnsupportedPolicyVersion(version) => {
                write!(formatter, "unsupported policy version {version}")
            }
            Self::MissingProfile(profile) => write!(formatter, "unknown profile {profile:?}"),
            Self::UnknownRule { profile, rule } => {
                write!(
                    formatter,
                    "profile {profile:?} references unknown rule {rule:?}"
                )
            }
            Self::CurrentDirectory(source) => {
                write!(
                    formatter,
                    "could not resolve the current directory: {source}"
                )
            }
            Self::MissingManifest(path) => {
                write!(
                    formatter,
                    "Cargo manifest does not exist: {}",
                    path.display()
                )
            }
            Self::ManifestHasNoParent(path) => {
                write!(
                    formatter,
                    "Cargo manifest has no parent: {}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for Error {}

#[must_use]
pub fn rule_definitions() -> Vec<RuleDefinition> {
    vec![
        RuleDefinition {
            id: "format",
            title: "Canonical formatting",
            rationale: "Reject changes rustfmt would rewrite.",
            gate: true,
        },
        RuleDefinition {
            id: "check",
            title: "Compiler evidence",
            rationale: "Type-check the declared workspace and targets.",
            gate: true,
        },
        RuleDefinition {
            id: "clippy",
            title: "Repository Clippy policy",
            rationale: "Run configured Clippy lints without adding a universal taste profile.",
            gate: true,
        },
        RuleDefinition {
            id: "clippy-strict",
            title: "Repository warnings-as-errors Clippy gate",
            rationale: "Deny findings from the repository's configured Clippy policy without imposing universal named lints.",
            gate: true,
        },
        RuleDefinition {
            id: "build",
            title: "Code generation evidence",
            rationale: "Compile final artifacts because cargo check omits final code generation.",
            gate: true,
        },
        RuleDefinition {
            id: "test",
            title: "Behavioral tests",
            rationale: "Run workspace library, binary, integration, example, and bench targets.",
            gate: true,
        },
        RuleDefinition {
            id: "doctest",
            title: "Documentation tests",
            rationale: "Run doctests separately because --all-targets excludes them.",
            gate: true,
        },
        RuleDefinition {
            id: "rustdoc",
            title: "Documentation integrity",
            rationale: "Reject rustdoc warnings such as broken intra-doc links.",
            gate: true,
        },
    ]
}

pub fn load_policy(path: &Path) -> Result<Policy, Error> {
    let source = fs::read_to_string(path).map_err(|source| Error::ReadPolicy {
        path: path.to_path_buf(),
        source,
    })?;
    parse_policy(&source)
}

pub fn load_default_policy() -> Result<Policy, Error> {
    parse_policy(include_str!("../policy.toml"))
}

fn parse_policy(source: &str) -> Result<Policy, Error> {
    let policy: Policy = toml::from_str(source).map_err(Error::ParsePolicy)?;
    if policy.version != SCHEMA_VERSION {
        return Err(Error::UnsupportedPolicyVersion(policy.version));
    }
    validate_policy(&policy)?;
    Ok(policy)
}

pub fn validate_policy(policy: &Policy) -> Result<(), Error> {
    let known_rules = rule_definitions()
        .into_iter()
        .map(|rule| rule.id)
        .collect::<BTreeSet<_>>();
    for (profile_name, profile) in &policy.profiles {
        for rule in &profile.rules {
            if !known_rules.contains(rule.as_str()) {
                return Err(Error::UnknownRule {
                    profile: profile_name.clone(),
                    rule: rule.clone(),
                });
            }
        }
    }
    Ok(())
}

pub fn run(options: &RunOptions, executor: &impl Executor) -> Result<RunReport, Error> {
    let manifest_path = normalize_manifest_path(&options.manifest_path)?;
    if !manifest_path.is_file() {
        return Err(Error::MissingManifest(manifest_path));
    }
    let working_directory = manifest_path
        .parent()
        .ok_or_else(|| Error::ManifestHasNoParent(manifest_path.clone()))?;
    let (policy, policy_source) = if let Some(path) = &options.policy_path {
        (load_policy(path)?, path.display().to_string())
    } else {
        (load_default_policy()?, "embedded:policy.toml".to_owned())
    };
    let profile = policy
        .profiles
        .get(&options.profile)
        .ok_or_else(|| Error::MissingProfile(options.profile.clone()))?;
    let locked = should_use_locked(options.locked, working_directory);
    let definitions = rule_definitions()
        .into_iter()
        .map(|rule| (rule.id, rule))
        .collect::<BTreeMap<_, _>>();
    let mut checks = Vec::with_capacity(profile.rules.len());
    let mut prior_gate_failed = false;

    for rule_id in &profile.rules {
        let definition = definitions
            .get(rule_id.as_str())
            .expect("policy validation guarantees known rules");
        let command = command_for_rule(rule_id, &manifest_path, locked);
        let result = execute_rule(
            executor,
            working_directory,
            rule_id,
            definition.gate,
            &command,
            options.dry_run,
            prior_gate_failed && options.fail_fast,
        );

        if result.gate && result.status == CheckStatus::Failed {
            prior_gate_failed = true;
        }
        checks.push(result);
    }

    let summary = summarize(&checks);
    let gate_passed = checks
        .iter()
        .filter(|check| check.gate)
        .all(|check| check.status == CheckStatus::Passed);

    Ok(RunReport {
        schema_version: SCHEMA_VERSION,
        tool_version: env!("CARGO_PKG_VERSION"),
        policy_version: policy.version,
        policy_source,
        profile: options.profile.clone(),
        profile_description: profile.description.clone(),
        manifest_path: manifest_path.display().to_string(),
        dry_run: options.dry_run,
        checks,
        summary,
        gate_passed,
    })
}

#[must_use]
pub fn format_human(report: &RunReport) -> String {
    let mut output = format!(
        "anti-rust-slop {} profile={} manifest={}\n{}\n",
        report.tool_version, report.profile, report.manifest_path, report.profile_description
    );
    for check in &report.checks {
        let label = match check.status {
            CheckStatus::Passed => "PASS",
            CheckStatus::Failed => "FAIL",
            CheckStatus::NotRun => "PLAN",
            CheckStatus::Skipped => "SKIP",
        };
        writeln!(&mut output, "[{label}] {}: {}", check.id, check.command)
            .expect("writing to a String cannot fail");
        let contains_warning =
            check.stdout.contains("warning:") || check.stderr.contains("warning:");
        if check.status != CheckStatus::Passed || contains_warning {
            if !check.stdout.is_empty() {
                output.push_str("  stdout:\n");
                push_indented(&mut output, &check.stdout);
            }
            if !check.stderr.is_empty() {
                output.push_str("  stderr:\n");
                push_indented(&mut output, &check.stderr);
            }
        }
    }
    let outcome = if report.dry_run {
        "plan"
    } else if report.gate_passed {
        "pass"
    } else {
        "fail"
    };
    writeln!(
        &mut output,
        "result={} passed={} failed={} not_run={} skipped={}",
        outcome,
        report.summary.passed,
        report.summary.failed,
        report.summary.not_run,
        report.summary.skipped
    )
    .expect("writing to a String cannot fail");
    output
}

fn execute_rule(
    executor: &impl Executor,
    working_directory: &Path,
    rule_id: &str,
    gate: bool,
    command: &CommandSpec,
    dry_run: bool,
    skip: bool,
) -> CheckResult {
    let rendered = command.rendered();
    if dry_run {
        return CheckResult {
            id: rule_id.to_owned(),
            gate,
            status: CheckStatus::NotRun,
            command: rendered,
            exit_code: None,
            stdout: String::new(),
            stderr: "dry run: command was not executed".to_owned(),
        };
    }
    if skip {
        return CheckResult {
            id: rule_id.to_owned(),
            gate,
            status: CheckStatus::Skipped,
            command: rendered,
            exit_code: None,
            stdout: String::new(),
            stderr: "skipped after an earlier gate failure".to_owned(),
        };
    }
    match executor.execute(command, working_directory) {
        Ok(execution) => CheckResult {
            id: rule_id.to_owned(),
            gate,
            status: if execution.exit_code == Some(0) {
                CheckStatus::Passed
            } else {
                CheckStatus::Failed
            },
            command: rendered,
            exit_code: execution.exit_code,
            stdout: execution.stdout,
            stderr: execution.stderr,
        },
        Err(error) => CheckResult {
            id: rule_id.to_owned(),
            gate,
            status: CheckStatus::Failed,
            command: rendered,
            exit_code: None,
            stdout: String::new(),
            stderr: format!("could not execute command: {error}"),
        },
    }
}

fn normalize_manifest_path(path: &Path) -> Result<PathBuf, Error> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map_err(Error::CurrentDirectory)?
            .join(path)
    };
    if absolute.is_dir() {
        Ok(absolute.join("Cargo.toml"))
    } else {
        Ok(absolute)
    }
}

fn should_use_locked(mode: LockedMode, working_directory: &Path) -> bool {
    match mode {
        LockedMode::Auto => working_directory.join("Cargo.lock").is_file(),
        LockedMode::Always => true,
        LockedMode::Never => false,
    }
}

fn command_for_rule(rule: &str, manifest_path: &Path, locked: bool) -> CommandSpec {
    let manifest = manifest_path.display().to_string();
    let mut environment = BTreeMap::new();
    let mut args = match rule {
        "format" => vec![
            "fmt".to_owned(),
            "--manifest-path".to_owned(),
            manifest,
            "--all".to_owned(),
            "--".to_owned(),
            "--check".to_owned(),
        ],
        "check" => cargo_workspace_args("check", manifest),
        "clippy" => cargo_workspace_args("clippy", manifest),
        "clippy-strict" => {
            let mut values = cargo_workspace_args("clippy", manifest);
            values.extend(["--".to_owned(), "-D".to_owned(), "warnings".to_owned()]);
            values
        }
        "build" => cargo_workspace_args("build", manifest),
        "test" => cargo_workspace_args("test", manifest),
        "doctest" => vec![
            "test".to_owned(),
            "--manifest-path".to_owned(),
            manifest,
            "--workspace".to_owned(),
            "--doc".to_owned(),
        ],
        "rustdoc" => {
            let inherited = env::var("RUSTDOCFLAGS").unwrap_or_default();
            let flags = if inherited.trim().is_empty() {
                "-D warnings".to_owned()
            } else {
                format!("{inherited} -D warnings")
            };
            environment.insert("RUSTDOCFLAGS".to_owned(), flags);
            vec![
                "doc".to_owned(),
                "--manifest-path".to_owned(),
                manifest,
                "--workspace".to_owned(),
                "--no-deps".to_owned(),
            ]
        }
        _ => unreachable!("validated rule identifiers are exhaustive"),
    };
    if locked && rule != "format" {
        let cargo_argument_end = args
            .iter()
            .position(|argument| argument == "--")
            .unwrap_or(args.len());
        args.insert(cargo_argument_end, "--locked".to_owned());
    }
    CommandSpec {
        program: "cargo".to_owned(),
        args,
        env: environment,
    }
}

fn cargo_workspace_args(command: &str, manifest: String) -> Vec<String> {
    vec![
        command.to_owned(),
        "--manifest-path".to_owned(),
        manifest,
        "--workspace".to_owned(),
        "--all-targets".to_owned(),
    ]
}

fn summarize(checks: &[CheckResult]) -> Summary {
    let mut summary = Summary::default();
    for check in checks {
        match check.status {
            CheckStatus::Passed => summary.passed += 1,
            CheckStatus::Failed => summary.failed += 1,
            CheckStatus::NotRun => summary.not_run += 1,
            CheckStatus::Skipped => summary.skipped += 1,
        }
    }
    summary
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_./:=@".contains(character))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn push_indented(output: &mut String, value: &str) {
    for line in value.lines() {
        output.push_str("    ");
        output.push_str(line);
        output.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeExecutor {
        results: RefCell<Vec<io::Result<Execution>>>,
        commands: RefCell<Vec<String>>,
    }

    impl FakeExecutor {
        fn new(results: Vec<io::Result<Execution>>) -> Self {
            Self {
                results: RefCell::new(results.into_iter().rev().collect()),
                commands: RefCell::new(Vec::new()),
            }
        }
    }

    impl Executor for FakeExecutor {
        fn execute(
            &self,
            command: &CommandSpec,
            _working_directory: &Path,
        ) -> io::Result<Execution> {
            self.commands.borrow_mut().push(command.rendered());
            self.results
                .borrow_mut()
                .pop()
                .expect("test provided enough results")
        }
    }

    fn temporary_project(policy: &str) -> (PathBuf, PathBuf) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after Unix epoch")
            .as_nanos();
        let root = env::temp_dir().join(format!("anti-rust-slop-test-{nonce}"));
        fs::create_dir_all(&root).expect("create temporary project");
        let manifest = root.join("Cargo.toml");
        let policy_path = root.join("policy.toml");
        fs::write(&manifest, "[package]\nname='fixture'\nversion='0.1.0'\n")
            .expect("write manifest");
        fs::write(&policy_path, policy).expect("write policy");
        (manifest, policy_path)
    }

    fn options(manifest_path: PathBuf, policy_path: PathBuf) -> RunOptions {
        RunOptions {
            manifest_path,
            policy_path: Some(policy_path),
            profile: "test".to_owned(),
            locked: LockedMode::Never,
            dry_run: false,
            fail_fast: false,
        }
    }

    #[test]
    fn dry_run_preserves_not_run_status() {
        let (manifest, policy) = temporary_project(
            "version=1\n[profiles.test]\ndescription='test'\nrules=['format','check']\n",
        );
        let mut run_options = options(manifest, policy);
        run_options.dry_run = true;
        let executor = FakeExecutor::new(Vec::new());

        let report = run(&run_options, &executor).expect("dry run succeeds");

        assert!(!report.gate_passed);
        assert_eq!(report.summary.not_run, 2);
        assert!(executor.commands.borrow().is_empty());
    }

    #[test]
    fn failure_is_not_laundered_and_following_check_runs() {
        let (manifest, policy) = temporary_project(
            "version=1\n[profiles.test]\ndescription='test'\nrules=['check','test']\n",
        );
        let executor = FakeExecutor::new(vec![
            Ok(Execution {
                exit_code: Some(7),
                stdout: "partial output".to_owned(),
                stderr: "compiler failure".to_owned(),
            }),
            Ok(Execution {
                exit_code: Some(0),
                stdout: "tests passed".to_owned(),
                stderr: String::new(),
            }),
        ]);

        let report = run(&options(manifest, policy), &executor).expect("runner returns evidence");

        assert!(!report.gate_passed);
        assert_eq!(report.checks[0].status, CheckStatus::Failed);
        assert_eq!(report.checks[0].exit_code, Some(7));
        assert_eq!(report.checks[0].stderr, "compiler failure");
        assert_eq!(report.checks[1].status, CheckStatus::Passed);
    }

    #[test]
    fn fail_fast_marks_remaining_checks_skipped() {
        let (manifest, policy) = temporary_project(
            "version=1\n[profiles.test]\ndescription='test'\nrules=['check','test']\n",
        );
        let mut run_options = options(manifest, policy);
        run_options.fail_fast = true;
        let executor = FakeExecutor::new(vec![Ok(Execution {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "failed".to_owned(),
        })]);

        let report = run(&run_options, &executor).expect("runner returns evidence");

        assert_eq!(report.checks[0].status, CheckStatus::Failed);
        assert_eq!(report.checks[1].status, CheckStatus::Skipped);
        assert_eq!(report.summary.skipped, 1);
    }

    #[test]
    fn unknown_rules_fail_before_execution() {
        let (manifest, policy) = temporary_project(
            "version=1\n[profiles.test]\ndescription='test'\nrules=['imaginary']\n",
        );
        let error = run(&options(manifest, policy), &FakeExecutor::new(Vec::new()))
            .expect_err("unknown rule must fail");

        assert!(matches!(error, Error::UnknownRule { .. }));
    }

    #[test]
    fn command_rendering_quotes_unsafe_shell_characters() {
        let command = CommandSpec {
            program: "cargo".to_owned(),
            args: vec!["check".to_owned(), "path with spaces/Cargo.toml".to_owned()],
            env: BTreeMap::from([("RUSTFLAGS".to_owned(), "-D warnings".to_owned())]),
        };

        assert_eq!(
            command.rendered(),
            "RUSTFLAGS='-D warnings' cargo check 'path with spaces/Cargo.toml'"
        );
    }

    #[test]
    fn locked_precedes_strict_clippy_rustc_arguments() {
        let command = command_for_rule("clippy-strict", Path::new("Cargo.toml"), true);
        let locked = command
            .args
            .iter()
            .position(|argument| argument == "--locked")
            .expect("locked argument");
        let rustc_separator = command
            .args
            .iter()
            .position(|argument| argument == "--")
            .expect("rustc separator");

        assert!(locked < rustc_separator);
    }

    #[test]
    fn strict_clippy_denies_configured_warnings_without_imposing_named_lints() {
        let command = command_for_rule("clippy-strict", Path::new("Cargo.toml"), true);

        assert_eq!(
            &command.args[command.args.len() - 3..],
            ["--", "-D", "warnings"]
        );
        assert!(!command
            .args
            .iter()
            .any(|argument| argument == "clippy::allow_attributes_without_reason"));
        assert!(!command
            .args
            .iter()
            .any(|argument| argument == "clippy::undocumented_unsafe_blocks"));
    }

    #[test]
    fn human_report_does_not_hide_warnings_from_passing_commands() {
        let report = RunReport {
            schema_version: SCHEMA_VERSION,
            tool_version: "test",
            policy_version: 1,
            policy_source: "embedded:policy.toml".to_owned(),
            profile: "test".to_owned(),
            profile_description: "test profile".to_owned(),
            manifest_path: "Cargo.toml".to_owned(),
            dry_run: false,
            checks: vec![CheckResult {
                id: "clippy".to_owned(),
                gate: true,
                status: CheckStatus::Passed,
                command: "cargo clippy".to_owned(),
                exit_code: Some(0),
                stdout: String::new(),
                stderr: "warning: advisory lint".to_owned(),
            }],
            summary: Summary {
                passed: 1,
                ..Summary::default()
            },
            gate_passed: true,
        };

        assert!(format_human(&report).contains("warning: advisory lint"));
    }
}
