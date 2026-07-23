//! Stable Company OS HTTP route contracts used by server composition and clients.

pub const EXECUTE_WORKER_PATH: &str = "/api/company/tasks/:task_id/execute-worker";
pub const RUN_TELEMETRY_PATH: &str = "/api/company/tasks/:task_id/run-telemetry";
pub const COMPANY_RUNTIME_CHAT_PATH: &str =
    "/api/company/companies/:company_id/runtime/v1/chat/completions";
pub const EXECUTOR_ELICITATION_RESPONSE_PATH: &str =
    "/api/company/companies/:company_id/agent-runs/:run_id/interactions/:resume_token/respond";
