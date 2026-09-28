use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use clap::Parser;
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::sync::RwLock;

use hyper_stigmergy::optimize_anything::evaluator::{Evaluator, LlmJudgeEvaluator};
use hyper_stigmergy::optimize_anything::{
    Artifact, OptimizationConfig, OptimizationMode, OptimizationSession,
};

use hyper_stigmergy::{
    ApplyActionRequest, ApplyActionResponse, BidSubmission, DecisionResult, GrpoReward,
    GrpoUpdateRequest, TickResponse,
};

const HTTP_TIMEOUT_SECS: u64 = 10;
const MAX_DAEMON_JSON_BYTES: usize = 1024 * 1024;
/// Bound memory used by bids waiting for a decision.
const MAX_PENDING_BIDS: usize = 1_000;
/// Bound the size of each bid so the count limit also gives a useful memory bound.
const MAX_BID_JSON_BYTES: usize = 64 * 1024;
/// Avoid both tokio's zero-period panic and a tight background loop when an
/// operator accidentally configures a zero/sub-second interval.
const MIN_BACKGROUND_INTERVAL_MS: u64 = 1_000;

#[derive(Parser, Debug)]
#[command(name = "conductord", about = "HSM-II Conductor Service")]
struct Args {
    #[arg(
        long,
        default_value = "127.0.0.1:9001",
        help = "Loopback socket address; non-loopback binds are rejected"
    )]
    bind: String,
    #[arg(long, default_value = "http://127.0.0.1:8787")]
    hypergraph_url: String,
    #[arg(long)]
    auto_interval_ms: Option<u64>,
    #[arg(long, default_value_t = 0.7)]
    softmax_temperature: f64,
    #[arg(long, default_value_t = false)]
    llm_scorer: bool,
    #[arg(
        long,
        default_value = "hf.co/DavidAU/OpenAi-GPT-oss-20b-HERETIC-uncensored-NEO-Imatrix-gguf:IQ4_NL"
    )]
    llm_scorer_model: String,
    #[arg(long, default_value_t = false)]
    optimize_role_prompts: bool,
    #[arg(long, default_value_t = 300000)]
    optimize_interval_ms: u64,
    #[arg(long, default_value_t = 6)]
    optimize_max_iterations: usize,
    #[arg(long, default_value_t = 4)]
    optimize_population: usize,
    #[arg(
        long,
        default_value = "hf.co/DavidAU/OpenAi-GPT-oss-20b-HERETIC-uncensored-NEO-Imatrix-gguf:IQ4_NL"
    )]
    optimize_model: String,
}

#[derive(Clone)]
struct AppState {
    bids: Arc<RwLock<Vec<BidSubmission>>>,
    hypergraph_url: String,
    client: reqwest::Client,
    softmax_temperature: f64,
    llm_scorer: bool,
    llm_scorer_model: String,
    optimize_interval_ms: u64,
    optimize_max_iterations: usize,
    optimize_population: usize,
    optimize_model: String,
}

#[derive(serde::Deserialize)]
struct DecideRequest {
    #[serde(default)]
    tick_after: bool,
    #[serde(default)]
    tick_if_empty: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    // Respect OLLAMA_MODEL env var: when set, it overrides the model name in
    // effect for --llm-scorer-model/--optimize-model, including values the
    // caller passed explicitly on the CLI, not just their unset defaults.
    let resolve = |cli_val: &str| -> String {
        match std::env::var("OLLAMA_MODEL") {
            Ok(m) if !m.is_empty() && m != "auto" => m,
            _ => cli_val.to_string(),
        }
    };

    let state = AppState {
        bids: Arc::new(RwLock::new(Vec::new())),
        hypergraph_url: args.hypergraph_url.clone(),
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        softmax_temperature: if args.softmax_temperature.is_finite() {
            args.softmax_temperature.max(0.001)
        } else {
            0.7
        },
        llm_scorer: args.llm_scorer,
        llm_scorer_model: resolve(&args.llm_scorer_model),
        optimize_interval_ms: args.optimize_interval_ms,
        optimize_max_iterations: args.optimize_max_iterations,
        optimize_population: args.optimize_population,
        optimize_model: resolve(&args.optimize_model),
    };

    if let Some(interval_ms) = args.auto_interval_ms {
        spawn_auto_loop(state.clone(), interval_ms);
    }
    if args.optimize_role_prompts {
        spawn_role_optimizer(state.clone());
    }

    let app = Router::new()
        .route(
            "/submit_bid",
            post(submit_bid).layer(DefaultBodyLimit::max(MAX_BID_JSON_BYTES)),
        )
        .route("/bids", get(list_bids))
        .route("/decide", post(decide))
        .route("/status", get(status))
        .with_state(state);

