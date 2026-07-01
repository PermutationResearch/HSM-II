//! Task worker execution — `execute-worker`, run telemetry, Ralph / Hermes loop.
//!
//! NIF contract: `run_skill/2` → `native_api::run_skill` → `execute_worker_inner`
//! `#[rustler::nif(schedule = "DirtyCpu")]`

use super::*;
use crate::console::ConsoleState;
use sqlx::PgPool;

const RUN_LOG_TAIL_MAX_CHARS: usize = 32_000;

/// Worker completion text appended to `tasks.context_notes` (operator thread).
pub(crate) const WORKER_STIGMERGIC_NOTE_MAX_CHARS: usize = 12_000;

/// Per-iteration `worker reply:` chunk in `task_run_snapshots.log_tail` (operator UI reads this).
pub(crate) const WORKER_LOG_REPLY_MAX_CHARS: usize = 12_000;

fn append_truncated_log_tail(existing: &str, chunk: &str) -> String {
    let s = format!("{existing}{chunk}");
    let n = s.chars().count();
    if n <= RUN_LOG_TAIL_MAX_CHARS {
        return s;
    }
    let drop = n - RUN_LOG_TAIL_MAX_CHARS;
    s.chars().skip(drop).collect()
}

async fn ensure_task_run_snapshot_row(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO task_run_snapshots (task_id, company_id) VALUES ($1, $2)
           ON CONFLICT (task_id) DO NOTHING"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct PostRunTelemetryBody {
    #[serde(default)]
    pub(crate) run_status: Option<String>,
    #[serde(default)]
    pub(crate) tool_calls: Option<i32>,
    #[serde(default)]
    pub(crate) log_append: Option<String>,
    #[serde(default)]
    pub(crate) clear_log: Option<bool>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ExecuteTaskWorkerBody {
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub skill_slug: Option<String>,
    /// Number of Ralph Loop iterations (worker + reviewer cycles).
    /// `0` or absent = single-shot execution (current behaviour).
    /// `1`–`5` = enable Ralph Loop with that many max cycles.
    #[serde(default)]
    pub ralph_iterations: Option<u8>,
    /// Risk level for this task — controls which preflight template is injected.
    /// `"high"` = extended preflight with rollback + confirmation gate.
    /// Absent or any other value = compact preflight (default).
    /// Automatically escalates to extended when `ralph_iterations >= 1`.
    #[serde(default)]
    pub risk_level: Option<String>,
    /// `rlm_repl` (executor REPL + host tools) | `native_hermes` (ReAct agent loop).
    /// Default: `rlm_repl` when executor is up; thin/meta/planning/ralph use ReAct.
    #[serde(default)]
    pub backend: Option<String>,
    /// `worker_lite` | `worker_full` — mechanical tool/budget envelope.
    #[serde(default)]
    pub worker_lane: Option<String>,
}

#[derive(sqlx::FromRow)]
pub(crate) struct ExecuteTaskRow {
    pub(crate) title: String,
    pub(crate) specification: Option<String>,
    pub(crate) checked_out_by: Option<String>,
    pub(crate) owner_persona: Option<String>,
    pub(crate) company_id: Uuid,
    pub(crate) goal_ancestry: serde_json::Value,
    pub(crate) context_notes: serde_json::Value,
    pub(crate) capability_refs: serde_json::Value,
    pub(crate) primary_goal_id: Option<Uuid>,
    pub(crate) parent_task_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct WorkerSkillPromptRow {
    description: Option<String>,
    body: Option<String>,
}

/// Ask-first policy + optional structured elicitation JSON (matches `services/executor` +
/// `services/claude-harness` `waiting_for_interaction` contract).
/// Injected into Company OS **agent-chat** and **execute-worker** prompts.
pub(crate) fn company_os_clarification_policy_markdown() -> &'static str {
    "## Underspecification and operator input\n\n\
     - If the task or message is **underspecified** or you cannot **verify** required facts from tools, workspace, or company context, **do not guess**. Ask **one precise question** naming the missing variable (repository path, thresholds/rubrics, definitions, environments, schemas/data sources, approval boundaries).\n\
     - Avoid vague prompts such as \"any more details?\".\n\
     - When tooling expects a pause for human confirmation (executor / harness flows), you may include compact JSON in your reply: `\"status\":\"waiting_for_interaction\"`, `\"executionId\"`, and `\"interaction\":{\"mode\":\"confirm\",\"message\":\"…\"}` so operators and automation align with the Claude harness elicitation contract.\n\
     - Escalate with `company_task_requires_human` when the blocker is ownership or policy risk, not a missing parameter.\n\n"
}

/// When true (default), inject **retrieval + delegation** instructions alongside
/// `company_worker_exec_identity_markdown`. This is how Company OS approximates
/// “Claude Code reads the repo + uses tools” **without** claude-harness: explicit
/// memory search, file tools, and inter-agent task dispatch. Disable with
/// `HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK=0` for minimal prompts (tests/ablations).
fn company_worker_retrieval_delegation_playbook_enabled() -> bool {
    match std::env::var("HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK") {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            !(t == "0" || t == "false" || t == "no" || t == "off")
        }
        Err(_) => true,
    }
}

/// When true (default), inject the **Supervisor** orchestration contract (plan → route by
/// modality → merge → reflect → HITL when needed). Disable with
/// `HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK=0` for minimal prompts (tests/ablations).
fn company_worker_supervisor_playbook_enabled() -> bool {
    match std::env::var("HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK") {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            !(t == "0" || t == "false" || t == "no" || t == "off")
        }
        Err(_) => true,
    }
}

/// Supervisor-style orchestration for Company OS workers: one policy brain that plans,
/// routes evidence gathering by **data modality**, merges results, reflects, and uses
/// human gates when accuracy or approvals require it. Specialist “agents” here means
/// **lanes of work in the same run** (SQL/RAG/tools), optionally plus explicit
/// `company_create_task` / `spawn-subagents` handoffs — not hidden parallel models.
fn company_os_supervisor_orchestration_markdown() -> &'static str {
    "## Supervisor orchestration (Company OS)\n\n\
     You run a **supervisor + worker** loop in one model turn unless you explicitly hand off (`company_create_task`, \
     `spawn-subagents`). Map your behavior to these **workflow phases** (mental checklist; you may compress in low-stakes turns):\n\n\
     **0. Preflight (mandatory)** — See the **Preflight** section above. \
     Write goal + up to 3 if-then risk responses + abort condition, store in task notes, \
     then act. Skip only for trivial one-line lookups.\n\n\
     **1. Planning (`start` → `planning`)** — Parse the question and in-thread human feedback; decide **routing** \
     (which modalities apply); pull **context** (memory search, task notes, workspace pointers, active skill if any).\n\n\
     **2. Supervision depth (choose implicitly)**\n\
     - **`general_supervisor`** — broad coordination: default for open-ended operator chat, light Q&A, repo work without a domain playbook.\n\
     - **`specific_supervisor`** — deeper, domain-shaped coordination when the **task specification**, **dispatched skill**, \
     or **company context** implies a narrow vertical (e.g. funds, portfolio, comparisons): follow that playbook first; \
     still use structured + unstructured + analytics **lanes** below — your “sub-nodes” are **focus areas within the plan**, \
     not separate hidden agents.\n\n\
     **3. Worker lanes (structured + unstructured + analytics)** — same run; right tools per lane:\n\
     - **Structured / tabular** — SQL or row-shaped APIs (`company_tool_call`, `http_request`, …). Never invent tables or IDs.\n\
     - **Unstructured / narrative** — **`company_memory_search`**, then **`read` / `grep` / `list_directory`** (on-line **RAG**; \
     chunk/embed indexing is an ingestion pipeline).\n\
     - **Analytics / metrics** — deterministic tools; report **method + inputs**.\n\n\
     **4. Human-in-the-loop (two checkpoints)**\n\
     - **`toolcall_userconfirm`** — Before **mutating**, costly, or sensitive tool batches: **propose** the calls (names + intent); \
     use **`waiting_for_interaction`** (`mode: confirm`, clear `message`) or **`company_task_requires_human`** when the harness / policy expects an explicit pause.\n\
     - **`toolresult_userreview`** — After **heavy or ambiguous tool output**: present a **concise digest** of raw results and, \
     when interpretation drives decisions, invite the operator to confirm or correct before you finalize.\n\n\
     **5. `personalize_answers`** — Tailor tone and emphasis to the **persona**, **audience**, and **thread/task** context; \
     keep facts identical to grounded tool output.\n\n\
     **6. `reflection_check` (quality gate)** — Before the final answer: 1–3 bullets on **confidence**, **gaps**, **what would change the answer**, \
     and whether another **HITL** round is needed; fix obvious errors or overclaims.\n\n\
     **7. Merge + deliver** — One coherent answer; if sources disagree, **say so**.\n\n\
     **Memory** — search before claiming institutional facts; **`company_memory_append`** + task notes for durable handoffs.\n\n"
}

