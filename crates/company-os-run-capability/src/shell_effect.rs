//! Shell command effect classification from a real bash parse (bead
//! `hsm-runtime-parity-sagent-5pxt.9`).
//!
//! `classify` parses a command with tree-sitter-bash and answers whether it
//! can only read. The answer is conservative by construction:
//!
//! - `ReadOnly` only when every simple command in the tree is an allowlisted
//!   read-only program invoked without a forbidden argument, there is no
//!   file redirection, no heredoc, no process substitution, and every
//!   command substitution is itself read-only.
//! - `Mutating` when any command is a known writer (`rm`, `git push`, package
//!   managers, `sudo`, …).
//! - `Unknown` for everything else: unrecognised programs, parse errors,
//!   subshells, variables in command position. Unknown is never admitted as
//!   read-only.
//!
//! This classifies the *shell text*, not the binary's behaviour: a read-only
//! verdict means the parse admits no write, not that the program cannot
//! misbehave. It complements, and never replaces, the registry-level and
//! route-level authority classifications.

use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellEffect {
    ReadOnly,
    Mutating,
    Unknown,
}

impl ShellEffect {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Mutating => "mutating",
            Self::Unknown => "unknown",
        }
    }
}
/// The verdict with the reason that decided it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellClassification {
    pub effect: ShellEffect,
    /// Stable code naming the decisive rule, e.g. `read_only_allowlist`,
    /// `file_redirect`, `mutating_program:rm`.
    pub reason_code: String,
    /// Programs seen in command position, in order.
    pub programs: Vec<String>,
}

/// Programs whose invocation reads only, subject to [`forbidden_flag`].
const READ_ONLY_PROGRAMS: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "grep", "rg", "egrep", "fgrep", "find", "stat", "file",
    "which", "echo", "printf", "pwd", "true", "false", "test", "[", "env", "printenv", "date",
    "whoami", "id", "uname", "hostname", "basename", "dirname", "realpath", "readlink", "du",
    "df", "sort", "uniq", "cut", "tr", "awk", "sed", "jq", "yq", "diff", "cmp", "md5sum",
    "sha256sum", "shasum", "od", "xxd", "hexdump", "strings", "less", "more", "tree", "column",
    "nl", "tac", "rev", "fold", "paste", "comm", "join", "expr", "seq", "sleep", "type",
    "command", "git", "cargo", "npm", "node", "python3", "python",
];

/// Programs that mutate by nature.
const MUTATING_PROGRAMS: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "install", "touch", "mkdir", "ln", "chmod", "chown", "chgrp",
    "truncate", "dd", "shred", "tee", "sudo", "doas", "su", "kill", "pkill", "killall",
    "reboot", "shutdown", "mkfs", "fdisk", "mount", "umount", "brew", "apt", "apt-get", "yum",
    "dnf", "pacman", "pip", "pip3", "gem", "npx", "yarn", "pnpm", "curl", "wget", "ssh", "scp",
    "rsync", "docker", "kubectl", "terraform", "systemctl", "launchctl", "crontab", "export",
    "unset", "eval", "exec", "source", ".",
];

/// Read-only programs whose *subcommand* decides the effect.
fn subcommand_effect(
    program: &str,
    subcommand: Option<&str>,
    arguments: &[String],
) -> Option<ShellEffect> {
    match program {
        "git" if arguments.iter().any(|argument| {
            argument == "--output" || argument.starts_with("--output=")
        }) => Some(ShellEffect::Mutating),
        "git" => Some(match subcommand {
            Some(
                "status" | "log" | "diff" | "show" | "rev-parse" | "ls-files" | "blame"
                | "describe" | "branch" | "tag" | "remote" | "cat-file" | "shortlog"
                | "rev-list" | "grep" | "ls-tree" | "name-rev" | "reflog" | "worktree",
            ) => ShellEffect::ReadOnly,
            Some(_) => ShellEffect::Mutating,
            None => ShellEffect::Unknown,
        }),
        "cargo" => Some(match subcommand {
            Some("metadata" | "tree" | "--version" | "version" | "search" | "pkgid") => {
                ShellEffect::ReadOnly
            }
            Some(_) => ShellEffect::Mutating,
            None => ShellEffect::Unknown,
        }),
        "npm" => Some(match subcommand {
            Some("ls" | "list" | "view" | "outdated" | "--version" | "-v" | "config") => {
                ShellEffect::ReadOnly
            }
            Some(_) => ShellEffect::Mutating,
            None => ShellEffect::Unknown,
        }),
        // Interpreters run arbitrary code: only version/help probes are read-only.
        "node" | "python3" | "python" => Some(match subcommand {
            Some("--version" | "-V" | "-v" | "--help" | "-h") => ShellEffect::ReadOnly,
            _ => ShellEffect::Unknown,
        }),
        _ => None,
    }
}

