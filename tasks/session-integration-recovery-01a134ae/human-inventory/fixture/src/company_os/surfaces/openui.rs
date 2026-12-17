//! Native OpenUI compiler bridge. All effects reuse the governed Surface seams.
use super::*;
use std::sync::OnceLock;
use std::{future::Future, process::Stdio};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const COMPILER: &str =
    include_str!("../../../integrations/company-os-openui/dist/server-compiler.js");
const OUTPUT_LIMIT: u64 = 512 * 1024;
const COMPILER_TURN_TIMEOUT: Duration = Duration::from_secs(10);
const COMPILER_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const COMPILER_QUEUE_TIMEOUT: Duration = Duration::from_secs(1);
const COMPILER_CONCURRENCY: usize = 4;
const COMPILER_MAX_TURNS: usize = 64;

#[derive(Clone, Copy)]
struct CompilerBudget {
    max_turns: usize,
    request_timeout: Duration,
}

const fn compiler_budget() -> CompilerBudget {
    CompilerBudget {
        max_turns: COMPILER_MAX_TURNS,
        request_timeout: COMPILER_REQUEST_TIMEOUT,
    }
}

fn compiler_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(COMPILER_CONCURRENCY))
}

async fn with_compiler_slot<T, F, Fut>(
    slots: &tokio::sync::Semaphore,
    queue_timeout: Duration,
    operation: F,
) -> Result<T, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let _slot = tokio::time::timeout(queue_timeout, slots.acquire())
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"OpenUI compiler is busy; retry shortly"})),
            )
        })?
        .map_err(|_| internal("OpenUI compiler capacity is unavailable"))?;
    operation().await
}

async fn with_openui_timeout<T, Fut>(
    timeout: Duration,
    message: &'static str,
    future: Fut,
) -> Result<T, ApiError>
where
    Fut: Future<Output = Result<T, ApiError>>,
{
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| (StatusCode::GATEWAY_TIMEOUT, Json(json!({"error":message}))))?
}

async fn compiler(input: &Value) -> Result<Value, ApiError> {
    with_compiler_slot(compiler_slots(), COMPILER_QUEUE_TIMEOUT, || async move {
        let executable = [
            "/opt/homebrew/bin/node",
            "/usr/local/bin/node",
            "/usr/bin/node",
        ]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"Trusted OpenUI compiler requires Node.js 18 or newer"})),
            )
        })?;
        let payload = serde_json::to_string(
            &serde_json::to_string(input).map_err(|e| internal(e.to_string()))?,
        )
        .map_err(|e| internal(e.to_string()))?;
        let program = format!("{COMPILER}\nmodule.exports.dispatch(JSON.parse({payload})).then(value=>process.stdout.write(JSON.stringify(value))).catch(()=>process.exit(1));\n");
        let mut child = tokio::process::Command::new(executable)
            .arg("-")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| internal(format!("OpenUI compiler unavailable: {e}")))?;
        with_openui_timeout(COMPILER_TURN_TIMEOUT, "OpenUI compilation timed out", async {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| internal("Compiler stdin unavailable"))?;
            stdin
                .write_all(program.as_bytes())
                .await
                .map_err(|e| internal(e.to_string()))?;
            drop(stdin);
            let mut output = Vec::new();
            child
                .stdout
                .take()
                .ok_or_else(|| internal("Compiler stdout unavailable"))?
                .take(OUTPUT_LIMIT + 1)
                .read_to_end(&mut output)
                .await
                .map_err(|e| internal(e.to_string()))?;
            if output.len() as u64 > OUTPUT_LIMIT {
                return Err(internal("Compiler output exceeds budget"));
            }
            if !child
                .wait()
                .await
                .map_err(|e| internal(e.to_string()))?
                .success()
            {
                return Err(internal("OpenUI compiler failed"));
            }
            serde_json::from_slice::<Value>(&output)
                .map_err(|_| internal("Invalid compiler response"))
        })
        .await
    })
    .await
}

/// Validate even callers of the generic event API against the locked source.
/// Bindings are display data; this pure check performs no database reads.
pub(super) async fn validate_interaction(
    content: &SurfaceDraft,
    interaction: &SurfaceInteraction,
) -> Result<(), ApiError> {
    let output = compiler(&json!({"kind":"validate-event","content":content,
        "nodeKey":interaction.node_key,"eventType":interaction.event_type.as_str(),"input":interaction.input})).await?;
    if output.pointer("/result/valid").and_then(Value::as_bool) != Some(true) {
        return Err(bad_request(
            output
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Invalid interactive form input"),
        ));
    }
    Ok(())
}