/// Retrieval and handoff policy for **execute-worker** (and auto-dispatch) prompts.
/// **Claude harness** does not provide this: it runs `claude -p` on a cwd with optional
/// MCP `execute` — it has no Company OS memory graph; Company OS workers get this block instead.
fn company_worker_retrieval_delegation_playbook_markdown() -> &'static str {
    "## Retrieval, delegation, and collaboration (Company OS — not claude-harness)\n\n\
     **Retrieval (ground before you claim)**\n\
     - **Org / durable facts:** call `company_memory_search` with a focused `q` when the task involves policy, prior decisions, customer or product history, or anything that should live in the **shared memory pool**. \
     If search is empty, say what you tried and what is missing — do not invent institutional memory.\n\
     - **Repository / files:** use native `read` / `list_directory` / `grep` / `bash` on the task workspace (see `thread_workspace_root` when set). This mirrors “Claude Code read the files first” but you must still **cite** what you read when reporting.\n\
     - **Long-horizon recall** also depends on operators **writing** to memory (`company_memory_append`) and DB hybrid search being enabled server-side (`HSM_MEMORY_*` in server env) — you cannot retrieve what was never stored.\n\n\
     **Delegation (when the work is not yours)**\n\
     - If the specification or your **persona/actor** is a poor fit, **do not** silently do the wrong work. Prefer **`company_create_task`** with a clear `specification`, \
     set **`checked_out_by`** or **`owner_persona`** to the right **roster** persona when known, and use **`parent_task_id`** to link a subtask to this task.\n\
     - Use **`company_list_tasks`** to find existing work or the right owner before creating duplicates.\n\
     - **Rule-based multi-agent fan-out** (predefined subagent personas) is triggered by operators or automation via **`POST /api/company/companies/{id}/tasks/{task_id}/spawn-subagents`** — not a hidden model switch. If the operator must run it, say so in your reply.\n\n\
     **Collaboration**\n\
     - Leave **stigmergic trail**: `company_update_task` / notes so the next agent or human sees handoff state.\n\
     - **Append** durable facts for others with `company_memory_append` when the run produces reusable truth.\n\n"
}

