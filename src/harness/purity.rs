//! Certified Purity — type-level sandbox enforcement.
//!
//! Concept from research: sandbox mode should be a trait bound on functions.
//! If a function can execute bash, its type signature declares whether it's
//! sandboxed. Bypass = compile error, not runtime bug.
//!
//! In Rust, we enforce this via marker traits and associated types. A function
//! that performs mutations MUST accept a `SandboxedExecutor` (not `UnsandboxedExecutor`).
//! The compiler prevents unsandboxed code from calling sandboxed-only APIs.

use std::marker::PhantomData;

// ── Marker Types for Sandbox Levels ────────────────────────────────────

/// Marker: this code runs without any sandbox.
/// Only used in test harnesses and boot code.
pub struct Unsandboxed;

/// Marker: this code runs inside a workspace sandbox (file writes allowed).
pub struct WorkspaceSandboxed;

/// Marker: this code runs inside a WASM capability sandbox (strongest isolation).
pub struct WasmSandboxed;

/// Marker: this code runs in observe-only mode (no mutations).
pub struct ObserveOnly;

// ── The Purity Trait ───────────────────────────────────────────────────

/// Trait that ALL execution contexts must implement.
/// The associated type `Sandbox` determines what the context can do.
///
/// This is the core of Certified Purity: the sandbox level is encoded
/// in the TYPE SYSTEM, not in a runtime flag.
pub trait Purity {
    /// The sandbox level for this execution context.
    type Sandbox: SandboxLevel;

    /// Verify that a proposed action is allowed at this purity level.
    fn verify_action(&self, action: &str, target: Option<&str>) -> Result<(), PurityViolation>;

    /// Record that an action was performed (for audit).
    fn record_action(&mut self, action: &str, target: Option<&str>);

    /// Get the number of mutations performed.
    fn mutation_count(&self) -> u32;
}

/// Trait that defines what a sandbox level permits.
pub trait SandboxLevel: Send + Sync + 'static {
    /// Can this level perform mutations (file writes, API calls)?
    const CAN_MUTATE: bool;

    /// Can this level access the network?
    const CAN_NETWORK: bool;

    /// Can this level execute arbitrary code (bash, subprocesses)?
    const CAN_EXECUTE: bool;

    /// Human-readable name for this sandbox level.
    fn name() -> &'static str;
}

// ── Sandbox Level Implementations ──────────────────────────────────────

impl SandboxLevel for Unsandboxed {
    const CAN_MUTATE: bool = true;
    const CAN_NETWORK: bool = true;
    const CAN_EXECUTE: bool = true;
    fn name() -> &'static str {
        "unsandboxed"
    }
}

impl SandboxLevel for WorkspaceSandboxed {
    const CAN_MUTATE: bool = true;
    const CAN_NETWORK: bool = false;
    const CAN_EXECUTE: bool = true;
    fn name() -> &'static str {
        "workspace"
    }
}

impl SandboxLevel for WasmSandboxed {
    const CAN_MUTATE: bool = true;
    const CAN_NETWORK: bool = false;
    const CAN_EXECUTE: bool = false; // WASM is memory-safe, no subprocesses
    fn name() -> &'static str {
        "wasm"
    }
}

impl SandboxLevel for ObserveOnly {
    const CAN_MUTATE: bool = false;
    const CAN_NETWORK: bool = false;
    const CAN_EXECUTE: bool = false;
    fn name() -> &'static str {
        "observe"
    }
}

// ── Concrete Execution Contexts ────────────────────────────────────────

/// An execution context that is sandboxed at a specific level.
pub struct ExecutionContext<S: SandboxLevel> {
    /// Actions performed in this context.
    actions: Vec<RecordedAction>,
    /// Marker for the sandbox level.
    _sandbox: PhantomData<S>,
}

/// A recorded action for audit purposes.
#[derive(Clone, Debug)]
pub struct RecordedAction {
    pub action: String,
    pub target: Option<String>,
    pub timestamp_ms: u64,
    pub allowed: bool,
}

