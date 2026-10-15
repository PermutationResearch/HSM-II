//! Governed end-to-end `web.run` execution: the one composition point that
//! ties the typed client policy, the Company OS egress gate, the hardened
//! transport, and citation verification together
//! (bead hsm-nanocodex-web-search-verticals-aua).
//!
//! Order is load-bearing and fail-closed:
//! 1. `SearchCommands::validate()` — refuse what the backend would refuse.
//! 2. `web_run_egress::enforce` — server-side authorized-domain policy and
//!    conversation-egress consent (contract §6). Nothing touches the wire on
//!    refusal.
//! 3. Consented conversation egress mints its audit receipt BEFORE the wire
//!    call; without the receipt there is no egress.
//! 4. Per-sports-operation fan-out with exact token-budget splitting.
//! 5. Each response runs citation-count verification; a requested vertical
//!    with no citation is an explicit per-request failure, not a silent
//!    omission.
//!
//! Callers pass already-redacted `input` items; this module never assembles
//! conversation content itself.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::web_run_egress::{self, EgressRefusal};
use crate::tools::web_run::{
    has_semantic_error, request_token_budget, SearchCommands, SearchRequest, SearchResponse,
    SearchSettings,
};
use crate::tools::web_run_transport::{WebRunClient, WebRunTransportError};

/// One fanned-out request's outcome: the decoded response plus the verticals
/// it was asked for but produced no citation for.
#[derive(Debug)]
pub struct GovernedWebRunPart {
    pub request_id: String,
    pub response: SearchResponse,
    pub missing_verticals: Vec<&'static str>,
    /// The endpoint returned an API error inside a transport-level success.
    ///
    /// When set, `missing_verticals` is left empty on purpose: the omission
    /// scan cannot distinguish "this vertical returned nothing" from "the whole
    /// response is an error string", and reporting both would blame the
    /// verticals for an endpoint outage.
    pub semantic_error: bool,
}

#[derive(Debug)]
pub struct GovernedWebRunResult {
    pub parts: Vec<GovernedWebRunPart>,
    /// Audit receipt for consented conversation egress; `None` when no
    /// conversation content was sent.
    pub egress_receipt_id: Option<Uuid>,
}

#[derive(Debug)]
pub enum GovernedWebRunError {
    /// The command set is invalid client-side (contract §5).
    Invalid(String),
    /// Refused by the company egress policy (contract §6); nothing was sent.
    Refused(EgressRefusal),
    /// Policy load or receipt write failed; nothing was sent.
    Governance(sqlx::Error),
    /// The wire call failed after governance passed. `completed` parts (in
    /// fan-out order) were already received before the failure.
    Transport {
        request_id: String,
        error: WebRunTransportError,
        completed: Vec<GovernedWebRunPart>,
    },
}

impl std::fmt::Display for GovernedWebRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "web.run invalid: {reason}"),
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::Governance(error) => write!(f, "web.run governance failed: {error}"),
            Self::Transport {
                request_id, error, ..
            } => write!(f, "web.run request {request_id} failed: {error}"),
        }
    }
}

impl std::error::Error for GovernedWebRunError {}

/// Governed executor bound to one company.
pub struct GovernedWebRun {
    pool: PgPool,
    client: WebRunClient,
    company_id: Uuid,
    model: String,
}

impl GovernedWebRun {
    pub fn new(
        pool: PgPool,
        client: WebRunClient,
        company_id: Uuid,
        model: impl Into<String>,
    ) -> Self {
        Self {
            pool,
            client,
            company_id,
            model: model.into(),
        }
    }

