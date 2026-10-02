use companyos_device::{
    approved_telemetry_events, attach_harness_terminal, built_in_adapters, call_daemon,
    control_daemon, probe_daemon, read_or_create_device_identity, read_policy,
    rejected_telemetry_terms, run_doctor, run_harness_terminal, DaemonAction, DevicePaths,
    DoctorSeverity,
};
use std::{
    env, fs,
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() {
    println!(
        "Company OS {VERSION}\n\nUSAGE:\n  companyos open\n  companyos status [--json]\n  companyos doctor [--fix]\n  companyos daemon start|stop|restart|status\n  companyos harness run <id> --workspace <path> [-- <adapter args...>]\n  companyos harness terminal <session-id>\n  companyos harness launch <id> --workspace <path> [args...] [--json]\n  companyos harness attach|events|pause|resume|stop <session-id> [--json]\n  companyos harness input <session-id> <text> [--raw] [--json]\n  companyos migrate install|upgrade|<session-migrate command...>\n  companyos policy validate <file.yaml>\n  companyos adapters list\n  companyos telemetry explain\n  companyos enroll --org <org> --token <token>\n  companyos update\n\nLocal/personal mode is accountless and sends no telemetry by default."
    );
}

fn is_one(args: &[String], value: &str) -> bool {
    args.len() == 1 && args[0] == value
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let paths = DevicePaths::from_environment();
    match args.as_slice() {
        [] => open_desktop(),
        [argument] if argument == "--help" || argument == "-h" => {
            usage();
            ExitCode::SUCCESS
        }
        [command, rest @ ..] if command == "status" => status(&paths, rest),
        [command] if command == "open" => open_desktop(),
        [command, rest @ ..] if command == "doctor" => doctor(&paths, rest),
        [command, rest @ ..] if command == "daemon" => daemon(&paths, rest),
        [command, rest @ ..] if command == "harness" => harness(&paths, rest),
        [command, rest @ ..] if command == "migrate" => migrate(&paths, rest),
        [command, rest @ ..] if command == "policy" => policy(rest),
        [command, rest @ ..] if command == "adapters" => adapters(&paths, rest),
        [command, rest @ ..] if command == "telemetry" => telemetry(&paths, rest),
        [command, rest @ ..] if command == "enroll" => enroll(&paths, rest),
        [command] if command == "update" => update(&paths),
        [command] if command == "login" || command == "logout" || command == "admin" => {
            eprintln!(
                "{command} requires a configured Company OS control-plane endpoint; local mode remains accountless."
            );
            ExitCode::from(2)
        }
        _ => {
            eprintln!("Unknown command. Run `companyos --help`.");
            ExitCode::from(2)
        }
    }
}

fn migrate(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if args.is_empty() || (args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h")) {
        println!(
            "Usage: companyos migrate install|upgrade|<session-migrate command...>\n\nExamples:\n  companyos migrate inspect /path/to/session.jsonl\n  companyos migrate catalog refresh\n  companyos migrate transfer SESSION_UUID --from claude --to codex --cwd \"$PWD\"\n\nThe command runs locally. Transfer requires --from and --to; convert/import require --format and --to."
        );
        return ExitCode::SUCCESS;
    }
    if !args
        .first()
        .is_some_and(|action| matches!(action.as_str(), "install" | "upgrade"))
    {
        let policy = match read_policy(paths) {
            Ok(policy) => policy,
            Err(error) => {
                eprintln!("Policy error: {error}");
                return ExitCode::from(1);
            }
        };
        if let Err(error) = companyos_device::validate_migration_policy(&policy, args) {
            eprintln!("Session migration blocked: {error}");
            return ExitCode::from(1);
        }
    }
    match companyos_device::run_migration_command(args) {
        Ok(status) => match status.code() {
            Some(code) => ExitCode::from(code.clamp(0, u8::MAX as i32) as u8),
            None => ExitCode::from(1),
        },
        Err(error) => {
            eprintln!("Session migration failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn open_desktop() -> ExitCode {
    let configured = env::var_os("COMPANYOS_DESKTOP_BIN");
    let result = if let Some(binary) = configured {
        Command::new(binary)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    } else if cfg!(target_os = "macos") {
        Command::new("open")
            .args(["-a", "Company OS"])
            .spawn()
            .and_then(|mut child| child.wait())
            .and_then(|status| {
                if status.success() {
                    Ok(())
                } else {
                    Err(std::io::Error::other("open returned a failure status"))
                }
            })
    } else {
        Command::new("companyos-desktop")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
    };
    match result {
        Ok(()) => {
            println!("Opening Company OS.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Could not open the Company OS window: {error}");
            ExitCode::from(1)
        }
    }
}

fn status(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if !args.is_empty() && !is_one(args, "--json") {
        eprintln!("Usage: companyos status [--json]");
        return ExitCode::from(2);
    }
    let policy = match read_policy(paths) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("Policy error: {error}");
            return ExitCode::from(1);
        }
    };
    let daemon = probe_daemon(paths, Duration::from_millis(500));
    let device = match read_or_create_device_identity(paths) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("Device identity error: {error}");
            return ExitCode::from(1);
        }
    };
    if is_one(args, "--json") {
        let output = serde_json::json!({
            "version": VERSION,
            "device": device,
            "daemon": daemon,
            "policy": { "telemetry_level": policy.telemetry.level, "sync": policy.sync, "update_channel": policy.update.channel },
            "paths": { "config": paths.config, "data": paths.data, "log": paths.log_path() }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&output).expect("serializable status")
        );
    } else {
        println!("Company OS {VERSION}");
        println!("Device: {} ({})", device.device_id, device.hostname);
        println!(
            "Daemon: {}",
            if daemon.healthy {
                format!("healthy (pid {})", daemon.pid.unwrap_or_default())
            } else {
                "not running".into()
            }
        );
        println!("Policy: {}", paths.policy_path().display());
        println!(
            "Telemetry: {:?} (visible policy setting)",
            policy.telemetry.level
        );
        println!("Update channel: {}", policy.update.channel);
        println!("Logs: {}", paths.log_path().display());
    }
    if daemon.healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn doctor(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if !args.is_empty() && !is_one(args, "--fix") {
        eprintln!("Usage: companyos doctor [--fix]");
        return ExitCode::from(2);
    }
    let report = run_doctor(paths, is_one(args, "--fix"), VERSION);
    println!("Company OS doctor");
    for check in &report.checks {
        let status = match check.severity {
            DoctorSeverity::Ok => "OK",
            DoctorSeverity::Warn => "WARN",
            DoctorSeverity::Error => "ERROR",
        };
        if let Some(id) = check.id.strip_prefix("harness-") {
            println!("harness {id}: {} ({status})", check.detail);
        } else {
            println!("{}: {status} ({})", check.id, check.detail);
        }
    }
    if report.healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn daemon(paths: &DevicePaths, args: &[String]) -> ExitCode {
    let (action, json) = match args {
        [action] => (action.as_str(), false),
        [action, flag] if flag == "--json" => (action.as_str(), true),
        _ => {
            eprintln!("Usage: companyos daemon start|stop|restart|status");
            return ExitCode::from(2);
        }
    };
    let action = match action {
        "start" => DaemonAction::Start,
        "stop" => DaemonAction::Stop,
        "restart" => DaemonAction::Restart,
        "status" => DaemonAction::Status,
        _ => {
            eprintln!("Usage: companyos daemon start|stop|restart|status");
            return ExitCode::from(2);
        }
    };
    match control_daemon(paths, action) {
        Ok(status) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status).expect("serializable daemon status")
                );
            } else {
                println!(
                    "Daemon: {}",
                    if status.healthy {
                        format!("healthy (pid {})", status.pid.unwrap_or_default())
                    } else {
                        "stopped".into()
                    }
                );
            }
            if action == DaemonAction::Status && !status.healthy {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            eprintln!("Daemon {action:?} failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn harness(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if args.first().is_some_and(|action| action == "run") {
        return harness_terminal_run(paths, args);
    }
    if args.first().is_some_and(|action| action == "terminal") {
        return harness_terminal_attach(paths, args);
    }
    let result = match args {
        [action, adapter_id, workspace_flag, workspace, rest @ ..]
            if action == "launch" && workspace_flag == "--workspace" =>
        {
            let json = rest.iter().any(|arg| arg == "--json");
            let extra: Vec<String> = rest
                .iter()
                .filter(|arg| arg.as_str() != "--json")
                .cloned()
                .collect();
            call_daemon(paths, "harness.launch", serde_json::json!({"adapter_id": adapter_id, "workspace": workspace, "args": extra}), Duration::from_secs(5)).map(|value| (value, json))
        }
        [action, session_id, text, rest @ ..] if action == "input" => {
            let json = rest.iter().any(|arg| arg == "--json");
            let raw = rest.iter().any(|arg| arg == "--raw");
            if rest.iter().any(|arg| arg != "--json" && arg != "--raw") {
                return harness_usage();
            }
            // A line of input ends with a newline unless the caller sends raw
            // bytes (a control key, a partial line).
            let mut payload = text.clone();
            if !raw {
                payload.push('\n');
            }
            call_daemon(
                paths,
                "harness.input",
                serde_json::json!({"session_id": session_id, "text": payload}),
                Duration::from_secs(5),
            )
            .map(|value| (value, json))
        }
        [action, session_id, rest @ ..]
            if matches!(
                action.as_str(),
                "attach" | "events" | "pause" | "resume" | "stop"
            ) =>
        {
            let json = rest.iter().any(|arg| arg == "--json");
            if rest.iter().any(|arg| arg != "--json") {
                return harness_usage();
            }
            call_daemon(
                paths,
                &format!("harness.{action}"),
                serde_json::json!({"session_id": session_id}),
                Duration::from_secs(5),
            )
            .map(|value| (value, json))
        }
        _ => return harness_usage(),
    };
    match result {
        Ok((value, json)) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&value).expect("serializable harness result")
                );
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).expect("serializable harness result")
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Harness command failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn harness_usage() -> ExitCode {
    eprintln!(
        "Usage: companyos harness run <id> --workspace <path> [-- <adapter args...>] | companyos harness terminal <session-id> | companyos harness launch <id> --workspace <path> [args...] [--json] | companyos harness attach|events|pause|resume|stop <session-id> [--json] | companyos harness input <session-id> <text> [--raw] [--json]"
    );
    ExitCode::from(2)
}