/// Flags that turn an otherwise read-only program into a writer or an
/// arbitrary-command runner.
fn forbidden_flag(program: &str, argument: &str) -> bool {
    match program {
        "find" => matches!(
            argument,
            "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprintf"
                | "-fls" | "-fprint0"
        ),
        "sed" => argument == "-i" || argument.starts_with("-i") || argument == "--in-place",
        "sort" => argument == "-o" || argument.starts_with("--output"),
        "awk" | "gawk" => argument.contains("system(") || argument.contains("> \""),
        _ => false,
    }
}

/// Node kinds that can write or hide effects, regardless of program.
fn node_forbids_read_only(kind: &str) -> Option<&'static str> {
    match kind {
        "file_redirect" | "herestring_redirect" => Some("file_redirect"),
        "heredoc_redirect" => Some("heredoc_redirect"),
        "process_substitution" => Some("process_substitution"),
        "subshell" => Some("subshell"),
        "ERROR" | "MISSING" => Some("parse_error"),
        _ => None,
    }
}

/// Classifies one shell command string.
#[must_use]
pub fn classify(command: &str) -> ShellClassification {
    let command = command.trim();
    if command.is_empty() {
        return ShellClassification {
            effect: ShellEffect::Unknown,
            reason_code: "empty_command".into(),
            programs: Vec::new(),
        };
    }
    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .is_err()
    {
        return ShellClassification {
            effect: ShellEffect::Unknown,
            reason_code: "grammar_unavailable".into(),
            programs: Vec::new(),
        };
    }
    let Some(tree) = parser.parse(command, None) else {
        return ShellClassification {
            effect: ShellEffect::Unknown,
            reason_code: "parse_failed".into(),
            programs: Vec::new(),
        };
    };
    let mut programs = Vec::new();
    let mut verdict = Verdict::ReadOnly;
    walk(tree.root_node(), command.as_bytes(), &mut programs, &mut verdict);
    if programs.is_empty() && matches!(verdict, Verdict::ReadOnly) {
        verdict = Verdict::Unknown("no_command".into());
    }
    let (effect, reason_code) = match verdict {
        Verdict::ReadOnly => (ShellEffect::ReadOnly, "read_only_allowlist".to_owned()),
        Verdict::Mutating(reason) => (ShellEffect::Mutating, reason),
        Verdict::Unknown(reason) => (ShellEffect::Unknown, reason),
    };
    ShellClassification {
        effect,
        reason_code,
        programs,
    }
}

enum Verdict {
    ReadOnly,
    Mutating(String),
    Unknown(String),
}

impl Verdict {
    /// Mutating dominates Unknown dominates ReadOnly.
    fn lower_to(&mut self, next: Verdict) {
        match (&*self, &next) {
            (Verdict::Mutating(_), _) => {}
            (Verdict::Unknown(_), Verdict::Mutating(_)) => *self = next,
            (Verdict::Unknown(_), _) => {}
            (Verdict::ReadOnly, Verdict::ReadOnly) => {}
            (Verdict::ReadOnly, _) => *self = next,
        }
    }
}

fn text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("")
}

fn walk(node: Node<'_>, source: &[u8], programs: &mut Vec<String>, verdict: &mut Verdict) {
    if let Some(reason) = node_forbids_read_only(node.kind()) {
        verdict.lower_to(Verdict::Unknown(reason.to_owned()));
    }
    if node.kind() == "command" {
        classify_command(node, source, programs, verdict);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk(child, source, programs, verdict);
    }
}