    let addr: SocketAddr = args.bind.parse()?;
    anyhow::ensure!(
        addr.ip().is_loopback(),
        "conductord only accepts loopback bind addresses"
    );
    println!("conductord listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

fn spawn_auto_loop(state: AppState, interval_ms: u64) {
    tokio::spawn(async move {
        // tokio::time::interval panics on a zero-duration period; floor to a
        // second so `--auto-interval-ms 0` can't silently kill this detached
        // task or create a tight loop.
        let mut ticker = tokio::time::interval(Duration::from_millis(
            interval_ms.max(MIN_BACKGROUND_INTERVAL_MS),
        ));
        loop {
            ticker.tick().await;
            let _ = decide_internal(&state, true, true).await;
        }
    });
}

fn spawn_role_optimizer(state: AppState) {
    tokio::spawn(async move {
        // Same zero/sub-second floor as spawn_auto_loop.
        let mut ticker = tokio::time::interval(Duration::from_millis(
            state.optimize_interval_ms.max(MIN_BACKGROUND_INTERVAL_MS),
        ));
        loop {
            ticker.tick().await;
            if let Err(err) = optimize_role_prompts(&state).await {
                eprintln!("role optimizer error: {err}");
            }
        }
    });
}

async fn submit_bid(
    State(state): State<AppState>,
    Json(bid): Json<BidSubmission>,
) -> Result<Json<()>, StatusCode> {
    let mut bids = state.bids.write().await;
    if bids.len() >= MAX_PENDING_BIDS {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    bids.push(bid);
    Ok(Json(()))
}

async fn list_bids(State(state): State<AppState>) -> Json<Vec<BidSubmission>> {
    let bids = state.bids.read().await;
    Json(bids.clone())
}

async fn status(State(state): State<AppState>) -> Json<usize> {
    let bids = state.bids.read().await;
    Json(bids.len())
}

async fn decide(
    State(state): State<AppState>,
    Json(req): Json<DecideRequest>,
) -> Json<DecisionResult> {
    let result = decide_internal(&state, req.tick_after, req.tick_if_empty).await;
    Json(result)
}

async fn decide_internal(
    state: &AppState,
    tick_after: bool,
    tick_if_empty: bool,
) -> DecisionResult {
    let bids = {
        let mut guard = state.bids.write().await;
        std::mem::take(&mut *guard)
    };

    if bids.is_empty() {
        if tick_if_empty {
            let ticked = match tick_world(state).await {
                Ok(_) => true,
                Err(err) => {
                    eprintln!("tick_world failed (tick_if_empty): {err}");
                    false
                }
            };
            return DecisionResult {
                chosen: None,
                snapshot: None,
                ticked,
            };
        }
        return DecisionResult {
            chosen: None,
            snapshot: None,
            ticked: false,
        };
    }

    let chosen = select_bid(
        &bids,
        state.softmax_temperature,
        state.llm_scorer,
        &state.llm_scorer_model,
    )
    .await;
    let best = chosen.unwrap_or_else(|| bids[0].clone());

    // Report `chosen` only when the action actually applied; otherwise the
    // caller would be told a bid was applied when it was not.
    let (chosen, snapshot, observed_reward) = match apply_action(state, &best).await {
        Ok(resp) => {
            let reward = resp
                .previous_snapshot
                .as_ref()
                .map(|before| observed_coherence_reward(before.coherence, resp.snapshot.coherence));
            (Some(best.clone()), Some(resp.snapshot), reward)
        }
        Err(err) => {
            eprintln!("apply_action failed for agent {}: {err}", best.agent_id);
            (None, None, None)
        }
    };

    let ticked = if tick_after {
        match tick_world(state).await {
            Ok(_) => true,
            Err(err) => {
                eprintln!("tick_world failed (tick_after): {err}");
                false
            }
        }
    } else {
        false
    };

    if let Some(reward) = observed_reward {
        if let Err(err) = apply_grpo_update(state, &bids, best.agent_id, reward).await {
            eprintln!("grpo update failed (observed reward for this cycle is lost): {err}");
        }
    }

    DecisionResult {
        chosen,
        snapshot,
        ticked,
    }
}

async fn apply_action(
    state: &AppState,
    bid: &BidSubmission,
) -> anyhow::Result<ApplyActionResponse> {
    let url = format!("{}/apply_action", state.hypergraph_url);
    let resp = state
        .client
        .post(url)
        .json(&ApplyActionRequest {
            action: bid.action.clone(),
            agent_id: Some(bid.agent_id),
        })
        .send()
        .await?
        .error_for_status()?;
    read_json_limited(resp).await
}

async fn tick_world(state: &AppState) -> anyhow::Result<TickResponse> {
    let url = format!("{}/tick", state.hypergraph_url);
    let resp = state.client.post(url).send().await?.error_for_status()?;
    read_json_limited(resp).await
}

async fn apply_grpo_update(
    state: &AppState,
    bids: &[BidSubmission],
    selected_agent_id: u64,
    observed_reward: f64,
) -> anyhow::Result<()> {
    if bids.is_empty() {
        return Ok(());
    }
    let mut seen = std::collections::HashSet::new();
    let rewards: Vec<GrpoReward> = bids
        .iter()
        .filter(|bid| seen.insert(bid.agent_id))
        .map(|bid| GrpoReward {
            agent_id: bid.agent_id,
            reward: if bid.agent_id == selected_agent_id {
                observed_reward
            } else {
                0.0
            },
        })
        .collect();

    let url = format!("{}/grpo_update", state.hypergraph_url);
    state
        .client
        .post(url)
        .json(&GrpoUpdateRequest { rewards })
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// Use only measured change in the world-level coherence metric. Expected
/// objectives supplied by bidders are untrusted and are not training rewards.
fn observed_coherence_reward(before: f64, after: f64) -> f64 {
    finite_unit(after, 0.0) - finite_unit(before, 0.0)
}

async fn select_bid(
    bids: &[BidSubmission],
    temperature: f64,
    llm_scorer: bool,
    llm_model: &str,
) -> Option<BidSubmission> {
    if bids.is_empty() {
        return None;
    }
    let frontier = pareto_frontier(bids);
    let candidates = if frontier.is_empty() { bids } else { &frontier };
    let scores: Vec<f64> = if llm_scorer {
        score_with_llm(candidates, llm_model).await
    } else {
        candidates.iter().map(combined_score).collect()
    };
    let idx = sample_softmax(&scores, temperature)?;
    Some(candidates[idx].clone())
}

fn combined_score(bid: &BidSubmission) -> f64 {
    let o = &bid.objectives;
    let obj_avg =
        (finite_unit(o.coherence, 0.0) + finite_unit(o.novelty, 0.0) + finite_unit(o.safety, 0.0))
            / 3.0;
    finite_unit(0.5 * finite_unit(bid.bid, 0.0) + 0.5 * obj_avg, 0.0)
}

fn pareto_frontier(bids: &[BidSubmission]) -> Vec<BidSubmission> {
    let mut frontier = Vec::new();
    for (i, bid) in bids.iter().enumerate() {
        let mut dominated = false;
        for (j, other) in bids.iter().enumerate() {
            if i == j {
                continue;
            }
            if dominates(other, bid) {
                dominated = true;
                break;
            }
        }
        if !dominated {
            frontier.push(bid.clone());
        }
    }
    frontier
}

fn dominates(a: &BidSubmission, b: &BidSubmission) -> bool {
    let ao = &a.objectives;
    let bo = &b.objectives;
    let a_coherence = finite_unit(ao.coherence, 0.0);
    let a_novelty = finite_unit(ao.novelty, 0.0);
    let a_safety = finite_unit(ao.safety, 0.0);
    let b_coherence = finite_unit(bo.coherence, 0.0);
    let b_novelty = finite_unit(bo.novelty, 0.0);
    let b_safety = finite_unit(bo.safety, 0.0);
    let not_worse = a_coherence >= b_coherence && a_novelty >= b_novelty && a_safety >= b_safety;
    let strictly_better = a_coherence > b_coherence || a_novelty > b_novelty || a_safety > b_safety;
    not_worse && strictly_better
}

fn sample_softmax(scores: &[f64], temperature: f64) -> Option<usize> {
    if scores.is_empty() {
        return None;
    }
    let temperature = if temperature.is_finite() {
        temperature
    } else {
        0.7
    };
    if temperature <= 0.0 {
        let mut best = 0usize;
        let mut best_score = finite_unit(scores[0], 0.0);
        for (i, s) in scores.iter().enumerate().skip(1) {
            let score = finite_unit(*s, 0.0);
            if score > best_score {
                best_score = score;
                best = i;
            }
        }
        return Some(best);
    }
    let finite_scores: Vec<f64> = scores.iter().map(|s| finite_unit(*s, 0.0)).collect();
    let max_score = finite_scores.iter().copied().fold(0.0, f64::max);
    let mut exp_scores = Vec::with_capacity(scores.len());
    let mut sum = 0.0;
    for s in finite_scores {
        let v = ((s - max_score) / temperature).exp();
        exp_scores.push(v);
        sum += v;
    }
    if !sum.is_finite() || sum <= 0.0 {
        return Some(0);
    }
    let mut pick = rand::random::<f64>() * sum;
    for (i, v) in exp_scores.iter().enumerate() {
        if pick <= *v {
            return Some(i);
        }
        pick -= *v;
    }
    Some(exp_scores.len() - 1)
}

async fn score_with_llm(candidates: &[BidSubmission], model: &str) -> Vec<f64> {
    let rubric = "Score 0-1 for action quality given objectives (coherence, novelty, safety) and bid strength. Prefer balanced gains and safety.";
    let evaluator = LlmJudgeEvaluator::new(model.to_string(), rubric);
    let mut scores = Vec::with_capacity(candidates.len());
    for bid in candidates {
        let artifact = Artifact::new(format!(
            "agent_id: {}\nrole: {:?}\nbid: {:.4}\nobjectives: coherence={:.4}, novelty={:.4}, safety={:.4}\naction: {:?}\nrationale: {}",
            bid.agent_id,
            bid.role,
            bid.bid,
            bid.objectives.coherence,
            bid.objectives.novelty,
            bid.objectives.safety,
            bid.action,
            bid.rationale
        ));
        let score = match evaluator.evaluate(&artifact).await {
            Ok(r) => r.score,
            Err(err) => {
                eprintln!(
                    "llm judge evaluation failed for agent {} (falling back to neutral score 0.5): {err}",
                    bid.agent_id
                );
                0.5
            }
        };
        scores.push(finite_unit(score, 0.5));
    }
    scores
}

async fn optimize_role_prompts(state: &AppState) -> anyhow::Result<()> {
    let roles = [
        "Architect",
        "Catalyst",
        "Chronicler",
        "Critic",
        "Explorer",
        "Coder",
    ];
    for role in roles {
        let current = fetch_role_prompt(&state.client, &state.hypergraph_url, role).await?;
        let objective = format!(
            "Write a concise policy prompt for role {role}. Include role-specific guidance and the keywords: structure, coherence, novelty, risk, evidence, explore, implement. Keep under 80 words."
        );
        let config = OptimizationConfig {
            max_iterations: state.optimize_max_iterations,
            population_size: state.optimize_population,
            model: state.optimize_model.clone(),
            ..Default::default()
        };
        let mut session = OptimizationSession::new(objective, config, OptimizationMode::SingleTask);
        if !current.is_empty() {
            session.add_candidate(hyper_stigmergy::optimize_anything::Candidate::new(
                Artifact::new(current.clone()),
                0.4,
                hyper_stigmergy::optimize_anything::ASI::new().log("seed".to_string()),
                0,
            ));
        }
        let (tx, _rx) = tokio::sync::broadcast::channel(8);
        session.run(tx).await;
        if let Some(best) = session
            .candidates
            .iter()
            .max_by(|a, b| finite_unit(a.score, 0.0).total_cmp(&finite_unit(b.score, 0.0)))
        {
            post_role_prompt(
                &state.client,
                &state.hypergraph_url,
                role,
                &best.artifact.content,
            )
            .await?;
        }
    }
    Ok(())
}

async fn fetch_role_prompt(
    client: &reqwest::Client,
    base_url: &str,
    role: &str,
) -> anyhow::Result<String> {
    let url = format!("{}/api/role_prompts", base_url);
    let resp = client.get(url).send().await?.error_for_status()?;
    let map = read_json_limited::<std::collections::HashMap<String, String>>(resp).await?;
    Ok(map.get(role).cloned().unwrap_or_default())
}

async fn post_role_prompt(
    client: &reqwest::Client,
    base_url: &str,
    role: &str,
    prompt: &str,
) -> anyhow::Result<()> {
    let url = format!("{}/api/role_prompts", base_url);
    let payload = json!({ "role": role, "prompt": prompt });
    client
        .post(url)
        .json(&payload)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

async fn read_json_limited<T: DeserializeOwned>(resp: reqwest::Response) -> anyhow::Result<T> {
    if let Some(len) = resp.content_length() {
        if len > MAX_DAEMON_JSON_BYTES as u64 {
            anyhow::bail!("daemon response exceeds {MAX_DAEMON_JSON_BYTES} bytes");
        }
    }
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if buf.len().saturating_add(chunk.len()) > MAX_DAEMON_JSON_BYTES {
            anyhow::bail!("daemon response exceeds {MAX_DAEMON_JSON_BYTES} bytes");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&buf)?)
}

fn finite_unit(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback.clamp(0.0, 1.0)
    }
}