pub(super) async fn handle(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::super::http_api::VerifiedMutationAdmission>,
    Json(mut request): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    admission.require_company(company_id)?;
    // Compile requests also authenticate a company read principal before any parsing.
    let tx = read_tx(pool(&state)?, company_id, &headers).await?;
    tx.commit().await.map_err(db)?;
    let object = request
        .as_object_mut()
        .ok_or_else(|| bad_request("Expected an object"))?;
    if object
        .get("companyId")
        .is_some_and(|id| id.as_str() != Some(&company_id.to_string()))
    {
        return Err(bad_request("Company identity does not match URL"));
    }
    object.insert("companyId".into(), json!(company_id));
    let budget = compiler_budget();
    with_openui_timeout(
        budget.request_timeout,
        "OpenUI request exceeded its compilation deadline",
        async {
            let mut responses = Vec::new();
            for _ in 0..budget.max_turns {
                let output = compiler(&json!({"request":request,"responses":responses})).await?;
                if let Some(error) = output.get("error") {
                    let status = output
                        .get("status")
                        .and_then(Value::as_u64)
                        .and_then(|s| StatusCode::from_u16(s as u16).ok())
                        .unwrap_or(StatusCode::BAD_REQUEST);
                    return Err((status, Json(json!({"error":error}))));
                }
                if let Some(result) = output.get("result") {
                    return Ok(Json(result.clone()));
                }
                let call = output
                    .get("call")
                    .ok_or_else(|| internal("Invalid compiler backend call"))?;
                let result = backend(&state, company_id, &headers, &admission, call).await?;
                responses.push(json!({"call":call,"result":result}));
            }
            Err(bad_request("Visual exceeds backend request budget"))
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        },
        task::{Context, Poll},
    };

    #[tokio::test]
    async fn compiler_slot_rejects_busy_work_without_starting_it() {
        let slots = tokio::sync::Semaphore::new(1);
        let held = slots.acquire().await.expect("local slot");
        let started = Arc::new(AtomicBool::new(false));
        let result = with_compiler_slot(&slots, Duration::from_millis(10), {
            let started = Arc::clone(&started);
            move || async move {
                started.store(true, Ordering::SeqCst);
                Ok::<_, ApiError>(json!({"unexpected":true}))
            }
        })
        .await;
        assert_eq!(
            result.expect_err("held slot must reject").0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(!started.load(Ordering::SeqCst));
        drop(held);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn compiler_slot_awaits_owned_work_and_releases_after_completion() {
        let slots = tokio::sync::Semaphore::new(1);
        let completed = Arc::new(AtomicUsize::new(0));
        let result = with_compiler_slot(&slots, Duration::from_millis(10), {
            let completed = Arc::clone(&completed);
            move || async move {
                tokio::task::yield_now().await;
                completed.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ApiError>(json!({"done":true}))
            }
        })
        .await
        .expect("owned compiler work");
        assert_eq!(result["done"], true);
        assert_eq!(completed.load(Ordering::SeqCst), 1);
        assert_eq!(slots.available_permits(), 1);
    }

    struct PendingDrop(Arc<AtomicBool>);

    impl Future for PendingDrop {
        type Output = Result<(), ApiError>;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            Poll::Pending
        }
    }

    impl Drop for PendingDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn compiler_timeout_drops_owned_work() {
        let dropped = Arc::new(AtomicBool::new(false));
        let result = with_openui_timeout(
            Duration::from_millis(10),
            "test compiler deadline",
            PendingDrop(Arc::clone(&dropped)),
        )
        .await;
        assert_eq!(
            result.expect_err("pending work must time out").0,
            StatusCode::GATEWAY_TIMEOUT
        );
        assert!(dropped.load(Ordering::SeqCst));
    }
}

async fn backend(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::super::http_api::VerifiedMutationAdmission,
    call: &Value,
) -> Result<Value, ApiError> {
    let method = call.get("method").and_then(Value::as_str).unwrap_or("");
    let path: Vec<String> =
        serde_json::from_value(call.get("path").cloned().unwrap_or(Value::Null))
            .map_err(|_| internal("Invalid compiler path"))?;
    if path.len() < 3 || path[0] != "companies" || path[1] != company_id.to_string() {
        return Err(internal("Compiler requested unauthorized company"));
    }
    let segments: Vec<&str> = path[2..].iter().map(String::as_str).collect();
    let id = |text: &str| Uuid::parse_str(text).map_err(|_| bad_request("Invalid record identity"));
    let body = || {
        call.get("body")
            .cloned()
            .ok_or_else(|| bad_request("Missing mutation body"))
    };
    match (method, segments.as_slice()) {
        ("GET", ["surfaces"]) => Ok(json!(
            list_surfaces(
                State(state.clone()),
                Path(company_id),
                Query(ListQuery::default()),
                headers.clone()
            )
            .await?
            .0
        )),
        ("GET", ["surfaces", surface]) => Ok(json!(
            get_surface(
                State(state.clone()),
                Path((company_id, id(surface)?)),
                headers.clone()
            )
            .await?
            .0
        )),
        ("GET", ["surfaces", surface, "input-state"]) => Ok(get_surface_input_state(
            State(state.clone()),
            Path((company_id, id(surface)?)),
            headers.clone(),
        )
        .await?
        .0),
        ("POST", ["surfaces"]) => {
            let body = serde_json::from_value(body()?).map_err(|e| bad_request(e.to_string()))?;
            Ok(json!(
                create_surface(
                    State(state.clone()),
                    Path(company_id),
                    headers.clone(),
                    Extension(admission.clone()),
                    Json(body)
                )
                .await?
                .1
                 .0
            ))
        }
        ("POST", ["surfaces", surface, "events"]) => {
            let body = serde_json::from_value(body()?).map_err(|e| bad_request(e.to_string()))?;
            Ok(post_surface_event(
                State(state.clone()),
                Path((company_id, id(surface)?)),
                headers.clone(),
                Extension(admission.clone()),
                Json(body),
            )
            .await?
            .0)
        }
        ("GET", [kind @ ("tasks" | "memory"), record]) => {
            let mut tx = read_tx(pool(state)?, company_id, headers).await?;
            let query = if *kind == "tasks" {
                "SELECT jsonb_build_object('title',title,'state',state,'priority',priority,'owner_persona',owner_persona) FROM tasks WHERE company_id=$1 AND id=$2"
            } else {
                "SELECT jsonb_build_object('title',title,'body',body,'scope',scope) FROM company_memory_entries WHERE company_id=$1 AND id=$2"
            };
            let value: Option<Value> = sqlx::query_scalar(query)
                .bind(company_id)
                .bind(id(record)?)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            let value = value.ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"Grounded record not found"})),
                )
            })?;
            Ok(if *kind == "memory" {
                json!({"entry":value})
            } else {
                value
            })
        }
        _ => Err(internal("Compiler requested unsupported backend operation")),
    }
}