fn harness_terminal_run(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if args.len() < 4 || args[0] != "run" {
        return harness_usage();
    }
    let adapter_id = &args[1];
    let workspace_flag = &args[2];
    let workspace = &args[3];
    if workspace_flag != "--workspace" {
        return harness_usage();
    }
    let extra = &args[4..];
    let adapter_args = if extra.first().is_some_and(|arg| arg == "--") {
        &extra[1..]
    } else {
        extra
    };
    match run_harness_terminal(paths, adapter_id, workspace, adapter_args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Interactive harness failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn harness_terminal_attach(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if args.len() != 2 || args[0] != "terminal" {
        return harness_usage();
    }
    let session_id = &args[1];
    match attach_harness_terminal(paths, session_id) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Could not attach to harness: {error}");
            ExitCode::from(1)
        }
    }
}

fn policy(args: &[String]) -> ExitCode {
    match args {
        [action, file] if action == "validate" => match fs::read_to_string(file) {
            Ok(contents) => match companyos_device::DevicePolicy::parse_yaml(&contents) {
                Ok(_) => {
                    println!("Policy is valid.");
                    println!(
                        "Accepted but not enforced by this build: {}",
                        companyos_device::DevicePolicy::unenforced_fields().join(", ")
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("Invalid policy: {error}");
                    ExitCode::from(1)
                }
            },
            Err(error) => {
                eprintln!("Could not read {file}: {error}");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("Usage: companyos policy validate <file.yaml>");
            ExitCode::from(2)
        }
    }
}

fn adapters(paths: &DevicePaths, args: &[String]) -> ExitCode {
    let json = args.len() == 2 && args[0] == "list" && args[1] == "--json";
    if !is_one(args, "list") && !json {
        eprintln!("Usage: companyos adapters list [--json]");
        return ExitCode::from(2);
    }
    let policy = match read_policy(paths) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("Policy error: {error}");
            return ExitCode::from(1);
        }
    };
    let path = env::var_os("PATH");
    if json {
        let result: Vec<_> = built_in_adapters().iter().map(|adapter| serde_json::json!({
            "id": adapter.id,
            "display_name": adapter.display_name,
            "attach_protocol": adapter.attach_protocol,
            "allowed": policy.allows_harness(adapter.id),
            "installed": adapter.binary.is_some_and(|binary| companyos_device::executable_on_path(binary, path.as_deref())),
        })).collect();
        println!(
            "{}",
            serde_json::to_string(&result).expect("serializable adapters")
        );
        return ExitCode::SUCCESS;
    }
    for adapter in built_in_adapters() {
        let installed = adapter
            .binary
            .is_some_and(|binary| companyos_device::executable_on_path(binary, path.as_deref()));
        println!(
            "{}\t{}\t{}\t{}",
            adapter.id,
            adapter.display_name,
            adapter.attach_protocol,
            if installed { "installed" } else { "missing" }
        );
    }
    ExitCode::SUCCESS
}