    /// Executes one governed `web.run` call.
    ///
    /// `input` is Some only when the caller intends conversation egress; the
    /// items must already be redacted. `request_id` seeds the per-fan-out ids
    /// (`<request_id>-0`, `-1`, …) that receipts and errors reference.
    ///
    /// # Errors
    ///
    /// See [`GovernedWebRunError`]; governance refusals happen strictly
    /// before any network traffic.
    pub async fn execute(
        &self,
        request_id: &str,
        actor: &str,
        commands: SearchCommands,
        input: Option<&[Value]>,
        max_output_tokens: usize,
    ) -> Result<GovernedWebRunResult, GovernedWebRunError> {
        commands.validate().map_err(GovernedWebRunError::Invalid)?;
        let policy = web_run_egress::load_policy(&self.pool, self.company_id)
            .await
            .map_err(GovernedWebRunError::Governance)?;
        web_run_egress::enforce(&policy, &commands, input.is_some())
            .map_err(GovernedWebRunError::Refused)?;

        // The §6.1 audit receipt precedes the wire call: no receipt, no egress.
        let egress_receipt_id = match input {
            Some(items) => Some(
                web_run_egress::record_conversation_egress(
                    &self.pool,
                    self.company_id,
                    actor,
                    request_id,
                    items.len(),
                )
                .await
                .map_err(GovernedWebRunError::Governance)?,
            ),
            None => None,
        };

        let fanned = commands.into_requests();
        let request_count = fanned.len();
        let mut parts: Vec<GovernedWebRunPart> = Vec::with_capacity(request_count);
        for (index, commands) in fanned.into_iter().enumerate() {
            let part_id = format!("{request_id}-{index}");
            let request = SearchRequest {
                id: &part_id,
                model: &self.model,
                input,
                commands: &commands,
                settings: SearchSettings::default(),
                max_output_tokens: request_token_budget(max_output_tokens, index, request_count),
            };
            match self.client.execute(&request).await {
                Ok(response) => {
                    let semantic_error = has_semantic_error(&response.output);
                    let missing_verticals = if semantic_error {
                        Vec::new()
                    } else {
                        commands.missing_specialized_results(&response.output)
                    };
                    parts.push(GovernedWebRunPart {
                        request_id: part_id,
                        response,
                        missing_verticals,
                        semantic_error,
                    });
                }
                Err(error) => {
                    return Err(GovernedWebRunError::Transport {
                        request_id: part_id,
                        error,
                        completed: parts,
                    });
                }
            }
        }
        Ok(GovernedWebRunResult {
            parts,
            egress_receipt_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::web_run_egress::configure_policy;
    use crate::tools::web_run::{SearchQuery, SportsFunction, SportsLeague, SportsOperation};
    use axum::extract::State;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FixtureState {
        bodies: Vec<serde_json::Value>,
    }

    async fn handler(
        State(state): State<Arc<Mutex<FixtureState>>>,
        body: axum::body::Bytes,
    ) -> axum::response::Response {
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("json body");
        let sports_requested = parsed["commands"].get("sports").is_some();
        // A backend that reports failure inside a 200 body, keyed off a
        // sentinel query so one fixture can serve both paths.
        let api_error = parsed["commands"]["search_query"]
            .as_array()
            .is_some_and(|queries| {
                queries
                    .iter()
                    .any(|entry| entry["q"].as_str() == Some("trigger-api-error"))
            });
        state.lock().unwrap().bodies.push(parsed);
        // Sports requests get a response WITHOUT a sports citation, so the
        // citation verification must flag them; plain search gets a cited
        // search result.
        let output = if api_error {
            "Internal Error ()".to_owned()
        } else if sports_requested {
            "no citations here".to_owned()
        } else {
            "cite\u{e200}turn0search0\u{e201} done".to_owned()
        };
        (
            axum::http::StatusCode::OK,
            serde_json::json!({ "output": output }).to_string(),
        )
            .into_response()
    }

    async fn fixture() -> (SocketAddr, Arc<Mutex<FixtureState>>) {
        let state = Arc::new(Mutex::new(FixtureState::default()));
        let app = axum::Router::new()
            .route("/v1/alpha/search", post(handler))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }));
        (address, state)
    }

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Governed Web Co', '/tmp/governed-web', '{}')
               RETURNING id"#,
        )
        .bind(format!("governed-web-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn sports(team: &str) -> SportsOperation {
        SportsOperation {
            r#fn: SportsFunction::Schedule,
            league: SportsLeague::Nba,
            team: Some(team.to_owned()),
            opponent: None,
            date_from: None,
            date_to: None,
            num_games: None,
            locale: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refusal_happens_before_any_wire_traffic(pool: PgPool) {
        let (address, state) = fixture().await;
        let company_id = company(&pool).await;
        let governed = GovernedWebRun::new(
            pool.clone(),
            WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k"),
            company_id,
            "test-model",
        );
        let commands = SearchCommands {
            search_query: Some(vec![SearchQuery {
                q: "hsm".into(),
                recency: None,
                domains: Some(vec!["unauthorized.example.com".into()]),
            }]),
            ..SearchCommands::default()
        };
        let error = governed
            .execute("req", "agent", commands, None, 512)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            GovernedWebRunError::Refused(EgressRefusal::UnauthorizedDomains(_))
        ));
        // And the unconsented-input refusal, likewise pre-wire.
        let error = governed
            .execute(
                "req2",
                "agent",
                SearchCommands {
                    search_query: Some(vec![SearchQuery {
                        q: "hsm".into(),
                        recency: None,
                        domains: None,
                    }]),
                    ..SearchCommands::default()
                },
                Some(&[serde_json::json!({"role":"user"})]),
                512,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            GovernedWebRunError::Refused(EgressRefusal::ConversationEgressNotConsented)
        ));
        assert!(
            state.lock().unwrap().bodies.is_empty(),
            "nothing on the wire"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fan_out_splits_budget_and_flags_uncited_verticals(pool: PgPool) {
        let (address, state) = fixture().await;
        let company_id = company(&pool).await;
        let governed = GovernedWebRun::new(
            pool.clone(),
            WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k"),
            company_id,
            "test-model",
        );
        let commands = SearchCommands {
            sports: Some(vec![sports("LAL"), sports("BOS"), sports("NYK")]),
            ..SearchCommands::default()
        };
        let result = governed
            .execute("req", "agent", commands, None, 100)
            .await
            .expect("governed execution");
        assert_eq!(result.parts.len(), 3, "one request per sports operation");
        assert!(result.egress_receipt_id.is_none());
        for part in &result.parts {
            assert_eq!(
                part.missing_verticals,
                vec!["sports"],
                "uncited sports lookup is an explicit failure"
            );
        }
        let bodies = state.lock().unwrap();
        let budgets: Vec<u64> = bodies
            .bodies
            .iter()
            .map(|body| body["max_output_tokens"].as_u64().unwrap())
            .collect();
        assert_eq!(budgets.iter().sum::<u64>(), 100, "budget splits exactly");
        assert_eq!(budgets, vec![34, 33, 33]);
        let ids: Vec<&str> = bodies
            .bodies
            .iter()
            .map(|body| body["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["req-0", "req-1", "req-2"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_api_error_inside_a_200_is_flagged_and_does_not_blame_verticals(pool: PgPool) {
        let (address, _state) = fixture().await;
        let company_id = company(&pool).await;
        let governed = GovernedWebRun::new(
            pool.clone(),
            WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k"),
            company_id,
            "test-model",
        );
        // A sports lookup alongside a query the backend fails on. Without the
        // semantic-error check the error body reads as "sports returned no
        // citation", which blames the vertical for an endpoint outage.
        let commands = SearchCommands {
            search_query: Some(vec![SearchQuery {
                q: "trigger-api-error".into(),
                recency: None,
                domains: None,
            }]),
            sports: Some(vec![sports("LAL")]),
            ..SearchCommands::default()
        };
        let result = governed
            .execute("req", "agent", commands, None, 100)
            .await
            .expect("governed execution");
        let part = result.parts.first().expect("one part");
        assert!(part.semantic_error, "embedded API error must be flagged");
        assert!(
            part.missing_verticals.is_empty(),
            "an endpoint outage must not be reported as an omitted vertical"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn consented_input_egress_is_receipted_before_the_wire(pool: PgPool) {
        let (address, state) = fixture().await;
        let company_id = company(&pool).await;
        configure_policy(&pool, company_id, true, &[], "operator")
            .await
            .expect("consent");
        let governed = GovernedWebRun::new(
            pool.clone(),
            WebRunClient::new(format!("http://{address}/v1/alpha/search"), "k"),
            company_id,
            "test-model",
        );
        let input = [serde_json::json!({"role":"user","content":"redacted"})];
        let result = governed
            .execute(
                "req",
                "agent",
                SearchCommands {
                    search_query: Some(vec![SearchQuery {
                        q: "hsm".into(),
                        recency: None,
                        domains: None,
                    }]),
                    ..SearchCommands::default()
                },
                Some(&input),
                256,
            )
            .await
            .expect("consented execution");
        let receipt = result.egress_receipt_id.expect("egress receipt");
        let action: String =
            sqlx::query_scalar("SELECT action FROM governance_events WHERE id = $1")
                .bind(receipt)
                .fetch_one(&pool)
                .await
                .expect("receipt row");
        assert_eq!(action, "authored_web_run_conversation_egress");
        assert!(result.parts[0].missing_verticals.is_empty());
        let bodies = state.lock().unwrap();
        assert_eq!(bodies.bodies.len(), 1);
        assert!(
            bodies.bodies[0].get("input").is_some(),
            "input travels once consented"
        );
    }
}