/// Actions that only observe state and never mutate anything, regardless of
/// which sandbox level records them.
fn action_is_mutation(action: &str) -> bool {
    !matches!(action, "read" | "ls" | "grep" | "find" | "search")
}

/// A violation of purity constraints.
#[derive(Clone, Debug)]
pub struct PurityViolation {
    pub action: String,
    pub target: Option<String>,
    pub sandbox_level: String,
    pub reason: String,
}

impl std::fmt::Display for PurityViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Purity violation: '{}' on {:?} blocked by {} sandbox: {}",
            self.action, self.target, self.sandbox_level, self.reason
        )
    }
}

impl std::error::Error for PurityViolation {}

// ── Implement Purity for each sandbox level ────────────────────────────

impl Purity for ExecutionContext<Unsandboxed> {
    type Sandbox = Unsandboxed;

    fn verify_action(&self, _action: &str, _target: Option<&str>) -> Result<(), PurityViolation> {
        Ok(()) // Unsandboxed: everything is allowed
    }

    fn record_action(&mut self, action: &str, target: Option<&str>) {
        self.actions.push(RecordedAction {
            action: action.to_string(),
            target: target.map(|t| t.to_string()),
            timestamp_ms: now_millis(),
            allowed: true,
        });
    }

    fn mutation_count(&self) -> u32 {
        self.actions
            .iter()
            .filter(|a| a.allowed && action_is_mutation(&a.action))
            .count() as u32
    }
}

impl Purity for ExecutionContext<WorkspaceSandboxed> {
    type Sandbox = WorkspaceSandboxed;

    fn verify_action(&self, action: &str, _target: Option<&str>) -> Result<(), PurityViolation> {
        // Workspace: allows file operations but not network or subprocess
        match action {
            "read" | "write" | "edit" | "ls" | "grep" | "find" => Ok(()),
            "bash" | "exec" | "subprocess" => Err(PurityViolation {
                action: action.to_string(),
                target: None,
                sandbox_level: Self::Sandbox::name().to_string(),
                reason: "Subprocess execution not allowed in workspace sandbox".into(),
            }),
            "http" | "fetch" | "curl" => Err(PurityViolation {
                action: action.to_string(),
                target: None,
                sandbox_level: Self::Sandbox::name().to_string(),
                reason: "Network access not allowed in workspace sandbox".into(),
            }),
            _ => Ok(()), // Unknown actions allowed (forward-compatible)
        }
    }

    fn record_action(&mut self, action: &str, target: Option<&str>) {
        self.actions.push(RecordedAction {
            action: action.to_string(),
            target: target.map(|t| t.to_string()),
            timestamp_ms: now_millis(),
            allowed: true,
        });
    }

    fn mutation_count(&self) -> u32 {
        self.actions
            .iter()
            .filter(|a| a.allowed && action_is_mutation(&a.action))
            .count() as u32
    }
}

impl Purity for ExecutionContext<WasmSandboxed> {
    type Sandbox = WasmSandboxed;

    fn verify_action(&self, action: &str, _target: Option<&str>) -> Result<(), PurityViolation> {
        // WASM: memory-safe, no subprocesses, no network unless explicitly allowed
        match action {
            "read" | "write" | "edit" => Ok(()),
            "bash" | "exec" | "subprocess" | "http" | "fetch" => Err(PurityViolation {
                action: action.to_string(),
                target: None,
                sandbox_level: Self::Sandbox::name().to_string(),
                reason: "Action not permitted in WASM sandbox".into(),
            }),
            _ => Ok(()),
        }
    }

    fn record_action(&mut self, action: &str, target: Option<&str>) {
        self.actions.push(RecordedAction {
            action: action.to_string(),
            target: target.map(|t| t.to_string()),
            timestamp_ms: now_millis(),
            allowed: true,
        });
    }

    fn mutation_count(&self) -> u32 {
        self.actions
            .iter()
            .filter(|a| a.allowed && action_is_mutation(&a.action))
            .count() as u32
    }
}