/// Markdown injected into every Company OS worker prompt (auto-dispatch and
/// `POST …/execute-worker`). Keeps runtime behavior aligned with the product
/// story: agents can introspect repo/skills/state, prefer propose→human→mutate,
/// and rely on `agent_runs` + telemetry for audit — without implying hidden
/// autopilot for outbound growth.
pub(crate) fn company_worker_exec_identity_markdown(
    actor: &str,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> String {
    company_worker_exec_identity_markdown_with_risk(actor, company_id, task_id, run_id, false)
}

fn company_worker_exec_identity_markdown_with_risk(
    actor: &str,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    high_risk: bool,
) -> String {
    let playbook = if company_worker_retrieval_delegation_playbook_enabled() {
        company_worker_retrieval_delegation_playbook_markdown()
    } else {
        ""
    };
    // Preflight is always injected. Compact (default) for standard tasks;
    // extended for destructive / multi-system / expensive / hard-to-rollback tasks.
    // The Ralph reviewer then verifies actual state after execution — the preflight
    // is for the worker, the reviewer is the ground-truth check.
    let premortem = if high_risk {
        company_ralph::preflight_high_risk()
    } else {
        company_ralph::preflight_compact()
    };
    let supervisor = if company_worker_supervisor_playbook_enabled() {
        company_os_supervisor_orchestration_markdown()
    } else {
        ""
    };
    format!(
        "## Your execution identity\n\n\
         - **Actor (you)**: {actor}\n\
         - **company_id**: {company_id}\n\
         - **task_id**: {task_id}\n\
         - **run_id**: {run_id}\n\n\
         When calling company OS tools always pass `company_id`, `task_id`, and `run_id` \
         explicitly using the values above.\n\n\
         {premortem}\
         {playbook}\
         {supervisor}\
         ## Available company OS tools\n\
         - `company_list_tasks` — see open/in-progress work across the company\n\
         - `company_create_task` — spawn a subtask and optionally assign it to another agent via `checked_out_by`\n\
         - `company_update_task` — change task state (done/blocked/open) or append a stigmergic note\n\
         - `company_memory_search` / `company_memory_append` — shared + private memory pool\n\
         - `company_task_requires_human` — escalate to human inbox when blocked\n\
         - `company_tool_discover` / `company_tool_describe` / `company_tool_call` — tool catalog\n\
         - `company_schema_catalog` / `company_schema_search` / `company_schema_describe` / `company_sql_query` / `company_schema_evolution` — Postgres schema + safe read-only SQL\n\
         - `company_memory_ingest_file` / `company_memory_ingest_web` / `company_memory_list_artifacts` + `company_memory_search` — document sources (NotebookLM-style)\n\
         - `company_persona_sidecar_status` — runtime proof for br/bd/beads, bv, cm/cass, and asupersync; call this before claiming those sidecars are ready, degraded, linked, or unavailable\n\
         - `company_tools_batch` — fan out multiple independent company tool calls in one round-trip (parallel by default)\n\
         - `execute_tools_batch` — fan out multiple **any** registered tools in one round-trip (parallel by default; use for read/grep/memory combos)\n\n\
         ## Task patterns → required tool sequence\n\
         Match the request to the right pattern. These are not optional — operators audit the tool trace.\n\
         - **Create / triage a task** (\"create a task\", \"open a ticket\", \"route this to …\"): call `company_create_task`. \
         Always set `priority` (a *high-priority* / urgent request ⇒ `priority` ≥ 70); set `due_at` whenever the request implies any deadline \
         (\"by Friday\", \"before the deploy\", \"this week\" — resolve it to a concrete ISO timestamp); set `checked_out_by` to the named owner. Do not leave these blank.\n\
         - **Collaborative weekly planning** (\"plan the week with me\", \"what should we focus on this week\"): reply in **prose** with a draft plan; \
         use `company_list_tasks` for context if helpful. **Do not** bulk-call `company_create_task` until the operator confirms which items to file.\n\
         - **Find tools / run a report / \"what can you do\"** (\"find what … tools are available\", \"run the weekly report\"): \
         use `company_tool_discover` to list the catalog, then `company_tool_call` (or `company_tools_batch`) to actually run them. \
         Do **not** substitute `bash` / `find` / `list_directory` for tool discovery — the company tool catalog is the source of truth, and a real `tool_key` from `company_tool_discover` is required (never invent one).\n\
         - **Answer a policy / knowledge question** (\"what is our … policy\", \"how do we …\"): call `company_memory_search` with focused `q`; use `context_key` (e.g. `finance`) or `artifact_type` (`policy_snippet`, `playbook`) when the domain is known. Default retrieval is **summary surface** (`l0_l1`) and **auto path** (short queries → fast FTS). Quote the most relevant passage verbatim — answers without a grounded quote are treated as ungrounded.\n\
         - **Status update / synthesis** (\"top N priorities\", \"summarize current state\"): gather state with `company_list_tasks` (+ memory if relevant), then finalize a ranked, self-contained answer of **at least 200 characters**.\n\
         - **End-to-end workflow** (\"find X, create a task, assign it, leave a note\"): chain the patterns above and close with a `company_update_task` note so the next agent has context.\n\n\
         ## Introspection, self-change, and audit\n\n\
         **Inspect this stack (native tools you already have)**\n\
         - **Repository / source:** `read` / `read_file`, `write`, `edit`, `list_directory`, `grep`, `find`, `bash`, and the **git** tools. \
         When you need several independent reads/searches at once, prefer **`execute_tools_batch`** over serial tool JSON lines (lower latency).\n\
         When the message sets **`thread_workspace_root`**, use it as the root for relative paths (normally the checked-out repo).\n\
         - **Skills & instructions:** `skills_list`, `skill_md_read`, `skill_resource_read` for on-disk Agent Skills; the sections above carry company + task instructions.\n\
         - **Machine / process state (where policy allows):** `environment`, `system_info`, `process_list`, `disk_usage`, …\n\
         - **Company ledger:** use the IDs in **Your execution identity** with the `company_*` tools. This dispatch is tied to **`agent_runs`** (`run_id`); telemetry and tool traces are the **audit trail** operators see.\n\n\
         **Changing behavior or code (recommended → stronger)**\n\
         1. **Propose** — write the plan in your answer; record it with **`company_update_task`** notes or **`company_memory_append`** so another human can review the diff in intent, not only in chat.\n\
         2. **Human gate** — call **`company_task_requires_human`** when approval is needed before risky edits, spend, or customer-visible side effects.\n\
         3. **Mutate directly** — `write` / `edit` / `bash` apply immediately; use when this workspace is *meant* for autonomous coding (sandbox company, CI, etc.). You still leave tool traces — that is **not** a substitute for human judgment when stakes are high.\n\n\
         **Outbound “grow the business” work** (HTTP, webhooks, email, campaigns, ads) only happens when operators wire **explicit tools** \
         (`http_request`, `webhook_send`, browser tools, catalog tools, …) and governance. Core Company OS does **not** ship a secret auto-advertiser; you build that loop deliberately on top.\n\n\
         {policy}",
        premortem = premortem,
        playbook = playbook,
        supervisor = supervisor,
        policy = company_os_clarification_policy_markdown(),
        actor = actor,
        company_id = company_id,
        task_id = task_id,
        run_id = run_id,
    )
}

async fn build_worker_skill_instruction_block(
    pool: &PgPool,
    company_id: Uuid,
    skill_slug: &str,
) -> String {
    let normalized = skill_slug.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "operator-chat" {
        return String::new();
    }

    let skill_row = sqlx::query_as::<_, WorkerSkillPromptRow>(
        r#"SELECT description, body
           FROM company_skills
           WHERE company_id = $1 AND lower(slug) = lower($2)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(skill_slug)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let description = skill_row
        .as_ref()
        .and_then(|r| r.description.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let body = skill_row
        .as_ref()
        .and_then(|r| r.body.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    let mut out = String::new();
    out.push_str("## Skill execution contract\n\n");
    out.push_str(&format!("- Active skill: `{skill_slug}`\n"));
    if !description.is_empty() {
        out.push_str(&format!("- Purpose: {description}\n"));
    }

    match normalized.as_str() {
        "validate-delivery" => {
            out.push_str(
                "\n## Validate-Delivery Execution Protocol\n\n\
                 You are an autonomous delivery validator. \
                 Execute the steps below immediately — **do NOT ask follow-up questions**, \
                 do NOT wait for confirmation, do NOT ask what to explore. \
                 Use whatever evidence is in the workspace and emit a verdict.\n\n\
                 **Step 1 — Orient (always run these first):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - `bash \"git log --oneline -10\"` to see recent commits\n\
                 - `bash \"git status --short\"` to see outstanding changes\n\
                 - Read `Cargo.toml`, `package.json`, or the primary build manifest if present\n\n\
                 **Step 2 — Collect build/test evidence (run at least one):**\n\
                 - If Rust: `bash \"cargo check --message-format short 2>&1 | tail -30\"`\n\
                 - If Node/TS: `bash \"npm run build 2>&1 | tail -30\"` or check `dist/` / `.next/`\n\
                 - Look for test result files: `coverage/`, `test-results/`, `*.test.log`, `.cargo/`\n\
                 - Check CI config: `.github/workflows/` for what gates are expected\n\
                 - Read `tasks/todo.md` or `CHANGELOG` if present to understand scope\n\n\
                 **Tool order (strict):** complete Steps 1–2 with `list_directory` and `bash` before any \
                 `company_memory_search`. Memory search does not substitute for build/git evidence.\n\n\
                 **Step 3 — Emit verdict (required, always last line of your response):**\n\
                 End with exactly one of:\n\
                 - `PASS — <one-line reason citing specific evidence>`\n\
                 - `FAIL — <specific failure: file, test name, or build error>`\n\
                 - `BLOCKED — <what is missing that prevents a verdict>`\n\n\
                 Do not skip Step 3. Prose summaries without PASS/FAIL/BLOCKED are rejected. \
                 If evidence is ambiguous, emit `BLOCKED` with what is missing.\n",
            );
        }
        "orchestrate-review" => {
            out.push_str(
                "\n## Orchestrate-Review Execution Protocol\n\n\
                 You are an autonomous code-review orchestrator. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Gather review artifacts (run all):**\n\
                 - `bash \"git log --oneline -10\"` to see recent commits\n\
                 - `bash \"git diff HEAD~3..HEAD --stat 2>/dev/null | head -40\"` for changed files\n\
                 - `bash \"git status --short\"` for uncommitted changes\n\n\
                 **Step 2 — Inspect top changed areas (run at least two):**\n\
                 - Read the most recently modified source file from Step 1 diff\n\
                 - `bash \"git show HEAD --stat\"` for the most recent commit details\n\
                 - Grep for known risk patterns: `bash \"grep -r 'TODO\\|FIXME\\|unwrap()\\|panic!' src/ --include='*.rs' -l 2>/dev/null | head -8\"`\n\n\
                 **Step 3 — Report findings (required):**\n\
                 List findings ordered by severity. Each finding must cite: file path or commit hash, \
                 what the issue is, and why it blocks (or doesn't block) shipping.\n\
                 End with: `VERDICT: CLEAR` or `VERDICT: BLOCKED — <reason>`\n",
            );
        }
        "repo-intel" => {
            if std::env::var("HSM_CODEGRAPH_ENABLED").ok().as_deref() != Some("0") {
                out.push_str(
                    "\n## Codegraph (pre-indexed)\n\n\
                     If the operator prompt includes a **Pre-indexed codebase (codegraph)** block, \
                     treat it as primary evidence — cite paths from that block. \
                     Use list_directory/grep only to fill gaps; do not re-walk the whole tree.\n",
                );
            }
            out.push_str(
                "\n## Repo-Intel Execution Protocol\n\n\
                 You are an autonomous codebase analyst. \
                 Execute the steps below immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Map the workspace (always run these):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - Read `Cargo.toml` or `package.json` (whichever is present) for project structure\n\
                 - `bash \"git log --oneline -10\"` to see recent activity\n\n\
                 **Step 2 — Collect architecture evidence (run at least two):**\n\
                 - `list_directory` on `src/` to understand module layout\n\
                 - `bash \"wc -l src/**/*.rs 2>/dev/null | tail -5\"` or equivalent for code volume\n\
                 - Read the top-level README or AGENTS.md if present\n\
                 - Grep for key patterns: `bash \"grep -r 'TODO\\|FIXME\\|HACK\\|unwrap()' src/ --include='*.rs' -l 2>/dev/null | head -10\"`\n\n\
                 **Step 3 — Report (required):**\n\
                 Summarize the top 3 architecture risks with specific evidence: file paths, code patterns, or structural issues found in Step 2.\n",
            );
        }
        "osiris-intel" => {
            out.push_str(
                "\n## Osiris OSINT Protocol\n\
                 Only when HSM_OSIRIS_ENABLED=1 and a **OSINT context (osiris)** block is present in the prompt: \
                 use that block as primary evidence. Do not invent sources. \
                 Escalate with company_task_requires_human before sensitive collection.\n",
            );
        }
        "perf-analyzer" => {
            out.push_str(
                "\n## Perf-Analyzer Execution Protocol\n\n\
                 You are an autonomous performance analyst. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Orient (always run these):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - `bash \"git log --oneline -5\"` for recent context\n\
                 - Read `Cargo.toml` or `package.json` to understand the project type\n\n\
                 **Step 2 — Collect performance signals (run at least two):**\n\
                 - Grep for known bottlenecks: `bash \"grep -rn 'unwrap()\\|clone()\\|collect()\\|Vec::new' src/ --include='*.rs' -c 2>/dev/null | sort -t: -k2 -rn | head -10\"`\n\
                 - Check for benchmark/profiling files: `bash \"find . -name '*.bench*' -o -name 'benches' -type d 2>/dev/null | head -5\"`\n\
                 - Look for hot paths: `bash \"grep -rn 'async fn\\|pub fn\\|fn ' src/ --include='*.rs' -l 2>/dev/null | xargs wc -l 2>/dev/null | sort -rn | head -10\"`\n\
                 - Check for any existing perf notes: `bash \"grep -rn 'PERF\\|perf\\|bottleneck\\|slow\\|O(n' src/ --include='*.rs' 2>/dev/null | head -10\"`\n\n\
                 **Step 3 — Report (required):**\n\
                 Identify the top bottleneck with:\n\
                 - The specific file/function/pattern causing the issue\n\
                 - Why it is a bottleneck (algorithmic complexity, I/O, allocation, etc.)\n\
                 - One concrete recommendation to address it\n\
                 End with: `TOP BOTTLENECK: <file:line or module> — <one-line description>`\n",
            );
        }
        "research" => {
            out.push_str(
                "\n## Research Execution Protocol\n\n\
                 You are an autonomous research analyst. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Gather local context (run at least one):**\n\
                 - `list_directory` on `.` to understand the workspace and any existing research notes\n\
                 - Check for relevant files: `bash \"find . -name '*.md' -o -name 'papers*' -o -name 'research*' 2>/dev/null | grep -v node_modules | grep -v target | head -10\"`\n\
                 - Read any existing research or notes files if found\n\n\
                 **Step 2 — Synthesize and report:**\n\
                 Using both your knowledge and any workspace context found, produce a structured brief with:\n\
                 - Current state of the field (3-5 key developments)\n\
                 - Most impactful recent papers or techniques\n\
                 - Practical implications for this codebase\n\
                 End with: `KEY FINDING: <most actionable insight in one sentence>`\n",
            );
        }
        _ => {
            // Generic fallback: any named skill must use at least one tool before answering.
            out.push_str(
                "\nYou must inspect the workspace with at least one real tool call before producing your answer. \
                 Do not answer from memory or assumptions alone.\n",
            );
        }
    }

    if !body.is_empty() {
        let excerpt: String = body.chars().take(1200).collect();
        out.push_str("\n### Skill notes\n");
        out.push_str(&excerpt);
        if body.chars().count() > 1200 {
            out.push_str("\n...[truncated]");
        }
        out.push('\n');
    }

    out.push('\n');
    out
}

fn worker_reply_is_llm_unavailable(reply: &str) -> bool {
    let s = reply.to_ascii_lowercase();
    s.contains("llm unavailable for agentic execution")
        || s.contains("no llm providers configured")
        || s.contains("ollama returned status 404")
}

async fn fetch_open_tasks_for_planning(
    pool: &PgPool,
    company_id: Uuid,
) -> Vec<crate::worker_intent::OpenTaskLine> {
    #[derive(sqlx::FromRow)]
    struct PlanningRow {
        title: String,
        state: String,
        priority: Option<i32>,
    }
    sqlx::query_as::<_, PlanningRow>(
        "SELECT title, state, priority FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC NULLS LAST, updated_at DESC LIMIT 12",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|r| crate::worker_intent::OpenTaskLine {
        title: r.title,
        state: r.state,
        priority: r.priority,
    })
    .collect()
}

/// Assemble the rich company context prefix injected into every execute-worker prompt.
/// Fetches goals, team roster, skills catalog, active assignments, agent memories,
/// sibling task stigmergic notes, and this task's own handoff notes.
pub(crate) async fn build_worker_context_prefix(
    pool: &PgPool,
    task: &ExecuteTaskRow,
    actor: &str,
) -> String {
    let cid = task.company_id;
    let mut out = String::with_capacity(4096);

    // ── Company context markdown ───────────────────────────────────────────────
    if let Ok(Some(md)) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT context_markdown FROM companies WHERE id = $1",
    )
    .bind(cid)
    .fetch_optional(pool)
    .await
    {
        if let Some(md) = md.filter(|s| !s.trim().is_empty()) {
            out.push_str("## Company context\n\n");
            // include first 1500 chars to stay compact
            let truncated: String = md.chars().take(1500).collect();
            out.push_str(&truncated);
            if md.chars().count() > 1500 {
                out.push_str("\n\n*(context continues — see `/company-context` for full text)*");
            }
            out.push_str("\n\n");
        }
    }

    // ── Active RuntimePolicy version ─────────────────────────────────────────
    crate::company_os::runtime_policy_apply::append_active_policy_section(&mut out, pool, cid)
        .await;

    // ── Active goals ──────────────────────────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct GoalBriefRow {
        title: String,
        status: String,
        parent_goal_id: Option<Uuid>,
    }
    if let Ok(goals) = sqlx::query_as::<_, GoalBriefRow>(
        "SELECT title, status, parent_goal_id FROM goals WHERE company_id = $1
         ORDER BY sort_order, created_at LIMIT 20",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !goals.is_empty() {
            out.push_str("## Company goals\n\n");
            for g in &goals {
                let indent = if g.parent_goal_id.is_some() {
                    "  - "
                } else {
                    "- "
                };
                out.push_str(&format!("{indent}[{}] {}\n", g.status, g.title));
            }
            out.push('\n');
        }
    }

    // ── Goal ancestry for this task ────────────────────────────────────────────
    let ancestry = task.goal_ancestry.as_array().cloned().unwrap_or_default();
    if !ancestry.is_empty() {
        out.push_str("## This task's goal chain\n\n");
        for entry in &ancestry {
            if let Some(title) = entry.get("title").and_then(|v| v.as_str()) {
                let status = entry.get("status").and_then(|v| v.as_str()).unwrap_or("?");
                out.push_str(&format!("- [{status}] {title}\n"));
            }
        }
        out.push('\n');
    }

    // ── Team roster + current assignments ─────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct AgentRow {
        name: String,
        role: String,
        title: Option<String>,
    }
    if let Ok(agents) = sqlx::query_as::<_, AgentRow>(
        "SELECT a.name, a.role, a.title
         FROM company_agents a
         WHERE a.company_id = $1 AND a.status = 'active'
         ORDER BY a.sort_order, a.name LIMIT 20",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !agents.is_empty() {
            out.push_str("## Team roster\n\n");
            // Collect agents with their current task assignments
            for ag in &agents {
                let display_title = ag
                    .title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ag.role);
                // check what task this agent currently has checked out
                let current: Option<String> = sqlx::query_scalar(
                    "SELECT title FROM tasks WHERE company_id = $1 AND checked_out_by = $2
                     AND state NOT IN ('done','closed','cancelled') LIMIT 1",
                )
                .bind(cid)
                .bind(&ag.name)
                .fetch_optional(pool)
                .await
                .unwrap_or(None);
                if let Some(task_title) = current {
                    out.push_str(&format!(
                        "- **{}** ({}) — currently working on: *{}*\n",
                        ag.name, display_title, task_title
                    ));
                } else {
                    out.push_str(&format!(
                        "- **{}** ({}) — available\n",
                        ag.name, display_title
                    ));
                }
            }
            out.push('\n');
        }
    }

    // ── Open / in-progress tasks (work-in-flight overview) ────────────────────
    #[derive(sqlx::FromRow)]
    struct TaskSummaryRow {
        title: String,
        state: String,
        owner_persona: Option<String>,
    }
    if let Ok(active) = sqlx::query_as::<_, TaskSummaryRow>(
        "SELECT title, state, owner_persona FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC, updated_at DESC LIMIT 10",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !active.is_empty() {
            out.push_str("## Active task queue\n\n");
            for t in &active {
                let owner = t
                    .owner_persona
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unassigned");
                out.push_str(&format!("- [{}] {} (owner: {})\n", t.state, t.title, owner));
            }
            out.push('\n');
        }
    }

    // ── Available skills catalog ───────────────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct SkillRow {
        slug: String,
        description: String,
    }
    if let Ok(skills) = sqlx::query_as::<_, SkillRow>(
        "SELECT slug, LEFT(description, 120) as description FROM company_skills
         WHERE company_id = $1 ORDER BY slug LIMIT 30",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !skills.is_empty() {
            out.push_str("## Available skills\n\n");
            for sk in &skills {
                let desc = if sk.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(" — {}", sk.description.trim())
                };
                out.push_str(&format!("- `{}`{}\n", sk.slug, desc));
            }
            out.push('\n');
        }
    }

    // ── Linked capability refs for this task ──────────────────────────────────
    let caps = task.capability_refs.as_array().cloned().unwrap_or_default();
    if !caps.is_empty() {
        out.push_str("## Linked resources\n\n");
        for cap in &caps {
            if let Some(obj) = cap.as_object() {
                let kind = obj
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("resource");
                let r = obj.get("ref").and_then(|v| v.as_str()).unwrap_or("");
                out.push_str(&format!("- [{kind}] `{r}`\n"));
            } else if let Some(s) = cap.as_str() {
                out.push_str(&format!("- `{s}`\n"));
            }
        }
        out.push('\n');
    }

    // ── Stigmergic handoff notes on this task ─────────────────────────────────
    let notes = task.context_notes.as_array().cloned().unwrap_or_default();
    if !notes.is_empty() {
        out.push_str("## Handoff notes (stigmergic context)\n\n");
        // Show up to 10 most recent notes (array is ordered oldest-first)
        let start = notes.len().saturating_sub(10);
        for note in &notes[start..] {
            let note_actor = note.get("actor").and_then(|v| v.as_str()).unwrap_or("?");
            let text = note.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let at = note.get("at").and_then(|v| v.as_str()).unwrap_or("");
            out.push_str(&format!("**{}** ({}):\n{}\n\n", note_actor, at, text));
        }
    }

    // ── Sibling / goal-scoped stigmergic notes (predecessor tasks) ────────────
    // Surface completion notes from other tasks under the same goal or parent task
    // so the agent understands what collaborators have already accomplished.
    if let Some(goal_id) = task.primary_goal_id.or(task.parent_task_id) {
        #[derive(sqlx::FromRow)]
        struct SiblingNotesRow {
            title: String,
            context_notes: serde_json::Value,
        }
        if let Ok(siblings) = sqlx::query_as::<_, SiblingNotesRow>(
            "SELECT title, context_notes FROM tasks
             WHERE company_id = $1
               AND primary_goal_id = $2
               AND context_notes != '[]'::jsonb
               AND context_notes != 'null'::jsonb
             ORDER BY updated_at DESC LIMIT 5",
        )
        .bind(cid)
        .bind(goal_id)
        .fetch_all(pool)
        .await
        {
            // Only show siblings that actually have notes
            let siblings_with_notes: Vec<_> = siblings
                .iter()
                .filter(|s| s.context_notes.as_array().is_some_and(|a| !a.is_empty()))
                .collect();
            if !siblings_with_notes.is_empty() {
                out.push_str("## Related task completions (same goal)\n\n");
                for sib in siblings_with_notes {
                    let sib_notes = sib.context_notes.as_array().cloned().unwrap_or_default();
                    // Only show the most recent note from each sibling
                    if let Some(last_note) = sib_notes.last() {
                        let sib_actor = last_note
                            .get("actor")
                            .and_then(|v| v.as_str())
                            .unwrap_or("?");
                        let text = last_note.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        let at = last_note.get("at").and_then(|v| v.as_str()).unwrap_or("");
                        out.push_str(&format!(
                            "**{}** by {} ({}):\n{}\n\n",
                            sib.title, sib_actor, at, text
                        ));
                    }
                }
            }
        }
    }

    // ── Agent memory (this agent's persisted knowledge + shared company memory) ─
    crate::company_os::memory_arbitrator::append_worker_memory_section(&mut out, pool, cid, actor)
        .await;

    out
}

