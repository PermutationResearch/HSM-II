use anti_rust_slop::{format_human, rule_definitions, run, LockedMode, RunOptions, SystemExecutor};
use serde::Serialize;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = r"anti-rust-slop — evidence-backed Rust quality gates

USAGE:
  cargo anti-rust-slop check [OPTIONS]
  cargo-anti-rust-slop check [OPTIONS]
  cargo-anti-rust-slop list-rules [--format human|json]

CHECK OPTIONS:
  --manifest-path PATH  Target Cargo.toml or its directory (default: Cargo.toml)
  --policy PATH         Policy file (default: policy.toml beside this executable's source)
  --profile NAME        Policy profile: fast, local, or ci (default: local)
  --format FORMAT       human or json (default: human)
  --dry-run             Print evidence with every command marked not_run
  --fail-fast           Skip later checks after the first gate failure
  --locked              Require an unchanged Cargo.lock
  --no-locked           Never pass --locked
  -h, --help            Show this help
  -V, --version         Show the version
";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OutputFormat {
    Human,
    Json,
}

struct ParsedCheck {
    options: RunOptions,
    output_format: OutputFormat,
}

fn main() -> ExitCode {
    match try_main() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("anti-rust-slop: {error}");
            ExitCode::from(2)
        }
    }
}

fn try_main() -> Result<ExitCode, String> {
    let mut arguments = env::args().skip(1).collect::<Vec<_>>();
    if arguments
        .first()
        .is_some_and(|value| value == "anti-rust-slop")
    {
        arguments.remove(0);
    }
    if arguments.is_empty() {
        arguments.push("check".to_owned());
    }
    if matches!(arguments.first().map(String::as_str), Some("-h" | "--help")) {
        print!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(
        arguments.first().map(String::as_str),
        Some("-V" | "--version")
    ) {
        println!("anti-rust-slop {}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }

    let command = arguments.remove(0);
    match command.as_str() {
        "check" => run_check(&arguments),
        "list-rules" => list_rules(&arguments),
        "help" => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command {other:?}\n\n{HELP}")),
    }
}

fn run_check(arguments: &[String]) -> Result<ExitCode, String> {
    if arguments
        .first()
        .is_some_and(|argument| matches!(argument.as_str(), "-h" | "--help"))
    {
        print!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let parsed = parse_check(arguments)?;
    let report = run(&parsed.options, &SystemExecutor).map_err(|error| error.to_string())?;
    match parsed.output_format {
        OutputFormat::Human => print!("{}", format_human(&report)),
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .map_err(|error| format!("could not serialize report: {error}"))?
        ),
    }
    if report.gate_passed || report.dry_run {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::FAILURE)
    }
}

fn parse_check(arguments: &[String]) -> Result<ParsedCheck, String> {
    let mut manifest_path = PathBuf::from("Cargo.toml");
    let mut policy_path = None;
    let mut profile = "local".to_owned();
    let mut locked = LockedMode::Auto;
    let mut dry_run = false;
    let mut fail_fast = false;
    let mut output_format = OutputFormat::Human;
    let mut index = 0;

    while index < arguments.len() {
        match arguments[index].as_str() {
            "--manifest-path" => {
                manifest_path = next_path(arguments, &mut index, "--manifest-path")?;
            }
            "--policy" => {
                policy_path = Some(next_path(arguments, &mut index, "--policy")?);
            }
            "--profile" => profile = next_value(arguments, &mut index, "--profile")?,
            "--format" => {
                output_format =
                    parse_output_format(&next_value(arguments, &mut index, "--format")?)?;
            }
            "--dry-run" => dry_run = true,
            "--fail-fast" => fail_fast = true,
            "--locked" => locked = LockedMode::Always,
            "--no-locked" => locked = LockedMode::Never,
            "-h" | "--help" => unreachable!("help is handled before option parsing"),
            unknown => return Err(format!("unknown check option {unknown:?}")),
        }
        index += 1;
    }

    Ok(ParsedCheck {
        options: RunOptions {
            manifest_path,
            policy_path,
            profile,
            locked,
            dry_run,
            fail_fast,
        },
        output_format,
    })
}

fn list_rules(arguments: &[String]) -> Result<ExitCode, String> {
    let mut output_format = OutputFormat::Human;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--format" => {
                output_format =
                    parse_output_format(&next_value(arguments, &mut index, "--format")?)?;
            }
            unknown => return Err(format!("unknown list-rules option {unknown:?}")),
        }
        index += 1;
    }
    let rules = rule_definitions();
    match output_format {
        OutputFormat::Human => {
            for rule in rules {
                println!("{}\t{}\t{}", rule.id, rule.title, rule.rationale);
            }
        }
        OutputFormat::Json => print_json(&rules)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn print_json(value: &impl Serialize) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value)
            .map_err(|error| format!("could not serialize JSON: {error}"))?
    );
    Ok(())
}

fn parse_output_format(value: &str) -> Result<OutputFormat, String> {
    match value {
        "human" => Ok(OutputFormat::Human),
        "json" => Ok(OutputFormat::Json),
        _ => Err(format!("unsupported output format {value:?}")),
    }
}

fn next_path(arguments: &[String], index: &mut usize, option: &str) -> Result<PathBuf, String> {
    next_value(arguments, index, option).map(PathBuf::from)
}

fn next_value(arguments: &[String], index: &mut usize, option: &str) -> Result<String, String> {
    *index += 1;
    arguments
        .get(*index)
        .cloned()
        .ok_or_else(|| format!("{option} requires a value"))
}