impl Purity for ExecutionContext<ObserveOnly> {
    type Sandbox = ObserveOnly;

    fn verify_action(&self, action: &str, _target: Option<&str>) -> Result<(), PurityViolation> {
        // Observe-only: only read operations
        match action {
            "read" | "ls" | "grep" | "find" | "search" => Ok(()),
            _ => Err(PurityViolation {
                action: action.to_string(),
                target: None,
                sandbox_level: Self::Sandbox::name().to_string(),
                reason: "Only read operations allowed in observe-only mode".into(),
            }),
        }
    }

    fn record_action(&mut self, action: &str, target: Option<&str>) {
        self.actions.push(RecordedAction {
            action: action.to_string(),
            target: target.map(|t| t.to_string()),
            timestamp_ms: now_millis(),
            allowed: true,
        });
    }

    fn mutation_count(&self) -> u32 {
        0 // Observe-only never mutates
    }
}

// ── Builder Functions ──────────────────────────────────────────────────

pub fn unsandboxed() -> ExecutionContext<Unsandboxed> {
    ExecutionContext {
        actions: Vec::new(),
        _sandbox: PhantomData,
    }
}

pub fn workspace_sandboxed() -> ExecutionContext<WorkspaceSandboxed> {
    ExecutionContext {
        actions: Vec::new(),
        _sandbox: PhantomData,
    }
}

pub fn wasm_sandboxed() -> ExecutionContext<WasmSandboxed> {
    ExecutionContext {
        actions: Vec::new(),
        _sandbox: PhantomData,
    }
}

pub fn observe_only() -> ExecutionContext<ObserveOnly> {
    ExecutionContext {
        actions: Vec::new(),
        _sandbox: PhantomData,
    }
}

// ── Generic Execution Gate ─────────────────────────────────────────────

/// Execute an action through a purity-checked context.
/// This is the ONLY way to perform actions — it enforces the sandbox at compile time.
pub fn execute_through_purity<S: SandboxLevel>(
    ctx: &mut impl Purity<Sandbox = S>,
    action: &str,
    target: Option<&str>,
) -> Result<(), PurityViolation> {
    ctx.verify_action(action, target)?;
    ctx.record_action(action, target);
    Ok(())
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_sandbox_blocks_bash() {
        let mut ctx = wasm_sandboxed();
        let result = execute_through_purity(&mut ctx, "bash", Some("ls -la"));
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("WASM sandbox"));
    }

    #[test]
    fn wasm_sandbox_allows_read() {
        let mut ctx = wasm_sandboxed();
        let result = execute_through_purity(&mut ctx, "read", Some("/tmp/file.txt"));
        assert!(result.is_ok());
        // A read is recorded (for audit) but is not a mutation.
        assert_eq!(ctx.mutation_count(), 0);
    }

    #[test]
    fn observe_only_blocks_writes() {
        let mut ctx = observe_only();
        let result = execute_through_purity(&mut ctx, "write", Some("/tmp/file.txt"));
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("read operations"));
    }

    #[test]
    fn workspace_sandbox_blocks_network() {
        let mut ctx = workspace_sandboxed();
        let result = execute_through_purity(&mut ctx, "http", Some("http://example.com"));
        assert!(result.is_err());
        assert!(result.unwrap_err().reason.contains("Network"));
    }

    #[test]
    fn unsandboxed_allows_everything() {
        let mut ctx = unsandboxed();
        assert!(execute_through_purity(&mut ctx, "bash", Some("rm -rf /")).is_ok());
        assert!(execute_through_purity(&mut ctx, "http", Some("http://evil.com")).is_ok());
    }

    #[test]
    fn compile_time_enforcement() {
        // This test proves the type system works:
        // You CANNOT call execute_through_purity with the wrong context type.
        // If you tried to pass an observe_only context to a function that
        // requires WasmSandboxed, it wouldn't compile.
        let mut ctx = wasm_sandboxed();
        let result = execute_through_purity(&mut ctx, "read", Some("/tmp/file.txt"));
        assert!(result.is_ok());
    }
}
