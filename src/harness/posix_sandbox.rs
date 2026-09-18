//! Host-level isolation for model-authored `bash` / `argv` commands (layer 7).
//!
//! Docker mode (`HSM_DOCKER_BASH`, default on) is the preferred wrapper. When it
//! is off, this module decides how the command may still run on the host and
//! **fails closed**: a model-authored command never reaches a bare `bash -c`
//! unless an operator explicitly opted out.
//!
//! Resolution order (`resolve_host_bash_isolate`):
//! - `HSM_BASH_ISOLATE=seatbelt` — macOS `sandbox-exec` profile: `deny default`,
//!   read-only system paths, read/write limited to the working directory and
//!   the temp dir, no network. Default on macOS.
//! - `HSM_BASH_ISOLATE=firejail` — `firejail --net=none --quiet --`.
//! - `HSM_BASH_ISOLATE=unshare` — Linux only: `unshare -n --` (network namespace).
//! - `HSM_BASH_ISOLATE=none` — bare host bash; accepted only together with
//!   `HSM_UNSAFE_HOST_BASH=1`.
//! - unset on Linux inside a container (`/.dockerenv`, `/run/.containerenv`, or
//!   `HSM_CONTAINER_BOUNDARY=1`) — the container is the boundary; runs bare.
//! - unset on a bare Linux host or any other platform — refused.
//!
//! `HSM_BASH_ISOLATE_NETWORK=1` re-enables outbound network inside the Seatbelt
//! profile (mirrors `HSM_DOCKER_BASH_NETWORK` for the Docker wrapper).

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BashHostIsolate {
    /// Bare `bash -c` on the host. Only reachable through an explicit opt-out
    /// or from inside a container boundary.
    None,
    FirejailNoNet,
    UnshareNet,
    /// macOS `sandbox-exec` with a deny-default profile.
    Seatbelt,
}

