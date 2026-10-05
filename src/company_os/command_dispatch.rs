//! Host-side adapter for the typed operational command plane.
//!
//! Every in-process Company OS surface (the HTTP API, and through it the MCP
//! server, SDKs, ACP broker tools, and sandboxed workers) dispatches governed
//! registry operations through this one function. It composes
//! `company_os_command_runner::Dispatcher` with the Postgres `CommandLedger`
//! from `company_os_core::command_ledger`; it does not add policy of its own.
//! Identity arrives already admitted by the caller (handler-owned mutation
//! admission); the ledger decides whether an approval reference is authority.

use anyhow::Context as _;
use axum::http::StatusCode;
use company_os_command_runner::{
    CommandContext, CommandResult, CommandStatus, Dispatcher, OperationSelector, PostgresLedger,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub(crate) const COMMAND_DISPATCH_SCHEMA: &str = "hsm.company_os.command_dispatch.v1";
pub(crate) const GOVERNED_RECEIPT_ACTION: &str = "company_os_command_dispatched";
pub(crate) const GOVERNED_RECEIPT_SUBJECT_TYPE: &str = "company_command_execution";

/// Surfaces a caller may label itself as. Labels are provenance for receipts,
/// never authority: the admitted principal is the same on every surface.
pub(crate) const SURFACES: &[&str] = &["api", "mcp", "sdk", "acp", "worker", "console", "cli"];
pub(crate) const DEFAULT_SURFACE: &str = "api";
const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 4096;
const MAX_OPERATION_BYTES: usize = 160;
/// Bounded stdout/stderr echoed back to the caller. The receipt carries the
/// digest of the full output; the ledger never stores raw output.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct HostDispatchRequest {
    pub(crate) company_id: Uuid,
    /// The admitted principal from mutation admission, never a body claim.
    pub(crate) actor: String,
    pub(crate) surface: String,
    pub(crate) operation: String,
    pub(crate) args: Vec<String>,
    pub(crate) idempotency_key: Option<String>,
    pub(crate) approval_reference: Option<Uuid>,
    pub(crate) task_id: Option<Uuid>,
    pub(crate) run_id: Option<Uuid>,
}

pub(crate) fn validate_surface(surface: Option<&str>) -> Result<String, String> {
    let surface = surface.map(str::trim).filter(|value| !value.is_empty());
    match surface {
        None => Ok(DEFAULT_SURFACE.to_owned()),
        Some(value) if SURFACES.contains(&value) => Ok(value.to_owned()),
        Some(value) => Err(format!(
            "surface {value:?} is not one of {}",
            SURFACES.join(", ")
        )),
    }
}

pub(crate) fn validate_operation(operation: &str) -> Result<String, String> {
    let operation = operation.trim();
    if operation.is_empty() {
        return Err("operation is required".into());
    }
    if operation.len() > MAX_OPERATION_BYTES {
        return Err(format!("operation exceeds {MAX_OPERATION_BYTES} bytes"));
    }
    if !operation
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("operation must be a semantic id such as company_os.pack.validate".into());
    }
    Ok(operation.to_owned())
}

pub(crate) fn validate_args(args: &[String]) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err(format!("at most {MAX_ARGS} arguments are accepted"));
    }
    for (index, arg) in args.iter().enumerate() {
        if arg.len() > MAX_ARG_BYTES {
            return Err(format!("argument {index} exceeds {MAX_ARG_BYTES} bytes"));
        }
        if arg.contains('\0') {
            return Err(format!("argument {index} contains a NUL byte"));
        }
    }
    Ok(())
}

/// Resolve and run one registry operation against the Company OS ledger.
///
/// The runner is synchronous (it supervises a child process), so it runs on
/// the blocking pool while the ledger borrows this runtime's handle for its
/// Postgres calls. Registry validation happens per dispatch: a stale or
/// unregistered operation is refused before anything executes.
pub(crate) async fn dispatch_governed_command(
    pool: PgPool,
    request: HostDispatchRequest,
) -> anyhow::Result<CommandResult> {
    let root = super::canonical_promotion::repo_root()
        .context("command registry root could not be resolved")?;
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let dispatcher = Dispatcher::load(&root)?;
        let ledger = PostgresLedger::with_handle(pool, handle);
        let context = CommandContext {
            surface: request.surface,
            task_id: request.task_id,
            run_id: request.run_id,
            company_id: Some(request.company_id),
            actor: Some(request.actor),
            approval_reference: request.approval_reference,
            idempotency_key: request.idempotency_key,
        };
        dispatcher.dispatch(
            ledger,
            &OperationSelector::Operation(request.operation),
            &request.args,
            context,
        )
    })
    .await
    .context("command dispatch task join")?
}

