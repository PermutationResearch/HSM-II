//! Git Tools - Version Control Operations

use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

use super::{object_schema, Tool, ToolOutput};

const GIT_TIMEOUT_SECS: u64 = 120;
const MAX_GIT_OUTPUT_BYTES: usize = 256 * 1024;

fn cap_output(mut value: String) -> String {
    if value.len() > MAX_GIT_OUTPUT_BYTES {
        crate::text_boundary::truncate(&mut value, MAX_GIT_OUTPUT_BYTES);
        value.push_str("\n[truncated by HSM-II git tool]");
    }
    value
}

fn resolve_git_working_dir(working_dir: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(raw) = working_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let raw = crate::tools::security::sanitize_working_dir_input(raw)?;
    crate::harness::resolve_tool_fs_path(raw).map(Some)
}

/// Execute git command and return output
async fn run_git(
    args: Vec<String>,
    working_dir: Option<&str>,
) -> anyhow::Result<(String, String, i32)> {
    run_git_with_env(args, working_dir, &[]).await
}

async fn run_git_with_env(
    args: Vec<String>,
    working_dir: Option<&str>,
    extra_env: &[(String, String)],
) -> anyhow::Result<(String, String, i32)> {
    let mut cmd = tokio::process::Command::new("git");
    crate::tools::subprocess_env::apply_minimal_env_tokio(&mut cmd);
    for (name, value) in extra_env {
        cmd.env(name, value);
    }
    cmd.kill_on_drop(true);
    cmd.args(&args);

    let resolved_dir = resolve_git_working_dir(working_dir).map_err(anyhow::Error::msg)?;
    if let Some(dir) = resolved_dir.as_ref() {
        cmd.current_dir(dir);
    }

    let output =
        tokio::time::timeout(Duration::from_secs(GIT_TIMEOUT_SECS), cmd.output()).await??;

    let stdout = cap_output(String::from_utf8_lossy(&output.stdout).to_string());
    let stderr = cap_output(String::from_utf8_lossy(&output.stderr).to_string());
    let code = output.status.code().unwrap_or(-1);

    Ok((stdout, stderr, code))
}

// ============================================================================
// Git Status Tool
// ============================================================================

pub struct GitStatusTool;

impl GitStatusTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitStatusTool {
    fn name(&self) -> &str {
        "git_status"
    }