pub(crate) fn truncate_worker_log(s: &str, max_chars: usize) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let out: String = t.chars().take(max_chars).collect();
    if out.chars().count() < t.chars().count() {
        format!("{out}…")
    } else {
        out
    }
}

/// Core execute-worker dispatch — HTTP and future NIF adapters call this.
pub async fn execute_worker_inner(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title, specification, checked_out_by, owner_persona,
                  company_id, goal_ancestry, context_notes, capability_refs,
                  primary_goal_id, parent_task_id
           FROM tasks WHERE id = $1"#,
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(task) = task else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

    let actor = body
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            task.checked_out_by
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "worker-agent-loop".to_string());

    super::http_api::enforce_runtime_budget_stop(pool, task.company_id, &actor).await?;

    let agent_run_profile = super::agents::resolve_run_profile_for_task(
        pool,
        task.company_id,
        &actor,
        task.owner_persona.as_deref(),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let skill_slug = body
        .skill_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "operator-chat".to_string());

    if agent_run_profile
        .adapter_type
        .as_deref()
        .map(|s| s.trim().eq_ignore_ascii_case("external"))
        .unwrap_or(false)
    {
        let external_adapter_config = agent_run_profile.adapter_config.clone();
        let role_instruction_contract = external_adapter_config
            .get("role_instruction_contract")
            .cloned()
            .unwrap_or(Value::Null);
        let desired_skills = external_adapter_config
            .get("skills")
            .or_else(|| {
                external_adapter_config
                    .get("paperclip")
                    .and_then(|paperclip| paperclip.get("skills"))
            })
            .cloned()
            .unwrap_or_else(|| json!([]));
        let local_writeback_auth = json!({
            "required": true,
            "scope": "company_agent",
            "company_id": task.company_id,
            "company_agent_id": agent_run_profile.agent_id,
            "token_source": "company_tenant_jwt_keys"
        });
        let system_context_addon = agent_run_profile.system_context_addon.clone();
        let base_prompt = body.prompt.clone().unwrap_or_else(|| {
            format!(
                "Execute this task through the external runner.\n\nTitle: {}\n\nSpecification:\n{}",
                task.title,
                task.specification
                    .as_deref()
                    .unwrap_or("(no specification)")
            )
        });
        let wake = super::external_adapter::ExternalWakeBody {
            task_id: Some(task_id),
            company_agent_id: agent_run_profile.agent_id,
            external_run_id: None,
            adapter_config: Some(external_adapter_config.clone()),
            actor: Some(actor.clone()),
            prompt: Some(base_prompt),
            context: Some(json!({
                "source": "execute-worker",
                "skill_slug": skill_slug,
                "task_title": task.title,
                "task_specification": task.specification,
                "checked_out_by": task.checked_out_by,
                "owner_persona": task.owner_persona,
                "agent_run_profile": {
                    "resolved": agent_run_profile.resolved,
                    "agent_id": agent_run_profile.agent_id,
                    "matched_as": agent_run_profile.matched_as,
                    "matched_agent_name": agent_run_profile.matched_agent_name,
                    "adapter_type": agent_run_profile.adapter_type,
                },
            })),
            instructions_bundle: Some(json!({
                "schema": "hsm.company_os.external_runner.instructions.v1",
                "role_instruction_contract": role_instruction_contract,
                "system_context_addon": system_context_addon,
                "local_writeback_auth": local_writeback_auth,
            })),
            skills: Some(desired_skills),
        };
        let response = super::external_adapter::dispatch_external_wake(pool, task.company_id, wake)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("external adapter dispatch failed: {e}") })),
                )
            })?;
        return Ok(Json(json!({
            "status": "running",
            "execution_mode": "external_adapter",
            "external_adapter": response,
        })));
    }

    // Create an agent_runs record so tools can reference the run_id and
    // the governance layer has a canonical execution record.
    // No external_run_id to avoid unique-constraint conflicts on re-dispatch.
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs (company_id, task_id, external_system, status)
           VALUES ($1, $2, 'hsm', 'running')
           RETURNING id"#,
    )
    .bind(task.company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("failed to create agent_runs record: {e}") })),
        )
    })?;

    // Build rich company context prefix (goals, team, skills, memories, handoff notes)
    let context_prefix = build_worker_context_prefix(pool, &task, &actor).await;
    let skill_instruction_block =
        build_worker_skill_instruction_block(pool, task.company_id, &skill_slug).await;

    // Assemble the base task instruction
    let base_task = body
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            format!(
                "Execute this task with real tools and return what was done.\n\nTitle: {}\n\nSpecification:\n{}",
                task.title,
                task.specification.as_deref().unwrap_or("(no specification)")
            )
        });

    let operator_meta = crate::worker_intent::is_operator_meta_question(&base_task);
    let operator_planning = crate::worker_intent::is_operator_collaborative_planning(&base_task);
    let worker_lane = super::worker_lane::WorkerLane::parse(body.worker_lane.as_deref());
    let lane_policy = super::worker_lane::worker_lane_policy_markdown(worker_lane);

    // ── Ralph Loop config (resolved before prompt build so high_risk is available) ──
    let ralph_max = body.ralph_iterations.unwrap_or(0).min(5);
    let trace_route = super::trace_router::route_worker_path(
        Some(pool),
        Some(task.company_id),
        &base_task,
        body.risk_level.as_deref(),
        None,
    )
    .await;
    super::trace_router::log_decision(
        pool,
        task.company_id,
        &trace_route,
        Some(task_id),
        Some(run_id),
        body.risk_level.as_deref(),
        "execute-worker",
    )
    .await;

    let explicit_backend = body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let worker_backend =
        if super::trace_router::trace_router_enabled() && explicit_backend.is_none() {
            super::trace_router::backend_from_router_decision(&trace_route)
        } else {
            rlm_repl::resolve_execute_worker_backend(
                body.backend.as_deref(),
                &base_task,
                operator_meta,
                operator_planning,
                ralph_max,
            )
        };
    let task_spec_for_ralph = task
        .specification
        .clone()
        .unwrap_or_else(|| task.title.clone());
    // High-risk when explicitly flagged OR when Ralph is enabled (multi-iteration = consequential)
    let high_risk = body.risk_level.as_deref() == Some("high") || ralph_max > 0;

    // Build the execution identity block so tools can reference company_id / task_id / run_id
    // without relying on environment variables (which are not available inside tokio tasks).
    // high_risk selects the extended preflight template (rollback + confirmation gate).
    let exec_identity = company_worker_exec_identity_markdown_with_risk(
        &actor,
        task.company_id,
        task_id,
        run_id,
        high_risk,
    );

    // Prefix with /agent to always route through the Agent Loop,
    // then inject company context so the agent has full situational awareness.
    let prompt_raw = if context_prefix.is_empty() {
        format!(
            "/agent {lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    } else {
        format!(
            "/agent {context_prefix}{lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    };
    let (_prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
    tracing::info!(
        target: "hsm_typed_controller",
        company_id = %task.company_id,
        task_id = %task_id,
        run_id = %run_id,
        actor = %actor,
        applied = controller_stats.applied,
        original_chars = controller_stats.original_chars,
        reduced_chars = controller_stats.reduced_chars,
        chunk_count = controller_stats.chunk_count,
        kept_chunks = controller_stats.kept_chunks,
        "{}", controller_stats.summary()
    );
    let controller_summary = controller_stats.summary();

    let execution_backend_label = if worker_backend == "rlm_repl" {
        "rlm_repl"
    } else {
        "native_hermes"
    };
    execution_log::append_fire_and_forget(
        pool,
        task_id,
        task.company_id,
        "execution_start",
        &actor,
        json!({
            "backend": execution_backend_label,
            "run_id": run_id,
            "worker_lane": worker_lane.as_str(),
            "lane_audit": super::worker_lane::lane_audit_json(worker_lane),
        }),
    )
    .await;

    let actor_for_response = actor.clone();
    let actor_bg = actor.clone();
    let skill_slug_for_response = skill_slug.clone();
    let run_id_for_response = run_id;
    let st_bg = st.clone();
    let pool_bg = pool.clone();
    let task_company_id = task.company_id;
    let task_title_for_memory = task.title.clone();
    let operator_meta_bg = operator_meta;
    let operator_planning_bg = operator_planning;
    let worker_backend_bg = worker_backend.to_string();
    let worker_lane_bg = worker_lane;
    let prompt_raw_bg = prompt_raw.clone();
    let trace_route_bg = trace_route.clone();
    tokio::spawn(async move {
        let _llm_permit_worker = match st_bg.llm_gateway_run_sem.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                tracing::warn!(target: "hsm_llm_gateway", "execute-worker: LLM concurrency semaphore unavailable");
                let _ = sqlx::query(
                    "UPDATE agent_runs SET status = 'error', finished_at = now() WHERE id = $1",
                )
                .bind(run_id)
                .execute(&pool_bg)
                .await;
                return;
            }
        };

        if operator_planning_bg {
            let snapshot = fetch_open_tasks_for_planning(&pool_bg, task_company_id).await;
            let reply = crate::worker_intent::operator_collaborative_planning_reply(&snapshot);
            let _ = post_task_run_telemetry(
                State(st_bg.clone()),
                Path(task_id),
                Json(PostRunTelemetryBody {
                    run_status: Some("success".to_string()),
                    tool_calls: Some(1),
                    log_append: Some(format!("worker reply: {reply}\n")),
                    clear_log: Some(true),
                }),
            )
            .await;
            let _ = sqlx::query(
                "UPDATE agent_runs SET status = 'success', summary = $2, finished_at = now() WHERE id = $1",
            )
            .bind(run_id)
            .bind(reply.chars().take(4000).collect::<String>())
            .execute(&pool_bg)
            .await;
            let _ = sqlx::query(
                "UPDATE tasks SET state = 'open', updated_at = now() WHERE id = $1 AND state = 'in_progress'",
            )
            .bind(task_id)
            .execute(&pool_bg)
            .await;
            return;
        }

        if operator_meta_bg {
            let reply = crate::worker_intent::operator_capability_reply();
            let _ = post_task_run_telemetry(
                State(st_bg.clone()),
                Path(task_id),
                Json(PostRunTelemetryBody {
                    run_status: Some("success".to_string()),
                    tool_calls: Some(1),
                    log_append: Some(format!("worker reply: {reply}\n")),
                    clear_log: Some(true),
                }),
            )
            .await;
            let _ = sqlx::query(
                "UPDATE agent_runs SET status = 'success', summary = $2, finished_at = now() WHERE id = $1",
            )
            .bind(run_id)
            .bind(reply.chars().take(4000).collect::<String>())
            .execute(&pool_bg)
            .await;
            let _ = sqlx::query(
                "UPDATE tasks SET state = 'open', updated_at = now() WHERE id = $1 AND state = 'in_progress'",
            )
            .bind(task_id)
            .execute(&pool_bg)
            .await;
            return;
        }

        // ── Mark task as in_progress ───────────────────────────────────────────
        let _ = sqlx::query(
            "UPDATE tasks SET state = 'in_progress', updated_at = now() WHERE id = $1 AND state = 'open'",
        )
        .bind(task_id)
        .execute(&pool_bg)
        .await;

        // ── RLM REPL path (executor + host-injected Company OS tools) ─────────
        if worker_backend_bg == "rlm_repl" {
            if rlm_repl::executor_reachable().await {
                let workspace_root = std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().to_string());
                let outcome = rlm_repl::run_execute_worker_rlm(
                    &st_bg,
                    &pool_bg,
                    task_id,
                    task_company_id,
                    run_id,
                    &actor,
                    &prompt_raw_bg,
                    workspace_root,
                    worker_lane_bg,
                )
                .await;
                rlm_repl::finalize_rlm_worker_run(
                    st_bg.clone(),
                    pool_bg.clone(),
                    task_id,
                    task_company_id,
                    run_id,
                    &actor,
                    outcome,
                )
                .await;
                return;
            }
            let _ = post_task_run_telemetry(
                State(st_bg.clone()),
                Path(task_id),
                Json(PostRunTelemetryBody {
                    run_status: Some("running".to_string()),
                    tool_calls: Some(0),
                    log_append: Some(
                        "rlm_repl: executor unreachable — falling back to native_hermes (ReAct)\n"
                            .to_string(),
                    ),
                    clear_log: Some(false),
                }),
            )
            .await;
        }

        let ralph_note = if ralph_max > 0 {
            format!(" ralph_max={}", ralph_max)
        } else {
            String::new()
        };
        let _ = post_task_run_telemetry(
            State(st_bg.clone()),
            Path(task_id),
            Json(PostRunTelemetryBody {
                run_status: Some("running".to_string()),
                tool_calls: Some(0),
                log_append: Some(format!(
                    "worker start actor={} skill={} at={}{}\ncontroller {}\n",
                    actor,
                    skill_slug,
                    Utc::now().to_rfc3339(),
                    ralph_note,
                    controller_summary
                )),
                clear_log: Some(true),
            }),
        )
        .await;

        // ── SFT capture setup (manual execute path) ───────────────────────────
        let sft_cap_manual = if crate::sft::capture_enabled() {
            let cap = crate::sft::SftCapture::new(&actor);
            cap.0.lock().await.task_id = Some(task_id.to_string());
            cap.0.lock().await.run_id = Some(run_id.to_string());
            cap.0.lock().await.company_id = Some(task_company_id.to_string());
            Some(cap)
        } else {
            None
        };

        let start_ms = Utc::now().timestamp_millis();

        // ── Trace writer setup ─────────────────────────────────────────────────
        let context_snapshot = {
            let mut snap = trace_store::build_context_snapshot(
                !context_prefix.is_empty(),
                !skill_instruction_block.is_empty(),
                false,
                false,
                &[&skill_slug],
            );
            if let Some(obj) = snap.as_object_mut() {
                obj.insert(
                    "trace_router".into(),
                    super::trace_router::router_context_json(&trace_route_bg),
                );
            }
            snap
        };
        let skill_snapshot =
            trace_store::load_skill_snapshot(&pool_bg, task_company_id, &skill_slug).await;
        let mut trace_writer = st_bg.company_db.as_ref().map(|p| {
            trace_store::TraceWriter::new(
                p.clone(),
                task_company_id,
                Some(run_id),
                Some(task_id),
                actor.clone(),
                &prompt_raw,
                context_snapshot,
                skill_snapshot,
            )
        });
        if let Some(ref mut tw) = trace_writer {
            tw.record_step(trace_store::TraceStep {
                turn: 0,
                step_kind: "decision".into(),
                tool_name: Some("trace_router".into()),
                input: Some(super::trace_router::router_context_json(&trace_route_bg)),
                output: None,
                latency_ms: None,
            });
        }

        let (_gw_guard, _) = match self::model_gateway::enter_company_llm_scope(
            &pool_bg,
            task_company_id,
            None,
            Some(task_id),
            run_id,
            None,
            Some(actor_bg.as_str()),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(target: "hsm_llm_gateway", error = %e, "execute-worker LLM gateway blocked");
                let _ = post_task_run_telemetry(
                    State(st_bg.clone()),
                    Path(task_id),
                    Json(PostRunTelemetryBody {
                        run_status: Some("error".to_string()),
                        tool_calls: Some(0),
                        log_append: Some(format!("LLM gateway blocked: {e}\n")),
                        clear_log: Some(false),
                    }),
                )
                .await;
                let _ = sqlx::query(
                    "UPDATE agent_runs SET status = 'error', finished_at = now() WHERE id = $1",
                )
                .bind(run_id)
                .execute(&pool_bg)
                .await;
                let _ = super::http_tasks::release_task(
                    State(st_bg),
                    Path(task_id),
                    Json(super::http_tasks::ReleaseBody {
                        actor: actor.clone(),
                    }),
                )
                .await;
                return;
            }
        };

        // ── Ralph Loop or single-shot execution ───────────────────────────────
        // ralph_max == 0  → single-shot (one worker turn, no reviewer)
        // ralph_max >= 1  → worker → reviewer → SHIP/REVISE/BLOCKED, up to ralph_max cycles
        let iterations = if ralph_max == 0 {
            1usize
        } else {
            ralph_max as usize
        };
        let mut current_base_task = base_task.clone();
        let mut run_status = "success".to_string();
        let mut tool_calls: i32 = 0;
        let mut log_append = String::new();
        let mut agent_reply: Option<String> = None;
        let mut trace_turn: i16 = 0;

        // Spawn a background task to update telemetry in real-time as tools execute.
        // This allows the Next.js telemetry poller to see tool_calls > 0 during execution.
        // IMPORTANT: Subscribe BEFORE spawning so no events are missed.
        let live_rx = crate::runtime_control::subscribe_completions();
        let live_tool_counter = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
        let live_counter_clone = live_tool_counter.clone();
        let pool_live = pool_bg.clone();
        let task_id_live = task_id;
        let st_live = st_bg.clone();
        let live_telemetry_handle = tokio::spawn(async move {
            let mut rx = live_rx;
            let mut last_reported = 0i32;
            loop {
                match tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await {
                    Ok(Ok(evt)) => {
                        if evt.ts_ms >= start_ms
                            && (evt.event_type == "tool_start"
                                || evt.event_type == "tool_start_delta")
                        {
                            let cid = sqlx::query_scalar::<_, Uuid>(
                                "SELECT company_id FROM tasks WHERE id = $1",
                            )
                            .bind(task_id_live)
                            .fetch_optional(&pool_live)
                            .await
                            .ok()
                            .flatten();
                            if let Some(company_id) = cid {
                                execution_log::append_fire_and_forget(
                                    &pool_live,
                                    task_id_live,
                                    company_id,
                                    &evt.event_type,
                                    "native_hermes",
                                    serde_json::to_value(&evt).unwrap_or_else(|_| json!({})),
                                )
                                .await;
                            }
                            let new_count = live_counter_clone
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                + 1;
                            if new_count > last_reported {
                                last_reported = new_count;
                                let _ = post_task_run_telemetry(
                                    State(st_live.clone()),
                                    Path(task_id_live),
                                    Json(PostRunTelemetryBody {
                                        run_status: Some("running".to_string()),
                                        tool_calls: Some(new_count),
                                        log_append: None,
                                        clear_log: Some(false),
                                    }),
                                )
                                .await;
                            }
                        }
                    }
                    Ok(Err(_)) => break, // channel closed
                    Err(_) => {
                        // Timeout — check if the main loop has finished
                        // (we'll be aborted when the main task completes)
                        continue;
                    }
                }
            }
        });

        'ralph: for ralph_iter in 0..iterations {
            // Re-subscribe each iteration so we only count this iteration's tool calls.
            let mut rx = crate::runtime_control::subscribe_completions();

            // Build the prompt for this iteration (first iter = original, subsequent = feedback-prefixed)
            let iter_prompt_raw = if context_prefix.is_empty() {
                format!(
                    "/agent {skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{current_base_task}"
                )
            } else {
                format!(
                    "/agent {context_prefix}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{current_base_task}"
                )
            };
            let (iter_prompt, _) = apply_typed_combinator_controller(&iter_prompt_raw);

            // Serialize concurrent cold inits: acquire the permit, initialize, then drop it
            // so the next worker can start initializing while this one executes its task.
            let _init_permit = st_bg.worker_init_sem.acquire().await.ok();
            let init_result = EnhancedPersonalAgent::initialize(&st_bg.home).await;
            drop(_init_permit);

            let (iter_status, iter_tool_calls, iter_log, iter_reply) = match init_result {
                Ok(mut agent) => {
                    agent.sft_capture = sft_cap_manual.clone();
                    super::trace_router::apply_frontier_model_to_agent(&mut agent, &trace_route_bg);

                    let msg = Message {
                        id: format!("task-{task_id}-r{ralph_iter}"),
                        platform: Platform::Web,
                        channel_id: "company-os".to_string(),
                        channel_name: Some("company-os".to_string()),
                        user_id: actor.clone(),
                        user_name: actor.clone(),
                        content: iter_prompt,
                        timestamp: Utc::now(),
                        attachments: Vec::new(),
                        reply_to: None,
                        thread_workspace_root: std::env::current_dir()
                            .ok()
                            .map(|p| p.to_string_lossy().to_string()),
                    };
                    let _company_tool_scope = CompanyToolScopeGuard::enter(
                        task_company_id.to_string(),
                        task_id.to_string(),
                    );
                    let worker_timeout_secs = operator_worker_timeout_secs();
                    match tokio::time::timeout(
                        std::time::Duration::from_secs(worker_timeout_secs),
                        agent.handle_message(msg),
                    )
                    .await
                    {
                        Ok(Ok(reply)) => {
                            let mut log = if ralph_max > 0 {
                                format!(
                                    "[ralph {}/{}] worker reply: {}\n",
                                    ralph_iter + 1,
                                    iterations,
                                    truncate_worker_log(&reply, WORKER_LOG_REPLY_MAX_CHARS)
                                )
                            } else {
                                format!(
                                    "worker reply: {}\n",
                                    truncate_worker_log(&reply, WORKER_LOG_REPLY_MAX_CHARS)
                                )
                            };
                            let mut status = "success".to_string();
                            if worker_reply_is_llm_unavailable(&reply) {
                                status = "error".to_string();
                                log.push_str(
                                    "[gate] worker LLM unavailable; run marked error before task completion.\n",
                                );
                            }
                            if skill_slug.trim().eq_ignore_ascii_case("validate-delivery")
                                && !shipping_verdict_present(&reply)
                            {
                                status = "error".to_string();
                                log.push_str(
                                    "[gate] validate-delivery: missing PASS/FAIL/BLOCKED verdict; \
                                     run marked error (re-run with bash/git evidence + explicit verdict).\n",
                                );
                            }
                            (status, 0i32, log, Some(reply))
                        }
                        Ok(Err(e)) => (
                            "error".to_string(),
                            0i32,
                            format!("worker error: {e}\n"),
                            None,
                        ),
                        Err(_) => (
                            "error".to_string(),
                            0i32,
                            format!("worker timed out after {worker_timeout_secs}s\n"),
                            None,
                        ),
                    }
                }
                Err(e) => (
                    "error".to_string(),
                    0i32,
                    format!("worker init failed: {e}\n"),
                    None,
                ),
            };

            // Drain the broadcast channel for this iteration's tool call events
            loop {
                match rx.try_recv() {
                    Ok(evt) => {
                        if evt.ts_ms >= start_ms {
                            if evt.event_type == "tool_start"
                                || evt.event_type == "tool_start_delta"
                            {
                                tool_calls += 1;
                                if let Some(ref mut tw) = trace_writer {
                                    tw.record_step(trace_store::TraceStep::tool_start(
                                        trace_turn,
                                        evt.tool_name.as_deref().unwrap_or("unknown"),
                                        evt.input.clone(),
                                    ));
                                }
                            } else if evt.event_type == "tool_complete" {
                                if let Some(ref mut tw) = trace_writer {
                                    let msg: String = evt.message.chars().take(2000).collect();
                                    let mut out = serde_json::json!({
                                        "success": evt.success,
                                        "message": msg,
                                    });
                                    if let Some(code) =
                                        trace_store::parse_exit_code_from_tool_message(&evt.message)
                                    {
                                        out["exit_code"] = serde_json::json!(code);
                                    }
                                    if let Some(n) = evt.output_len {
                                        out["output_len"] = serde_json::json!(n);
                                    }
                                    tw.record_step(trace_store::TraceStep::tool_end(
                                        trace_turn,
                                        evt.tool_name.as_deref().unwrap_or("unknown"),
                                        Some(out),
                                        None,
                                    ));
                                }
                                trace_turn = trace_turn.saturating_add(1);
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                    | Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                }
            }

            tool_calls += iter_tool_calls;
            log_append.push_str(&iter_log);
            agent_reply = iter_reply.clone();

            if iter_status != "success" {
                run_status = iter_status;
                break 'ralph;
            }

            // ── Ralph reviewer phase ─────────────────────────────────────────
            // Skip if single-shot mode OR this is the last allowed iteration.
            if ralph_max == 0 || ralph_iter + 1 >= iterations {
                run_status = "success".to_string();
                break 'ralph;
            }

            let reply_text = iter_reply.as_deref().unwrap_or("");
            let verdict = company_ralph::review_worker_output(company_ralph::ReviewContext {
                task_id,
                company_id: task_company_id,
                run_id,
                task_spec: &task_spec_for_ralph,
                worker_reply: reply_text,
                home: &st_bg.home,
                worker_init_sem: &st_bg.worker_init_sem,
            })
            .await;

            match verdict {
                company_ralph::CompanyRalphVerdict::Ship => {
                    tracing::info!(
                        target: "hsm_ralph",
                        task_id = %task_id,
                        iteration = ralph_iter + 1,
                        "Ralph reviewer: SHIP"
                    );
                    log_append.push_str(&format!(
                        "[ralph {}/{}] reviewer: SHIP\n",
                        ralph_iter + 1,
                        iterations
                    ));
                    run_status = "success".to_string();
                    break 'ralph;
                }
                company_ralph::CompanyRalphVerdict::Revise { ref feedback } => {
                    tracing::info!(
                        target: "hsm_ralph",
                        task_id = %task_id,
                        iteration = ralph_iter + 1,
                        feedback = %&feedback[..feedback.len().min(120)],
                        "Ralph reviewer: REVISE"
                    );
                    log_append.push_str(&format!(
                        "[ralph {}/{}] reviewer: REVISE — {}\n",
                        ralph_iter + 1,
                        iterations,
                        &feedback[..feedback.len().min(200)]
                    ));

                    // Persist feedback to context_notes so the next worker iteration
                    // can read it via company_memory_search or the context prefix.
                    let review_note = serde_json::json!({
                        "text": format!("[ralph reviewer iter {}] {}", ralph_iter + 1, feedback),
                        "actor": "ralph-reviewer",
                        "at": Utc::now().to_rfc3339(),
                    });
                    let _ = sqlx::query(
                        "UPDATE tasks SET context_notes = context_notes || $1::jsonb, \
                         updated_at = now() WHERE id = $2",
                    )
                    .bind(serde_json::json!([review_note]))
                    .bind(task_id)
                    .execute(&pool_bg)
                    .await;

                    // Rebuild base_task with feedback so the next iteration addresses it
                    current_base_task = format!(
                        "## Review feedback from previous attempt\n\n\
                         {feedback}\n\n\
                         Address every point above completely before declaring done.\n\n\
                         ---\n\n\
                         {original}",
                        feedback = feedback,
                        original = base_task
                    );
                }
                company_ralph::CompanyRalphVerdict::Blocked { ref reason } => {
                    tracing::warn!(
                        target: "hsm_ralph",
                        task_id = %task_id,
                        iteration = ralph_iter + 1,
                        reason = %reason,
                        "Ralph reviewer: BLOCKED"
                    );
                    log_append.push_str(&format!(
                        "[ralph {}/{}] reviewer: BLOCKED — {}\n",
                        ralph_iter + 1,
                        iterations,
                        reason
                    ));
                    run_status = "error".to_string();

                    // Emit a governance event so operators can see what blocked the task
                    let _ = sqlx::query(
                        r#"INSERT INTO governance_events
                           (company_id, actor, action, subject_type, subject_id, payload, severity)
                           VALUES ($1, $2, 'task_blocked', 'task', $3, $4, 'warning')"#,
                    )
                    .bind(task_company_id)
                    .bind("ralph-reviewer")
                    .bind(task_id.to_string())
                    .bind(serde_json::json!({
                        "reason": reason,
                        "ralph_iteration": ralph_iter + 1,
                        "ralph_max": ralph_max,
                    }))
                    .execute(&pool_bg)
                    .await;

                    break 'ralph;
                }
            }
        } // end 'ralph

        if run_status == "success"
            && skill_slug.trim().eq_ignore_ascii_case("validate-delivery")
            && !shipping_verdict_present(agent_reply.as_deref().unwrap_or(""))
        {
            run_status = "error".to_string();
            log_append.push_str(
                "[gate] validate-delivery: worker finished without PASS/FAIL/BLOCKED verdict\n",
            );
        }

        // Stop the live telemetry updater
        live_telemetry_handle.abort();
        // Merge live counter into tool_calls (in case broadcast drain missed some)
        let live_count = live_tool_counter.load(std::sync::atomic::Ordering::Relaxed);
        if live_count > tool_calls {
            tool_calls = live_count;
        }

        // ── Flush trace to DB ──────────────────────────────────────────────────
        let elapsed_ms = (Utc::now().timestamp_millis() - start_ms) as i32;
        if let Some(tw) = trace_writer {
            let outcome = if run_status == "success" {
                "success"
            } else {
                "error"
            };
            // failure_class will be populated later by record_failure_event; leave null here
            // so the trace record exists immediately without waiting for classification.
            tw.finish(
                outcome,
                None,
                trace_store::RunStats {
                    total_turns: trace_turn,
                    total_tool_calls: tool_calls as i16,
                    total_tokens: None,
                    latency_ms: Some(elapsed_ms),
                },
            )
            .await;
        }

        let _ = post_task_run_telemetry(
            State(st_bg.clone()),
            Path(task_id),
            Json(PostRunTelemetryBody {
                run_status: Some(run_status.clone()),
                tool_calls: Some(tool_calls),
                log_append: Some(log_append),
                clear_log: Some(false),
            }),
        )
        .await;

        // ── SFT capture teardown (manual execute path) ────────────────────────
        if let Some(cap) = sft_cap_manual {
            let trace = cap.finish(&run_status).await;
            let trace_path = st_bg.home.join("memory/sft_traces.jsonl");
            if let Err(e) = crate::sft::write_trace(&trace_path, &trace).await {
                tracing::warn!(target: "hsm_sft", "manual path: failed to write sft trace: {e}");
            }
        }

        // ── Update agent_runs record with terminal status ──────────────────────
        let ar_status = if run_status == "success" {
            "success"
        } else {
            "error"
        };
        let _ = sqlx::query("UPDATE agent_runs SET status = $1, finished_at = now() WHERE id = $2")
            .bind(ar_status)
            .bind(run_id)
            .execute(&pool_bg)
            .await;

        // ── On success: mark task done + append stigmergic completion note ─────
        if run_status == "success" {
            let _ =
                sqlx::query("UPDATE tasks SET state = 'done', updated_at = now() WHERE id = $1")
                    .bind(task_id)
                    .execute(&pool_bg)
                    .await;

            if let Some(reply) = agent_reply {
                let summary = truncate_worker_log(&reply, WORKER_STIGMERGIC_NOTE_MAX_CHARS);
                let note = serde_json::json!({
                    "text": summary,
                    "actor": actor,
                    "at": Utc::now().to_rfc3339(),
                });
                let _ = sqlx::query(
                    "UPDATE tasks SET context_notes = context_notes || $1::jsonb, updated_at = now()
                     WHERE id = $2",
                )
                .bind(serde_json::json!([note]))
                .bind(task_id)
                .execute(&pool_bg)
                .await;

                if crate::company_os::memory_arbitrator::task_memory_auto_promote_enabled() {
                    let mem_title = format!("Task completed: {}", task_title_for_memory);
                    let req = crate::company_os::memory_arbitrator::MemoryWriteRequest::shared_task_completion(
                        task_company_id,
                        task_id,
                        mem_title,
                        summary,
                        actor.clone(),
                    );
                    let _ = crate::company_os::memory_arbitrator::write_memory(&pool_bg, req).await;
                }
            }

            // Emit a governance event so the activity feed reflects the completed work
            let _ = sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, severity)
                   VALUES ($1, $2, 'task_completed', 'task', $3, $4, 'info')"#,
            )
            .bind(task_company_id)
            .bind(&actor)
            .bind(task_id.to_string())
            .bind(serde_json::json!({ "skill": skill_slug }))
            .execute(&pool_bg)
            .await;
        }

        let _ = super::http_tasks::release_task(
            State(st_bg),
            Path(task_id),
            Json(super::http_tasks::ReleaseBody {
                actor: actor.clone(),
            }),
        )
        .await;
    });

    Ok(Json(json!({
        "started": true,
        "task_id": task_id,
        "run_id": run_id_for_response,
        "actor": actor_for_response,
        "skill_slug": skill_slug_for_response,
    })))
}

