use std::sync::Arc;

use tokio::sync::oneshot;

use hyper_stigmergy::{HyperStigmergicMorphogenesis, RooDb};

use crate::PlanStep;

// Used by async tasks (RooDB, bincode I/O) to send results back to the
// main TUI loop without clobbering the chat stream.
pub(crate) enum BgEvent {
    Log(String),
    WorldLoaded {
        world: Box<HyperStigmergicMorphogenesis>,
        source: &'static str,
    },
    SaveComplete {
        bincode_ok: bool,
        db_snapshot_id: Option<u64>,
        errors: Vec<String>,
    },
    RooDbConnected(Arc<RooDb>),
    QueryResult {
        sql: String,
        rows: Vec<Vec<String>>,
        headers: Vec<String>,
    },
    WebChat {
        text: String,
        model: Option<String>,
        resp_tx: Option<oneshot::Sender<()>>,
    },
    WebCommand {
        cmd: String,
        resp_tx: oneshot::Sender<String>,
    },
    CouncilRequest {
        question: String,
        mode: String,
    },
    CouncilSynthesis {
        question: String,
        synthesis: String,
        confidence: f64,
        citations: Vec<(u64, u32)>,
        coverage: f64,
        plan_text: String,
        plan_steps: Vec<PlanStep>,
    },
    CouncilFinished {
        mode: String,
        success: bool,
    },
    CodeAgent {
        query: String,
        model: String,
    },
    OptimizeRequest {
        body: serde_json::Value,
    },
    PlanOptimize {
        step_index: usize,
    },
    CodeAgentFinished {
        success: bool,
    },
    CodeAgentQuality {
        query: String,
        quality_score: f64,
    },
    OptimizedRolePrompts {
        prompts: Vec<(String, String)>,
    },
    InjectMessage {
        sender: u64,
        target: String,
        kind: String,
        content: String,
    },
    CodeAgentSessionStart {
        session_id: String,
        query: String,
        model: String,
        working_dir: String,
    },
    CodeAgentSessionMessage {
        session_id: String,
        turn: i32,
        role: String,
        content: String,
        has_tool_calls: bool,
    },
    CodeAgentSessionToolCall {
        session_id: String,
        turn: i32,
        tool_name: String,
        args: serde_json::Value,
        result: Option<String>,
        error: Option<String>,
        duration_ms: u64,
        file_path: Option<String>,
    },
    CodeAgentSessionComplete {
        session_id: String,
        final_response: Option<String>,
        quality_score: Option<f64>,
        turn_count: i32,
        error: Option<String>,
    },
    VisualExplainer {
        diagram_type: String,
        title: String,
        content: String,
        data: Option<serde_json::Value>,
        open_browser: bool,
    },
    PlanWorkflow {
        step_index: usize,
    },
    SkillCurate {
        action: String,
        body: serde_json::Value,
        resp_tx: oneshot::Sender<String>,
    },
    HireComplete {
        hire_id: String,
        status: String,
        outcome_score: f64,
        completed_at: u64,
    },
    DspyOptimize {
        signature_name: Option<String>,
        resp_tx: oneshot::Sender<String>,
    },
    DspyTraceLogged {
        signature_name: String,
        score: f64,
    },
}