    fn description(&self) -> &str {
        "Show git working tree status (modified, staged, untracked files)."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![(
            "working_dir",
            "Path to git repository (default: current)",
            false,
        )])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());

        match run_git(
            vec![
                "status".to_string(),
                "--short".to_string(),
                "--branch".to_string(),
            ],
            working_dir,
        )
        .await
        {
            Ok((stdout, _, 0)) => {
                if stdout.is_empty() {
                    ToolOutput::success("Working tree clean (no changes)".to_string())
                } else {
                    ToolOutput::success(format!("Git status:\n{}", stdout))
                }
            }
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git status failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitStatusTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Log Tool
// ============================================================================

pub struct GitLogTool;

impl GitLogTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitLogTool {
    fn name(&self) -> &str {
        "git_log"
    }

    fn description(&self) -> &str {
        "Show git commit history."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("n", "Number of commits to show (default: 10)", false),
            ("author", "Filter by author (optional)", false),
            (
                "since",
                "Show commits since date (e.g., '1 week ago')",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let n = params.get("n").and_then(|v| v.as_u64()).unwrap_or(10);

        let mut args = vec![
            "log".to_string(),
            "--oneline".to_string(),
            "--decorate".to_string(),
        ];
        args.push(format!("-{}", n));

        if let Some(author) = params.get("author").and_then(|v| v.as_str()) {
            args.push("--author".to_string());
            args.push(author.to_string());
        }

        if let Some(since) = params.get("since").and_then(|v| v.as_str()) {
            args.push("--since".to_string());
            args.push(since.to_string());
        }

        match run_git(args, working_dir).await {
            Ok((stdout, _, 0)) => ToolOutput::success(stdout),
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git log failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitLogTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Diff Tool
// ============================================================================

pub struct GitDiffTool;

impl GitDiffTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitDiffTool {
    fn name(&self) -> &str {
        "git_diff"
    }

    fn description(&self) -> &str {
        "Show changes between commits, commit and working tree, etc."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("commit", "Commit to compare against (default: HEAD)", false),
            ("staged", "Show staged changes only (default: false)", false),
            ("file", "Show diff for specific file only", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let staged = params
            .get("staged")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut args = vec!["diff".to_string()];

        if staged {
            args.push("--staged".to_string());
        }

        if let Some(commit) = params.get("commit").and_then(|v| v.as_str()) {
            if commit.starts_with('-') {
                return ToolOutput::error(
                    "Git diff rejected: commit revision must not begin with '-'",
                );
            }
            args.push(commit.to_string());
        }

        if let Some(file) = params.get("file").and_then(|v| v.as_str()) {
            args.push("--".to_string());
            args.push(file.to_string());
        }

        match run_git(args, working_dir).await {
            Ok((stdout, _, 0)) => {
                if stdout.is_empty() {
                    ToolOutput::success("No differences found".to_string())
                } else {
                    let truncated = if stdout.len() > 10000 {
                        format!(
                            "{}...\n[Truncated, total: {} bytes]",
                            crate::text_boundary::prefix(&stdout, 10000),
                            stdout.len()
                        )
                    } else {
                        stdout
                    };
                    ToolOutput::success(truncated)
                }
            }
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git diff failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitDiffTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Add Tool
// ============================================================================

pub struct GitAddTool;

impl GitAddTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitAddTool {
    fn name(&self) -> &str {
        "git_add"
    }

    fn description(&self) -> &str {
        "Add file contents to the index (stage files)."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            (
                "files",
                "Files to add (space-separated, or '.' for all)",
                true,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let files = params.get("files").and_then(|v| v.as_str()).unwrap_or(".");

        // The schema documents `files` as space-separated for staging
        // multiple paths; split it into separate argv entries so each path
        // is matched individually instead of being passed to git as one
        // literal pathspec containing a space.
        let file_args: Vec<String> = files.split_whitespace().map(str::to_string).collect();
        let file_args = if file_args.is_empty() {
            vec![".".to_string()]
        } else {
            file_args
        };
        let mut args = vec!["add".to_string(), "--".to_string()];
        args.extend(file_args);

        match run_git(args, working_dir).await {
            Ok((stdout, _, 0)) => {
                if stdout.is_empty() {
                    ToolOutput::success(format!("Added '{}' to staging area", files))
                } else {
                    ToolOutput::success(stdout)
                }
            }
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git add failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitAddTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Commit Tool
// ============================================================================

pub struct GitCommitTool;

impl GitCommitTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitCommitTool {
    fn name(&self) -> &str {
        "git_commit"
    }

    fn description(&self) -> &str {
        "Record changes to the repository with a commit message."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("message", "Commit message", true),
            (
                "no_verify",
                "Bypass pre-commit hooks (default: false)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let message = params.get("message").and_then(|v| v.as_str()).unwrap_or("");

        if message.is_empty() {
            return ToolOutput::error("Commit message is required");
        }

        let no_verify = params
            .get("no_verify")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut args = vec!["commit".to_string(), "-m".to_string(), message.to_string()];
        if no_verify {
            args.push("--no-verify".to_string());
        }

        match run_git(args, working_dir).await {
            Ok((_, _, 0)) => ToolOutput::success(format!("Committed: {}", message)),
            Ok((_, stderr, code)) => {
                if stderr.contains("nothing to commit") {
                    ToolOutput::success("Nothing to commit, working tree clean".to_string())
                } else {
                    ToolOutput::error(format!("Git commit failed (exit {}): {}", code, stderr))
                }
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitCommitTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Push Tool
// ============================================================================

pub struct GitPushTool;

impl GitPushTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitPushTool {
    fn name(&self) -> &str {
        "git_push"
    }

    fn description(&self) -> &str {
        "Update remote refs along with associated objects (push commits)."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("remote", "Remote name (default: origin)", false),
            ("branch", "Branch name (default: current branch)", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let remote = params
            .get("remote")
            .and_then(|v| v.as_str())
            .unwrap_or("origin");
        if remote.starts_with('-') {
            return ToolOutput::error(
                "Git push rejected: remote must not begin with '-'".to_string(),
            );
        }

        let mut args = vec!["push".to_string(), remote.to_string()];

        if let Some(branch) = params.get("branch").and_then(|v| v.as_str()) {
            if branch.starts_with('-') {
                return ToolOutput::error(
                    "Git push rejected: branch must not begin with '-'".to_string(),
                );
            }
            args.push(branch.to_string());
        }

        let credential =
            match push_credential(remote, working_dir, |name| std::env::var(name).ok()).await {
                Ok(credential) => credential,
                Err(error) => return ToolOutput::error(format!("Git push refused: {error}")),
            };
        let result = run_git_with_env(args, working_dir, &credential.env).await;
        let revocation = credential.revoke().await;
        let note = credential.note;
        match result {
            Ok((stdout, _, 0)) => {
                let summary = if stdout.is_empty() {
                    "Push successful".to_string()
                } else {
                    stdout
                };
                ToolOutput::success(format!("{summary}\n[{note}{revocation}]"))
            }
            Ok((_, stderr, code)) => ToolOutput::error(format!(
                "Git push failed (exit {}): {}\n[{note}{revocation}]",
                code, stderr
            )),
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

/// The credential one `git push` runs with, and how to retire it.
struct PushCredential {
    env: Vec<(String, String)>,
    note: String,
    minted: Option<(
        super::github_app::GithubAppConfig,
        super::github_app::RepoToken,
    )>,
}

impl PushCredential {
    async fn revoke(&self) -> String {
        let Some((config, token)) = &self.minted else {
            return String::new();
        };
        let client = reqwest::Client::new();
        match super::github_app::revoke(&client, config, token).await {
            Ok(()) => "; token revoked".into(),
            Err(error) => format!(
                "; token not revoked ({error}); it expires {}",
                token.expires_at
            ),
        }
    }
}

/// Mint a one-repo GitHub App token for this push when an App is configured;
/// otherwise use the host's Git identity unless the operator requires the App.
async fn push_credential(
    remote: &str,
    working_dir: Option<&str>,
    get: impl Fn(&str) -> Option<String> + Copy,
) -> Result<PushCredential, String> {
    let required = super::github_app::app_required(get);
    let host_identity = |reason: &str| -> Result<PushCredential, String> {
        if required {
            return Err(format!("{reason}, and HSM_GITHUB_PUSH_REQUIRE_APP is set"));
        }
        Ok(PushCredential {
            env: Vec::new(),
            note: format!("pushed with the host Git identity: {reason}"),
            minted: None,
        })
    };
    let Some(config) = super::github_app::GithubAppConfig::from_lookup(get)? else {
        return host_identity("no GitHub App is configured");
    };
    let url = match run_git(
        vec![
            "remote".into(),
            "get-url".into(),
            "--push".into(),
            remote.into(),
        ],
        working_dir,
    )
    .await
    {
        Ok((stdout, _, 0)) => stdout.trim().to_owned(),
        _ => remote.to_owned(),
    };
    let Some((owner, repo)) = super::github_app::parse_https_remote(&url, config.host()) else {
        return host_identity("the push URL is not an HTTPS URL on the GitHub App's host");
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "GitHub client could not be built".to_string())?;
    let token = super::github_app::mint_repo_token(&client, &config, &owner, &repo).await?;
    Ok(PushCredential {
        env: super::github_app::git_auth_env(config.host(), &token),
        note: format!("pushed with a GitHub App token limited to {owner}/{repo}"),
        minted: Some((config, token)),
    })
}

impl Default for GitPushTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Pull Tool
// ============================================================================

pub struct GitPullTool;

impl GitPullTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitPullTool {
    fn name(&self) -> &str {
        "git_pull"
    }

    fn description(&self) -> &str {
        "Fetch from and integrate with another repository or local branch."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("remote", "Remote name (default: origin)", false),
            ("branch", "Branch name (default: current branch)", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let remote = params
            .get("remote")
            .and_then(|v| v.as_str())
            .unwrap_or("origin");
        if remote.starts_with('-') {
            return ToolOutput::error(
                "Git pull rejected: remote must not begin with '-'".to_string(),
            );
        }

        let mut args = vec!["pull".to_string(), remote.to_string()];

        if let Some(branch) = params.get("branch").and_then(|v| v.as_str()) {
            if branch.starts_with('-') {
                return ToolOutput::error(
                    "Git pull rejected: branch must not begin with '-'".to_string(),
                );
            }
            args.push(branch.to_string());
        }

        match run_git(args, working_dir).await {
            Ok((stdout, _, 0)) => ToolOutput::success(stdout),
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git pull failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitPullTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Branch Tool
// ============================================================================

pub struct GitBranchTool;

impl GitBranchTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitBranchTool {
    fn name(&self) -> &str {
        "git_branch"
    }

    fn description(&self) -> &str {
        "List, create, or delete branches."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("create", "Name of new branch to create", false),
            ("delete", "Name of branch to delete", false),
            (
                "list",
                "List branches (default: true if no other action)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());

        let mut args = vec!["branch".to_string()];

        if let Some(create) = params.get("create").and_then(|v| v.as_str()) {
            args.push(create.to_string());
        } else if let Some(delete) = params.get("delete").and_then(|v| v.as_str()) {
            args.push("-d".to_string());
            args.push(delete.to_string());
        } else {
            args.push("-vv".to_string()); // Verbose list with upstream
        }

        match run_git(args, working_dir).await {
            Ok((stdout, _, 0)) => ToolOutput::success(stdout),
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git branch failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitBranchTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Checkout Tool
// ============================================================================

pub struct GitCheckoutTool;

impl GitCheckoutTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitCheckoutTool {
    fn name(&self) -> &str {
        "git_checkout"
    }

    fn description(&self) -> &str {
        "Switch branches or restore working tree files."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "working_dir",
                "Path to git repository (default: current)",
                false,
            ),
            ("branch", "Branch name or commit to checkout", true),
            ("create", "Create new branch (default: false)", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let working_dir = params.get("working_dir").and_then(|v| v.as_str());
        let branch = params.get("branch").and_then(|v| v.as_str()).unwrap_or("");

        if branch.is_empty() {
            return ToolOutput::error("Branch name is required");
        }
        if branch.starts_with('-') {
            return ToolOutput::error(
                "Git checkout rejected: branch must not begin with '-'".to_string(),
            );
        }

        let create = params
            .get("create")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut args = vec!["checkout".to_string()];
        if create {
            args.push("-b".to_string());
        }
        args.push(branch.to_string());

        match run_git(args, working_dir).await {
            Ok((_, _, 0)) => {
                let msg = if create {
                    format!("Created and switched to new branch '{}'", branch)
                } else {
                    format!("Switched to '{}'", branch)
                };
                ToolOutput::success(msg)
            }
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git checkout failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitCheckoutTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Git Clone Tool
// ============================================================================

pub struct GitCloneTool;

impl GitCloneTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for GitCloneTool {
    fn name(&self) -> &str {
        "git_clone"
    }

    fn description(&self) -> &str {
        "Clone a repository into a new directory."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("url", "Repository URL to clone", true),
            ("directory", "Directory to clone into (optional)", false),
            (
                "depth",
                "Create shallow clone with history truncated to n commits",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let url = params.get("url").and_then(|v| v.as_str()).unwrap_or("");

        if url.is_empty() {
            return ToolOutput::error("Repository URL is required");
        }
        if url.starts_with('-') {
            return ToolOutput::error(
                "Git clone rejected: URL must not begin with '-'".to_string(),
            );
        }
        // Reject the `ext::<command>` remote helper transport: git executes
        // it as an arbitrary shell command instead of a real transport
        // (the same argument/transport-injection class this codebase
        // already guards against, e.g. vcs_backend.rs's head_id validation).
        if url.to_ascii_lowercase().starts_with("ext:") {
            return ToolOutput::error(
                "Git clone rejected: 'ext' transport URLs are not allowed".to_string(),
            );
        }

        let mut args = vec!["clone".to_string()];

        if let Some(depth) = params.get("depth").and_then(|v| v.as_u64()) {
            args.push("--depth".to_string());
            args.push(depth.to_string());
        }

        args.push(url.to_string());

        if let Some(dir) = params.get("directory").and_then(|v| v.as_str()) {
            args.push(dir.to_string());
        }

        match run_git(args, None).await {
            Ok((_, _, 0)) => {
                let dir = params.get("directory").and_then(|v| v.as_str());
                let msg = dir
                    .map(|d| format!("Cloned into {}", d))
                    .unwrap_or_else(|| "Cloned repository".to_string());
                ToolOutput::success(msg)
            }
            Ok((_, stderr, code)) => {
                ToolOutput::error(format!("Git clone failed (exit {}): {}", code, stderr))
            }
            Err(e) => ToolOutput::error(format!("Failed to run git: {}", e)),
        }
    }
}

impl Default for GitCloneTool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn push_without_an_app_is_refused_only_when_the_app_is_required() {
        let required =
            |name: &str| (name == "HSM_GITHUB_PUSH_REQUIRE_APP").then(|| "1".to_string());
        let error = match push_credential("origin", None, required).await {
            Err(error) => error,
            Ok(_) => panic!("a required App must not fall back to the host identity"),
        };
        assert!(error.contains("HSM_GITHUB_PUSH_REQUIRE_APP"), "{error}");

        let credential = push_credential("origin", None, |_| None)
            .await
            .expect("host identity fallback");
        assert!(credential.env.is_empty());
        assert!(credential.minted.is_none());
        assert!(
            credential.note.contains("host Git identity"),
            "the fallback is stated, not silent: {}",
            credential.note
        );
    }

    fn init_test_repository(path: &std::path::Path) {
        let output = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(path)
            .output()
            .expect("git init must start");
        assert!(output.status.success(), "git init failed: {output:?}");
    }

    fn run_test_git(path: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(path)
            .output()
            .expect("git command must start");
        assert!(output.status.success(), "git {args:?} failed: {output:?}");
    }

    #[tokio::test]
    async fn git_push_rejects_option_like_branch_before_execution() {
        let repository = tempfile::tempdir().expect("git push repository");
        let output = GitPushTool::new()
            .execute(json!({
                "working_dir": repository.path(),
                "remote": "origin",
                "branch": "--mirror"
            }))
            .await;

        assert!(!output.success, "option-like branch must fail: {output:?}");
        assert_eq!(
            output.error.as_deref(),
            Some("Git push rejected: branch must not begin with '-'")
        );
    }

    #[tokio::test]
    async fn git_push_rejects_option_like_remote_before_execution() {
        let repository = tempfile::tempdir().expect("git push repository");
        let output = GitPushTool::new()
            .execute(json!({
                "working_dir": repository.path(),
                "remote": "--mirror"
            }))
            .await;

        assert!(!output.success, "option-like remote must fail: {output:?}");
        assert_eq!(
            output.error.as_deref(),
            Some("Git push rejected: remote must not begin with '-'")
        );
    }

    #[tokio::test]
    async fn git_pull_rejects_option_like_remote_and_branch_before_execution() {
        let repository = tempfile::tempdir().expect("git pull repository");
        for (remote, branch, expected) in [
            (
                "--rebase",
                None,
                "Git pull rejected: remote must not begin with '-'",
            ),
            (
                "origin",
                Some("--rebase"),
                "Git pull rejected: branch must not begin with '-'",
            ),
        ] {
            let output = GitPullTool::new()
                .execute(json!({
                    "working_dir": repository.path(),
                    "remote": remote,
                    "branch": branch
                }))
                .await;

            assert!(
                !output.success,
                "option-like argument must fail: {output:?}"
            );
            assert_eq!(output.error.as_deref(), Some(expected));
        }
    }

    #[tokio::test]
    async fn git_diff_rejects_option_like_commit_without_creating_output_file() {
        let root = tempfile::tempdir().expect("git diff test root");
        let repository = root.path().join("repository");
        std::fs::create_dir(&repository).expect("repository directory");
        init_test_repository(&repository);
        let outside = root.path().join("outside.patch");

        let output = GitDiffTool::new()
            .execute(json!({
                "working_dir": repository,
                "commit": format!("--output={}", outside.display())
            }))
            .await;

        assert!(
            !output.success,
            "option-like revision must be rejected: {output:?}"
        );
        assert_eq!(
            output.error.as_deref(),
            Some("Git diff rejected: commit revision must not begin with '-'")
        );
        assert!(!outside.exists(), "untrusted revision created {outside:?}");
    }

    #[tokio::test]
    async fn git_diff_accepts_revision_and_keeps_option_like_file_as_pathspec() {
        let repository = tempfile::tempdir().expect("git diff repository");
        init_test_repository(repository.path());
        let option_like_file = repository.path().join("--stat");
        std::fs::write(&option_like_file, "before\n").expect("initial file");
        run_test_git(repository.path(), &["add", "--", "--stat"]);
        run_test_git(
            repository.path(),
            &[
                "-c",
                "user.name=HSM Test",
                "-c",
                "user.email=hsm@example.test",
                "commit",
                "--quiet",
                "-m",
                "initial",
            ],
        );
        std::fs::write(&option_like_file, "after\n").expect("modified file");

        let output = GitDiffTool::new()
            .execute(json!({
                "working_dir": repository.path(),
                "commit": "HEAD",
                "file": "--stat"
            }))
            .await;

        assert!(output.success, "valid revision must work: {output:?}");
        assert!(output.result.contains("diff --git a/--stat b/--stat"));
        assert!(output.result.contains("+after"));
    }
}