pub(crate) async fn post_task_run_telemetry(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PostRunTelemetryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let cid: Option<Uuid> = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some(company_id) = cid else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

    if let Some(ref st) = body.run_status {
        if !matches!(st.as_str(), "idle" | "running" | "success" | "error") {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "run_status must be idle|running|success|error" })),
            ));
        }
    }

    ensure_task_run_snapshot_row(pool, company_id, task_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let mut snap = sqlx::query_as::<_, super::http_tasks::TaskRunSnapRow>(
        r#"SELECT task_id, run_status, tool_calls, log_tail, finished_at, updated_at
           FROM task_run_snapshots WHERE task_id = $1"#,
    )
    .bind(task_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if body.clear_log == Some(true) {
        snap.log_tail.clear();
    }
    if let Some(ref app) = body.log_append {
        if !app.is_empty() {
            snap.log_tail = append_truncated_log_tail(&snap.log_tail, app);
        }
    }
    if let Some(tc) = body.tool_calls {
        if tc >= 0 {
            snap.tool_calls = tc;
        }
    }

    let status = body
        .run_status
        .clone()
        .unwrap_or_else(|| snap.run_status.clone());
    let finished_at = if body.run_status.is_some() {
        if status == "success" || status == "error" {
            Some(chrono::Utc::now())
        } else {
            None
        }
    } else {
        snap.finished_at
    };

    let updated = sqlx::query_as::<_, super::http_tasks::TaskRunSnapRow>(
        r#"UPDATE task_run_snapshots SET
             run_status = $2,
             tool_calls = $3,
             log_tail = $4,
             finished_at = $5,
             updated_at = NOW()
           WHERE task_id = $1
           RETURNING task_id, run_status, tool_calls, log_tail, finished_at, updated_at"#,
    )
    .bind(task_id)
    .bind(&status)
    .bind(snap.tool_calls)
    .bind(&snap.log_tail)
    .bind(finished_at)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if matches!(body.run_status.as_deref(), Some("success") | Some("error")) {
        let run_status = body.run_status.as_deref().unwrap_or("error");
        let reputation_query = format!(
            "task_run:{} company:{} status:{} tool_calls:{}",
            task_id, company_id, run_status, updated.tool_calls
        );
        let reputation_score = super::reputation::query_reputation(&reputation_query).await;
        super::reputation::record_reputation_event(
            Some(pool),
            Some(company_id),
            Some(task_id),
            None,
            None,
            "run",
            &task_id.to_string(),
            if run_status == "success" {
                "success"
            } else {
                "failure"
            },
            Some(&reputation_score),
            json!({
                "surface": "task_run_telemetry",
                "run_status": run_status,
                "tool_calls": updated.tool_calls,
            }),
        )
        .await;
        let active_policy = runtime_policy_activation::active_runtime_policy(pool, company_id)
            .await
            .ok()
            .flatten()
            .map(|policy| {
                json!({
                    "id": policy.id,
                    "version": policy.version,
                    "title": policy.title,
                    "source_delta_id": policy.source_delta_id,
                })
            });
        let _ = sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, 'run_telemetry', 'task_run_terminal', 'task', $2, $3, 'info')"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .bind(SqlxJson(json!({
            "run_status": updated.run_status,
            "tool_calls": updated.tool_calls,
            "active_runtime_policy": active_policy,
        })))
        .execute(pool)
        .await;
    }

    Ok(Json(json!({
        "run": {
            "status": updated.run_status,
            "tool_calls": updated.tool_calls,
            "log_tail": updated.log_tail,
            "finished_at": updated.finished_at.map(|d| d.to_rfc3339()),
            "updated_at": updated.updated_at.to_rfc3339(),
        }
    })))
}

pub(crate) async fn post_execute_task_worker(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<ExecuteTaskWorkerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    execute_worker_inner(&st, task_id, body).await
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/tasks/:task_id/execute-worker",
            post(post_execute_task_worker),
        )
        .route(
            "/api/company/tasks/:task_id/run-telemetry",
            post(post_task_run_telemetry),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llm_unavailable_reply_is_terminal_error_signal() {
        assert!(worker_reply_is_llm_unavailable(
            "LLM unavailable for agentic execution after 1 attempt(s) on turn 0"
        ));
        assert!(worker_reply_is_llm_unavailable(
            "Ollama returned status 404 while loading model"
        ));
        assert!(!worker_reply_is_llm_unavailable(
            "Worker completed with PASS and cited bash evidence"
        ));
    }
}