fn classify_command(
    node: Node<'_>,
    source: &[u8],
    programs: &mut Vec<String>,
    verdict: &mut Verdict,
) {
    let Some(name_node) = node.child_by_field_name("name") else {
        verdict.lower_to(Verdict::Unknown("command_without_name".into()));
        return;
    };
    // `command_name` wraps exactly one child: a literal word/string, or a
    // variable/substitution. A program named dynamically is not classifiable.
    let literal = if name_node.kind() == "command_name" {
        name_node.child(0)
    } else {
        Some(name_node)
    };
    let Some(literal) = literal else {
        verdict.lower_to(Verdict::Unknown("command_without_name".into()));
        return;
    };
    if !matches!(literal.kind(), "word" | "string" | "raw_string") {
        verdict.lower_to(Verdict::Unknown(format!(
            "dynamic_program:{}",
            literal.kind()
        )));
        return;
    }
    let raw = text(literal, source).trim_matches(|c| c == '"' || c == '\'');
    let program = raw.rsplit('/').next().unwrap_or(raw).to_owned();
    programs.push(program.clone());

    let mut arguments: Vec<String> = Vec::new();
    let mut cursor = node.walk();
    for child in node.children_by_field_name("argument", &mut cursor) {
        match child.kind() {
            "word" | "number" => arguments.push(text(child, source).to_owned()),
            "string" | "raw_string" | "concatenation" => {
                arguments.push(text(child, source).trim_matches(|c| c == '"' || c == '\'').to_owned());
            }
            other => {
                // Command substitution inside an argument is walked separately
                // (its inner commands are classified on their own); anything
                // else in argument position is opaque.
                if other != "command_substitution" {
                    verdict.lower_to(Verdict::Unknown(format!("dynamic_argument:{other}")));
                }
            }
        }
    }

    if MUTATING_PROGRAMS.contains(&program.as_str()) {
        verdict.lower_to(Verdict::Mutating(format!("mutating_program:{program}")));
        return;
    }
    if !READ_ONLY_PROGRAMS.contains(&program.as_str()) {
        verdict.lower_to(Verdict::Unknown(format!("unlisted_program:{program}")));
        return;
    }
    let subcommand = arguments
        .iter()
        .find(|argument| !argument.starts_with('-') || argument.starts_with("--version") || *argument == "-V" || *argument == "-v")
        .map(String::as_str);
    if let Some(effect) = subcommand_effect(&program, subcommand, &arguments) {
        match effect {
            ShellEffect::ReadOnly => {}
            ShellEffect::Mutating => {
                verdict.lower_to(Verdict::Mutating(format!(
                    "mutating_subcommand:{program} {}",
                    subcommand.unwrap_or("")
                )));
                return;
            }
            ShellEffect::Unknown => {
                verdict.lower_to(Verdict::Unknown(format!(
                    "unclassified_subcommand:{program} {}",
                    subcommand.unwrap_or("")
                )));
                return;
            }
        }
    }
    for argument in &arguments {
        if forbidden_flag(&program, argument) {
            verdict.lower_to(Verdict::Mutating(format!("forbidden_flag:{program} {argument}")));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(command: &str) -> ShellEffect {
        classify(command).effect
    }

    #[test]
    fn ls_and_cat_classify_read_only() {
        assert_eq!(effect("ls -la src"), ShellEffect::ReadOnly);
        assert_eq!(effect("cat README.md | head -20"), ShellEffect::ReadOnly);
        assert_eq!(effect("grep -rn 'todo' src && wc -l Cargo.toml"), ShellEffect::ReadOnly);
        let verdict = classify("ls -la src");
        assert_eq!(verdict.reason_code, "read_only_allowlist");
        assert_eq!(verdict.programs, vec!["ls".to_owned()]);
    }

    #[test]
    fn find_with_delete_classifies_mutating() {
        assert_eq!(effect("find . -name '*.tmp'"), ShellEffect::ReadOnly);
        assert_eq!(effect("find . -name '*.tmp' -delete"), ShellEffect::Mutating);
        assert_eq!(effect("find . -exec rm {} \\;"), ShellEffect::Mutating);
        assert!(classify("find . -delete").reason_code.starts_with("forbidden_flag:find"));
    }

    #[test]
    fn any_file_redirect_is_never_read_only() {
        assert_ne!(effect("cat a > b"), ShellEffect::ReadOnly);
        assert_ne!(effect("ls >> log.txt"), ShellEffect::ReadOnly);
        assert_ne!(effect("cat <<EOF\nhi\nEOF"), ShellEffect::ReadOnly);
        assert_eq!(classify("cat a > b").reason_code, "file_redirect");
    }

    #[test]
    fn command_substitution_of_an_unknown_command_is_unknown() {
        assert_eq!(effect("echo $(ls)"), ShellEffect::ReadOnly);
        assert_eq!(effect("echo $(frobnicate)"), ShellEffect::Unknown);
        assert_eq!(effect("echo $(rm -rf /)"), ShellEffect::Mutating);
        assert_eq!(effect("$CMD --help"), ShellEffect::Unknown);
    }

    #[test]
    fn sudo_rm_and_package_managers_are_mutating() {
        for command in ["sudo ls", "rm -rf target", "npm install", "pip install x", "brew upgrade", "curl https://x"] {
            assert_eq!(effect(command), ShellEffect::Mutating, "{command}");
        }
    }

    #[test]
    fn git_status_is_read_only_but_git_push_is_not() {
        assert_eq!(effect("git status --short"), ShellEffect::ReadOnly);
        assert_eq!(effect("git log --oneline -5 | cat"), ShellEffect::ReadOnly);
        assert_eq!(effect("git push origin main"), ShellEffect::Mutating);
        assert_eq!(effect("git commit -m x"), ShellEffect::Mutating);
        assert_eq!(effect("git"), ShellEffect::Unknown);
        assert_eq!(effect("cargo metadata"), ShellEffect::ReadOnly);
        assert_eq!(effect("cargo build"), ShellEffect::Mutating);
        assert_eq!(effect("python3 -c 'import os'"), ShellEffect::Unknown);
        assert_eq!(effect("node --version"), ShellEffect::ReadOnly);
    }

    #[test]
    fn an_unparseable_or_opaque_command_is_unknown_not_read_only() {
        assert_eq!(effect(""), ShellEffect::Unknown);
        assert_eq!(effect("(cd /tmp && ls)"), ShellEffect::Unknown);
        assert_eq!(effect("ls \"$(echo <(cat x))\""), ShellEffect::Unknown);
        assert_eq!(effect("frobnicate --all"), ShellEffect::Unknown);
        assert_eq!(effect("sed -i 's/a/b/' file"), ShellEffect::Mutating);
        assert_eq!(effect("sed 's/a/b/' file"), ShellEffect::ReadOnly);
    }
}