fn norm(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

/// Raw `HSM_BASH_ISOLATE` mapping without the fail-closed defaults. Kept for
/// callers that only need to display the configured value.
pub fn bash_host_isolate_from_env() -> BashHostIsolate {
    match std::env::var("HSM_BASH_ISOLATE")
        .map(|v| norm(&v))
        .unwrap_or_default()
        .as_str()
    {
        "firejail" | "firejail_nonet" | "firejail-no-net" => BashHostIsolate::FirejailNoNet,
        "unshare" | "unshare_net" | "unshare-net" => BashHostIsolate::UnshareNet,
        "seatbelt" | "sandbox-exec" | "sandbox_exec" => BashHostIsolate::Seatbelt,
        _ => BashHostIsolate::None,
    }
}

fn inside_container_boundary() -> bool {
    env_truthy("HSM_CONTAINER_BOUNDARY")
        || Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
}

/// Decide how a model-authored host command may run. `Err` means the command
/// must not run at all; the message names the operator choices.
pub fn resolve_host_bash_isolate() -> Result<BashHostIsolate, String> {
    resolve_with(
        std::env::var("HSM_BASH_ISOLATE").ok().as_deref(),
        env_truthy("HSM_UNSAFE_HOST_BASH"),
        std::env::consts::OS,
        inside_container_boundary(),
    )
}

fn resolve_with(
    configured: Option<&str>,
    unsafe_opt_out: bool,
    os: &str,
    in_container: bool,
) -> Result<BashHostIsolate, String> {
    let configured = configured.map(norm).filter(|v| !v.is_empty());
    match configured.as_deref() {
        Some("firejail") | Some("firejail_nonet") | Some("firejail-no-net") => {
            Ok(BashHostIsolate::FirejailNoNet)
        }
        Some("unshare") | Some("unshare_net") | Some("unshare-net") => {
            if os == "linux" {
                Ok(BashHostIsolate::UnshareNet)
            } else {
                Err(format!(
                    "HSM_BASH_ISOLATE=unshare needs Linux network namespaces; not available on {os}"
                ))
            }
        }
        Some("seatbelt") | Some("sandbox-exec") | Some("sandbox_exec") => {
            if os == "macos" {
                Ok(BashHostIsolate::Seatbelt)
            } else {
                Err(format!(
                    "HSM_BASH_ISOLATE=seatbelt needs macOS sandbox-exec; not available on {os}"
                ))
            }
        }
        Some("none") | Some("off") | Some("0") | Some("false") => {
            if unsafe_opt_out {
                Ok(BashHostIsolate::None)
            } else {
                Err("HSM_BASH_ISOLATE=none runs model-authored commands unsandboxed on the host; \
                     it is accepted only together with HSM_UNSAFE_HOST_BASH=1 (local development only)"
                    .to_string())
            }
        }
        Some(other) => Err(format!(
            "unknown HSM_BASH_ISOLATE value `{other}` (expected seatbelt, firejail, unshare, or none)"
        )),
        None => {
            if unsafe_opt_out {
                return Ok(BashHostIsolate::None);
            }
            match os {
                "macos" => Ok(BashHostIsolate::Seatbelt),
                "linux" if in_container => Ok(BashHostIsolate::None),
                _ => Err(format!(
                    "refusing to run a model-authored command on the {os} host without a kernel \
                     sandbox: enable HSM_DOCKER_BASH=1, set HSM_BASH_ISOLATE=firejail|unshare, \
                     or set HSM_UNSAFE_HOST_BASH=1 for local development only"
                )),
            }
        }
    }
}

fn escape_seatbelt_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn canonical_or_self(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn ancestors_of(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut current = path.parent();
    while let Some(dir) = current {
        out.push(dir.to_path_buf());
        current = dir.parent();
    }
    out
}

/// Deny-default Seatbelt profile for a host bash/argv command. Mirrors the
/// posture proven by `services/executor` (`buildSeatbeltProfile`): system
/// paths readable, the working directory and temp dir read/write, `/dev/null`
/// and ttys writable, any readable binary executable, no network unless
/// `HSM_BASH_ISOLATE_NETWORK=1`.
pub fn build_seatbelt_profile(cwd: &Path, allow_network: bool) -> String {
    let cwd = canonical_or_self(cwd);
    let tmp = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| canonical_or_self(&p))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let system_reads = [
        "/System",
        "/usr",
        "/bin",
        "/sbin",
        "/Library",
        "/opt/homebrew",
        "/opt/local",
        "/private/etc",
        "/private/var/db",
        "/dev",
    ]
    .iter()
    .map(|p| format!("(subpath \"{}\")", escape_seatbelt_path(Path::new(p))))
    .collect::<Vec<_>>()
    .join(" ");
    let rw_roots = [
        cwd.as_path(),
        Path::new("/private/tmp"),
        Path::new("/tmp"),
        tmp.as_path(),
    ]
    .iter()
    .map(|p| format!("(subpath \"{}\")", escape_seatbelt_path(p)))
    .collect::<Vec<_>>()
    .join(" ");
    let mut traversal = std::collections::BTreeSet::new();
    for root in [cwd.as_path(), tmp.as_path(), Path::new("/private/tmp")] {
        for ancestor in ancestors_of(root) {
            traversal.insert(ancestor);
        }
    }
    let traversal_reads = traversal
        .iter()
        .map(|p| {
            format!(
                "(allow file-read* (literal \"{}\"))",
                escape_seatbelt_path(p)
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    let network = if allow_network {
        "(allow network*) (allow mach-lookup (global-name \"com.apple.mDNSResponder\"))"
    } else {
        ""
    };
    [
        "(version 1)",
        "(deny default)",
        "(allow process-info* (target self))",
        "(allow process-fork)",
        "(allow process-exec*)",
        "(allow sysctl-read)",
        "(allow file-read-metadata)",
        "(allow file-ioctl (literal \"/dev/null\") (regex #\"^/dev/tty\"))",
        "(allow file-write* (literal \"/dev/null\") (regex #\"^/dev/tty\"))",
        &format!("(allow file-read* {system_reads})"),
        &format!("(allow file-read* file-write* {rw_roots})"),
        &traversal_reads,
        network,
    ]
    .iter()
    .filter(|clause| !clause.is_empty())
    .map(|clause| clause.to_string())
    .collect::<Vec<_>>()
    .join(" ")
}

fn effective_cwd(cwd: Option<&Path>) -> PathBuf {
    cwd.map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// Wrap `program args...` under `isolate`. `program` is the first element of
/// `argv` (for `bash -c` callers: `["bash", "-c", command]`).
fn wrapped_command(
    isolate: BashHostIsolate,
    argv: &[String],
    cwd: Option<&Path>,
) -> std::process::Command {
    let mut c = match isolate {
        BashHostIsolate::None => {
            let mut c = std::process::Command::new(&argv[0]);
            c.args(&argv[1..]);
            c
        }
        BashHostIsolate::FirejailNoNet => {
            let mut c = std::process::Command::new("firejail");
            c.args(["--net=none", "--quiet", "--"]).args(argv);
            c
        }
        BashHostIsolate::UnshareNet => {
            let mut c = std::process::Command::new("unshare");
            c.args(["-n", "--"]).args(argv);
            c
        }
        BashHostIsolate::Seatbelt => {
            let profile =
                build_seatbelt_profile(&effective_cwd(cwd), env_truthy("HSM_BASH_ISOLATE_NETWORK"));
            let mut c = std::process::Command::new("/usr/bin/sandbox-exec");
            c.arg("-p").arg(profile).args(argv);
            c
        }
    };
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    crate::tools::subprocess_env::apply_minimal_env_std(&mut c);
    c
}

/// Build a **blocking** `std::process::Command` for `bash -c command` under the
/// resolved host isolation. `Err` when no acceptable isolation exists.
pub fn host_bash_command(
    command: &str,
    cwd: Option<&Path>,
) -> Result<std::process::Command, String> {
    let isolate = resolve_host_bash_isolate()?;
    let argv = vec!["bash".to_string(), "-c".to_string(), command.to_string()];
    Ok(wrapped_command(isolate, &argv, cwd))
}

/// Build a **blocking** `std::process::Command` for an argv-only program under
/// the resolved host isolation. `Err` when no acceptable isolation exists.
pub fn host_argv_command(
    argv: &[String],
    cwd: Option<&Path>,
) -> Result<std::process::Command, String> {
    if argv.is_empty() || argv[0].is_empty() {
        return Err("argv must be a non-empty array with a program path or name first".into());
    }
    let isolate = resolve_host_bash_isolate()?;
    Ok(wrapped_command(isolate, argv, cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_defaults_to_seatbelt() {
        assert_eq!(
            resolve_with(None, false, "macos", false),
            Ok(BashHostIsolate::Seatbelt)
        );
    }

    #[test]
    fn bare_linux_host_is_refused_without_opt_out() {
        let err = resolve_with(None, false, "linux", false).unwrap_err();
        assert!(err.contains("HSM_UNSAFE_HOST_BASH"), "{err}");
    }

    #[test]
    fn container_boundary_runs_bare_on_linux() {
        assert_eq!(
            resolve_with(None, false, "linux", true),
            Ok(BashHostIsolate::None)
        );
    }

    #[test]
    fn explicit_none_needs_the_unsafe_flag() {
        assert!(resolve_with(Some("none"), false, "macos", false).is_err());
        assert_eq!(
            resolve_with(Some("none"), true, "macos", false),
            Ok(BashHostIsolate::None)
        );
    }

    #[test]
    fn unsafe_flag_alone_opts_out_everywhere() {
        assert_eq!(
            resolve_with(None, true, "linux", false),
            Ok(BashHostIsolate::None)
        );
    }

    #[test]
    fn platform_specific_isolates_are_checked() {
        assert!(resolve_with(Some("seatbelt"), false, "linux", false).is_err());
        assert!(resolve_with(Some("unshare"), false, "macos", false).is_err());
        assert_eq!(
            resolve_with(Some("firejail"), false, "linux", false),
            Ok(BashHostIsolate::FirejailNoNet)
        );
        assert!(resolve_with(Some("bogus"), false, "macos", false).is_err());
    }

    #[test]
    fn seatbelt_profile_denies_by_default_and_scopes_writes_to_cwd() {
        let profile = build_seatbelt_profile(Path::new("/private/tmp/hsm-profile-test"), false);
        assert!(profile.starts_with("(version 1) (deny default)"));
        assert!(profile.contains("(subpath \"/private/tmp/hsm-profile-test\")"));
        assert!(!profile.contains("network"));
        let with_net = build_seatbelt_profile(Path::new("/private/tmp/hsm-profile-test"), true);
        assert!(with_net.contains("(allow network*)"));
    }
}