fn telemetry(paths: &DevicePaths, args: &[String]) -> ExitCode {
    if !is_one(args, "explain") {
        eprintln!("Usage: companyos telemetry explain");
        return ExitCode::from(2);
    }
    let policy = match read_policy(paths) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("Policy error: {error}");
            return ExitCode::from(1);
        }
    };
    println!(
        "Telemetry level: {} (policy: {})",
        policy.telemetry.level.as_str(),
        paths.policy_path().display()
    );
    println!(
        "Sink: {}",
        policy
            .telemetry
            .sink
            .as_deref()
            .unwrap_or("none configured")
    );
    println!(
        "Local/personal mode is off by default; a company-managed policy visibly selects off, minimal, standard, or diagnostics."
    );
    println!(
        "Approved event vocabulary: {}",
        approved_telemetry_events().join(", ")
    );
    println!(
        "Rejected attribute categories (an event carrying any of these is refused, not masked): {}",
        rejected_telemetry_terms().join(", ")
    );
    println!(
        "Export: this build ships no telemetry exporter or local queue; no event leaves this device at any level."
    );
    ExitCode::SUCCESS
}

fn update(paths: &DevicePaths) -> ExitCode {
    let channel = fs::read_to_string(paths.update_channel_path())
        .map(|channel| channel.trim().to_string())
        .unwrap_or_else(|_| "not configured".into());
    eprintln!(
        "Self-update is not available in this build; companyos-daemon does not check for releases."
    );
    eprintln!("Configured update channel: {channel}");
    eprintln!(
        "To update, rerun the signed installer (install.sh / install.ps1, or --bundle on an air-gapped device)."
    );
    ExitCode::from(2)
}

