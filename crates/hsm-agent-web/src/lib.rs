//! Minimal Promise-based browser/Node shell over the shared HSM agent kernel.
//!
//! The module owns no socket, TLS, filesystem, workspace, telemetry, tool, or
//! MCP implementation. HTTP is delegated to the host's `globalThis.fetch()`;
//! provider codecs, recovery boundaries, ordering, and cancellation stay in
//! the same Rust crates used by the native binary.

#![cfg_attr(
    not(all(target_arch = "wasm32", target_os = "unknown")),
    allow(dead_code)
)]

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod browser {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        sync::atomic::{AtomicU32, Ordering},
        time::Duration,
    };

    use futures_channel::oneshot;
    use hsm_agent_core::{
        Agent, AgentError, AgentEvents, AgentRuntime, DriverFuture, Turn, TurnCancellation,
    };
    use hsm_agent_provider_http::{
        AnthropicConfig, AnthropicModel, HttpModel, LocalHttpConfig, LocalHttpModel,
        OpenAiCompatibleConfig, OpenAiCompatibleModel,
    };
    use hsm_agent_transport::{
        DurableTurnCursor, EventDetail, ProviderTurnExecutor, RecoveryCapability,
    };
    use js_sys::{Function, Promise, Reflect};
    use wasm_bindgen::{prelude::*, JsCast};
    use wasm_bindgen_futures::{spawn_local, JsFuture};

    #[derive(Clone, Copy, Debug, Default)]
    struct BrowserRuntime;

    impl AgentRuntime for BrowserRuntime {
        type Delay = DriverFuture;

        fn spawn(&self, future: DriverFuture) -> Result<(), AgentError> {
            spawn_local(future);
            Ok(())
        }

        fn delay(&self, duration: Duration) -> Self::Delay {
            let (finished, receiver) = oneshot::channel();
            spawn_local(async move {
                host_delay(duration).await;
                let _ = finished.send(());
            });
            Box::pin(async move {
                let _ = receiver.await;
            })
        }
    }

    async fn host_delay(duration: Duration) {
        let milliseconds = duration.as_millis().min(i32::MAX as u128) as i32;
        let promise = Promise::new(&mut |resolve, _reject| {
            let global = js_sys::global();
            let scheduled = Reflect::get(&global, &JsValue::from_str("setTimeout"))
                .ok()
                .and_then(|value| value.dyn_into::<Function>().ok())
                .and_then(|set_timeout| {
                    set_timeout
                        .call2(
                            &global,
                            resolve.as_ref(),
                            &JsValue::from_f64(f64::from(milliseconds)),
                        )
                        .ok()
                })
                .is_some();
            if !scheduled {
                let _ = resolve.call0(&JsValue::UNDEFINED);
            }
        });
        let _ = JsFuture::from(promise).await;
    }

    fn configured_executor(
        model: HttpModel,
        system_prompt: Option<String>,
    ) -> ProviderTurnExecutor<HttpModel> {
        let mut executor = ProviderTurnExecutor::new(
            model,
            RecoveryCapability::ReconcileOnly,
            DurableTurnCursor::fresh(),
        )
        .minimal_limits()
        .event_detail(EventDetail::Compact)
        .max_attempts(1);
        if let Some(system_prompt) = system_prompt.filter(|value| !value.is_empty()) {
            executor = executor.system_prompt(system_prompt);
        }
        executor
    }

    fn build_agent(
        model: HttpModel,
        session_id: Option<String>,
        system_prompt: Option<String>,
    ) -> Result<BrowserAgent, JsValue> {
        let session_id = session_id
            .filter(|value| !value.is_empty())
            .unwrap_or_else(browser_session_id);
        let builder = Agent::builder(configured_executor(model, system_prompt))
            .with_events()
            .session_id(session_id);
        let (agent, events) = builder.build_on(BrowserRuntime).map_err(agent_error)?;
        Ok(BrowserAgent {
            agent,
            events: Rc::new(RefCell::new(Some(events))),
            event_waiting: Rc::new(Cell::new(false)),
        })
    }

    fn browser_session_id() -> String {
        static NEXT_SESSION: AtomicU32 = AtomicU32::new(1);
        let sequence = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        format!("web-{:.0}-{sequence:x}", js_sys::Date::now())
    }

    /// A provider-neutral kernel session hosted by browser or Node JavaScript.
    #[wasm_bindgen]
    pub struct BrowserAgent {
        agent: Agent,
        events: Rc<RefCell<Option<AgentEvents>>>,
        event_waiting: Rc<Cell<bool>>,
    }

    #[wasm_bindgen]
    impl BrowserAgent {
        /// Creates an OpenAI-compatible Fetch session. The API key stays in
        /// memory and is sent only as a provider authorization header.
        #[wasm_bindgen(js_name = openAi)]
        pub fn open_ai(
            base_url: String,
            model: String,
            api_key: Option<String>,
            timeout_ms: u32,
            max_response_bytes: usize,
        ) -> Result<BrowserAgent, JsValue> {
            let mut config = OpenAiCompatibleConfig::new(
                base_url,
                model,
                Duration::from_millis(u64::from(timeout_ms.max(1))),
            )
            .with_api_key(api_key);
            config.max_response_body_bytes = max_response_bytes.max(1);
            let model = OpenAiCompatibleModel::new(config).map_err(transport_error)?;
            build_agent(HttpModel::OpenAiCompatible(model), None, None)
        }

        /// Creates an Anthropic Fetch session.
        #[wasm_bindgen(js_name = anthropic)]
        pub fn anthropic(
            base_url: String,
            model: String,
            api_key: String,
            timeout_ms: u32,
        ) -> Result<BrowserAgent, JsValue> {
            let model = AnthropicModel::new(AnthropicConfig::new(
                base_url,
                api_key,
                model,
                Duration::from_millis(u64::from(timeout_ms.max(1))),
            ))
            .map_err(transport_error)?;
            build_agent(HttpModel::Anthropic(model), None, None)
        }

        /// Creates a credential-free OpenAI-compatible local/cloud gateway
        /// session.
        #[wasm_bindgen(js_name = localHttp)]
        pub fn local_http(
            base_url: String,
            model: String,
            timeout_ms: u32,
        ) -> Result<BrowserAgent, JsValue> {
            let model = LocalHttpModel::new(LocalHttpConfig::new(
                base_url,
                model,
                Duration::from_millis(u64::from(timeout_ms.max(1))),
            ))
            .map_err(transport_error)?;
            build_agent(HttpModel::Local(model), None, None)
        }

        /// Accepts a prompt and resolves as soon as the kernel has queued it.
        pub async fn prompt(&self, instruction: String) -> Result<BrowserTurn, JsValue> {
            let turn = self.agent.prompt(instruction).await.map_err(agent_error)?;
            Ok(BrowserTurn::new(turn))
        }

        /// Resolves with the next ordered event as JSON, or `undefined` after
        /// every producer has closed. Only one outstanding wait is allowed.
        #[wasm_bindgen(js_name = nextEvent)]
        pub async fn next_event(&self) -> Result<Option<String>, JsValue> {
            if self.event_waiting.replace(true) {
                return Err(js_error(
                    "event_wait_in_progress",
                    "only one nextEvent() wait may be active",
                ));
            }
            let _guard = EventWaitGuard(Rc::clone(&self.event_waiting));
            let mut events = self.events.borrow_mut().take().ok_or_else(|| {
                js_error(
                    "event_stream_unavailable",
                    "agent event stream is unavailable",
                )
            })?;
            let event = events.recv().await;
            self.events.borrow_mut().replace(events);
            event
                .map(|event| serde_json::to_string(&event).map_err(serialization_error))
                .transpose()
        }
    }

    struct EventWaitGuard(Rc<Cell<bool>>);

    impl Drop for EventWaitGuard {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }

    struct BrowserTurnState {
        turn: RefCell<Option<Turn>>,
        cancellation: TurnCancellation,
        result_waiting: Cell<bool>,
    }

    /// Completion and cancellation handle for one accepted browser turn.
    #[wasm_bindgen]
    pub struct BrowserTurn {
        state: Rc<BrowserTurnState>,
    }

    impl BrowserTurn {
        fn new(turn: Turn) -> Self {
            let cancellation = turn.cancellation();
            Self {
                state: Rc::new(BrowserTurnState {
                    turn: RefCell::new(Some(turn)),
                    cancellation,
                    result_waiting: Cell::new(false),
                }),
            }
        }
    }

    #[wasm_bindgen]
    impl BrowserTurn {
        /// Requests cancellation; safe even after `result()` has started.
        pub fn cancel(&self) -> bool {
            self.state.cancellation.cancel()
        }

        /// Resolves with the final assistant message. A second call fails
        /// deterministically instead of polling a consumed result channel.
        pub async fn result(&self) -> Result<String, JsValue> {
            if self.state.result_waiting.replace(true) {
                return Err(js_error(
                    "result_consumed",
                    "turn result has already been requested",
                ));
            }
            let turn = self.state.turn.borrow_mut().take().ok_or_else(|| {
                js_error("result_consumed", "turn result has already been requested")
            })?;
            turn.result()
                .await
                .map(|result| result.final_message)
                .map_err(agent_error)
        }
    }

    fn serialization_error(error: serde_json::Error) -> JsValue {
        js_error("serialization_failed", &error.to_string())
    }

    fn transport_error(error: hsm_agent_transport::TransportError) -> JsValue {
        let code = match error.boundary {
            hsm_agent_transport::BoundaryOutcome::Ambiguous => "reconciliation_required",
            hsm_agent_transport::BoundaryOutcome::NotDispatched => "not_dispatched",
            hsm_agent_transport::BoundaryOutcome::ProviderRejected { .. } => "provider_rejected",
        };
        js_error(code, &error.message)
    }

    fn agent_error(error: AgentError) -> JsValue {
        let code = match error {
            AgentError::EmptyPrompt => "empty_prompt",
            AgentError::DriverStopped => "driver_stopped",
            AgentError::TurnStopped => "turn_stopped",
            AgentError::Cancelled => "cancelled",
            AgentError::RuntimeUnavailable(_) => "runtime_unavailable",
            AgentError::Turn(_) => "turn_failed",
            AgentError::ReconciliationRequired(_) => "reconciliation_required",
        };
        js_error(code, &error.to_string())
    }

    fn js_error(code: &str, message: &str) -> JsValue {
        let error = js_sys::Error::new(message);
        let _ = Reflect::set(
            error.as_ref(),
            &JsValue::from_str("code"),
            &JsValue::from_str(code),
        );
        error.into()
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use browser::{BrowserAgent, BrowserTurn};