/// HTTP status for a receipted outcome. Only outcomes the command plane
/// itself produced map here; infrastructure failures are 5xx at the handler.
pub(crate) fn http_status_for(status: CommandStatus) -> StatusCode {
    match status {
        CommandStatus::Succeeded | CommandStatus::Replayed => StatusCode::OK,
        CommandStatus::Refused | CommandStatus::ReconciliationRequired => StatusCode::CONFLICT,
        CommandStatus::Failed | CommandStatus::TimedOut | CommandStatus::Cancelled => {
            StatusCode::BAD_GATEWAY
        }
    }
}

pub(crate) fn bounded_text(bytes: &[u8]) -> Value {
    let truncated = bytes.len() > MAX_OUTPUT_BYTES;
    let shown = if truncated {
        &bytes[..MAX_OUTPUT_BYTES]
    } else {
        bytes
    };
    json!({
        "text": String::from_utf8_lossy(shown),
        "bytes": bytes.len(),
        "truncated": truncated,
    })
}

/// The caller-facing response. `receipt` is the exact document the ledger
/// recorded; `status` is duplicated at the top level so envelope consumers
/// (MCP presentation, SDK callers) can derive an outcome without parsing it.
pub(crate) fn dispatch_response(company_id: Uuid, result: &CommandResult) -> Value {
    json!({
        "schema": COMMAND_DISPATCH_SCHEMA,
        "companyId": company_id,
        "status": result.receipt.status.as_str(),
        "executionId": result.receipt.execution_id,
        "commandId": result.receipt.command_id,
        "commandVersion": result.receipt.command_version,
        "exitStatus": result.output.exit_status,
        "stdout": bounded_text(&result.output.stdout),
        "stderr": bounded_text(&result.output.stderr),
        "receipt": result.receipt,
    })
}

/// What the governed ledger keeps about a dispatch: the receipt and the
/// surface, never raw output.
pub(crate) fn governed_receipt_payload(request_surface: &str, result: &CommandResult) -> Value {
    json!({
        "schema": COMMAND_DISPATCH_SCHEMA,
        "surface": request_surface,
        "status": result.receipt.status.as_str(),
        "receipt": result.receipt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_are_labels_from_a_closed_set() {
        assert_eq!(validate_surface(None).unwrap(), "api");
        assert_eq!(validate_surface(Some(" mcp ")).unwrap(), "mcp");
        assert!(validate_surface(Some("root")).is_err());
    }

    #[test]
    fn operations_and_arguments_are_bounded() {
        assert_eq!(
            validate_operation(" company_os.pack.validate ").unwrap(),
            "company_os.pack.validate"
        );
        assert!(validate_operation("").is_err());
        assert!(validate_operation("rm -rf /").is_err());
        assert!(validate_operation(&"a".repeat(161)).is_err());
        assert!(validate_args(&vec!["ok".into(); 64]).is_ok());
        assert!(validate_args(&vec!["ok".into(); 65]).is_err());
        assert!(validate_args(&["bad\0arg".to_string()]).is_err());
        assert!(validate_args(&["x".repeat(4097)]).is_err());
    }

    #[test]
    fn outcomes_map_to_http_status_without_hiding_refusals() {
        assert_eq!(http_status_for(CommandStatus::Succeeded), StatusCode::OK);
        assert_eq!(http_status_for(CommandStatus::Replayed), StatusCode::OK);
        assert_eq!(
            http_status_for(CommandStatus::Refused),
            StatusCode::CONFLICT
        );
        assert_eq!(
            http_status_for(CommandStatus::ReconciliationRequired),
            StatusCode::CONFLICT
        );
        assert_eq!(
            http_status_for(CommandStatus::Failed),
            StatusCode::BAD_GATEWAY
        );
        assert_eq!(
            http_status_for(CommandStatus::TimedOut),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn output_is_bounded_and_marked_truncated() {
        let small = bounded_text(b"hello");
        assert_eq!(small["text"], "hello");
        assert_eq!(small["truncated"], false);
        let big = bounded_text(&vec![b'x'; MAX_OUTPUT_BYTES + 10]);
        assert_eq!(big["truncated"], true);
        assert_eq!(big["bytes"], MAX_OUTPUT_BYTES + 10);
        assert_eq!(big["text"].as_str().unwrap().len(), MAX_OUTPUT_BYTES);
    }
}
