use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use company_os_command_runner::{
    CommandContext, CommandLedger, CommandResult, CommandStatus, Dispatcher, FileLedger,
    OperationSelector, PostgresLedger,
};
use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(
    name = "company-os-command-runner",
    about = "Canonical typed command admission, execution, and receipt runner"
)]
struct Cli {
    #[command(subcommand)]
    command: RunnerCommand,
}

#[derive(Debug, Subcommand)]
enum RunnerCommand {
    /// Resolve a typed operation from the registry and execute its target.
    Dispatch(DispatchArgs),
}

#[derive(Debug, Args)]
struct DispatchArgs {
    /// Stable typed operation id. If omitted, the legacy path and first
    /// argument select an operation from the registry.
    #[arg(long)]
    operation: Option<String>,
    /// Compatibility path whose operation is being migrated.
    #[arg(long, default_value = "scripts/company-os-pack")]
    legacy_path: String,
    /// Override the repository command registry path.
    #[arg(long)]
    registry: Option<PathBuf>,
    /// Override the directory receiving one immutable JSON receipt per run
    /// when the Company OS database is not configured.
    #[arg(long)]
    receipt_dir: Option<PathBuf>,
    /// Arguments for the compatibility operation. The runner prepends the
    /// registry-declared typed argv prefix and never invokes a shell.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("company-os-command-runner: {error:#}");
        std::process::exit(70);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        RunnerCommand::Dispatch(args) => dispatch(args),
    }
}

fn dispatch(args: DispatchArgs) -> Result<()> {
    let root = repository_root()?;
    let registry_path = args
        .registry
        .unwrap_or_else(|| root.join("config/company-os-command-registry.v1.json"));
    let dispatcher = Dispatcher::load_registry(&root, &registry_path)?;
    let selector = match args.operation {
        Some(operation_id) => OperationSelector::Operation(operation_id),
        None => OperationSelector::LegacyPath(args.legacy_path),
    };
    let context = command_context_from_environment()?;

    // The Company OS ledger is the authority when the host configured it. The
    // file ledger is only for an unconfigured local checkout and has no
    // approvals authority, so approval-gated operations refuse there.
    let result = match PostgresLedger::connect_configured()? {
        Some(ledger) => execute(&dispatcher, ledger, &selector, &args.args, context)?,
        None => {
            let receipt_dir = args.receipt_dir.unwrap_or_else(|| {
                env::var_os("HSM_COMMAND_RECEIPT_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| root.join("runs/command-receipts"))
            });
            let ledger = FileLedger::new(receipt_dir)?;
            execute(&dispatcher, ledger, &selector, &args.args, context)?
        }
    };

    if !result.output.streamed {
        let mut stdout = io::stdout().lock();
        stdout.write_all(&result.output.stdout)?;
        stdout.flush()?;
        drop(stdout);
        let mut stderr = io::stderr().lock();
        stderr.write_all(&result.output.stderr)?;
        stderr.flush()?;
        drop(stderr);
    }

    match result.receipt.status {
        CommandStatus::Succeeded | CommandStatus::Replayed => Ok(()),
        CommandStatus::Refused => {
            eprintln!(
                "command refused; receipt={} reason={}",
                result.receipt.execution_id,
                result.receipt.error.as_deref().unwrap_or("policy refusal")
            );
            std::process::exit(78);
        }
        CommandStatus::TimedOut => {
            eprintln!("command timed out; receipt={}", result.receipt.execution_id);
            std::process::exit(124);
        }
        CommandStatus::ReconciliationRequired => {
            eprintln!(
                "command requires reconciliation; receipt={} reason={}",
                result.receipt.execution_id,
                result
                    .receipt
                    .error
                    .as_deref()
                    .unwrap_or("ambiguous outcome")
            );
            std::process::exit(result.output.exit_status.unwrap_or(1));
        }
        CommandStatus::Failed | CommandStatus::Cancelled => {
            eprintln!(
                "command failed; receipt={} reason={}",
                result.receipt.execution_id,
                result.receipt.error.as_deref().unwrap_or("command failure")
            );
            std::process::exit(result.output.exit_status.unwrap_or(1));
        }
    }
}

fn execute<L: CommandLedger>(
    dispatcher: &Dispatcher,
    ledger: L,
    selector: &OperationSelector,
    args: &[String],
    context: CommandContext,
) -> Result<CommandResult> {
    dispatcher.dispatch(ledger, selector, args, context)
}

/// Environment values are references and labels, never authority: the ledger
/// decides whether an approval reference admits this exact command input.
fn command_context_from_environment() -> Result<CommandContext> {
    Ok(CommandContext {
        surface: env::var("HSM_COMMAND_SURFACE").unwrap_or_else(|_| "cli".into()),
        task_id: optional_uuid("HSM_TASK_ID")?,
        run_id: optional_uuid("HSM_RUN_ID")?,
        company_id: optional_uuid("HSM_COMPANY_ID")?,
        actor: env::var("HSM_COMMAND_ACTOR")
            .ok()
            .filter(|value| !value.trim().is_empty()),
        approval_reference: optional_uuid("HSM_COMMAND_APPROVAL_ID")?,
        idempotency_key: env::var("HSM_COMMAND_IDEMPOTENCY_KEY").ok(),
    })
}

fn optional_uuid(name: &str) -> Result<Option<Uuid>> {
    match env::var(name) {
        Ok(value) => Ok(Some(
            Uuid::parse_str(&value).with_context(|| format!("{name} must be a UUID"))?,
        )),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {name}")),
    }
}

fn repository_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .context("repository root must exist")
}