fn enroll(paths: &DevicePaths, args: &[String]) -> ExitCode {
    let [org_flag, org, token_flag, token] = args else {
        eprintln!("Usage: companyos enroll --org <org> --token <token>");
        return ExitCode::from(2);
    };
    if org_flag != "--org"
        || token_flag != "--token"
        || org.trim().is_empty()
        || token.trim().is_empty()
        || token.contains(['\r', '\n'])
    {
        eprintln!("Usage: companyos enroll --org <org> --token <token>");
        return ExitCode::from(2);
    }
    let device = match read_or_create_device_identity(paths) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("Device identity error: {error}");
            return ExitCode::from(1);
        }
    };

    // The existing Company OS endpoint authority only accepts an
    // identity-bound daemon credential. It deliberately has no enrollment
    // token-exchange route yet. Do not invent a second fleet authority or
    // write the short-lived token to a local profile.
    let _ = (org, token);
    eprintln!(
        "Managed enrollment is unavailable: this Company OS build has no enrollment-token exchange. No token was stored.\n\nRemaining manual steps:\n  1. Give the Company OS administrator device_id `{}`.\n  2. The administrator must provision an identity-bound daemon credential for that exact device in the Company OS ledger.\n  3. Install the signed managed device profile, then rerun enrollment.\n\nLocal mode remains available and sends no telemetry.",
        device.device_id
    );
    ExitCode::from(1)
}
