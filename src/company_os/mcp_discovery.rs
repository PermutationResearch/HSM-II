//! Async MCP discovery state for governed code mode — bead
//! `hsm-nanocodex-mcp-tool-search-ls8`.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Behavioral reference: nanocodex `crates/nanocodex-mcp/src/catalog.rs`
//! (`ProviderState`: the `watch`-tracked pending-server count and
//! `wait_for_startup` discovery deadline), pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - The catalog itself stays the sans-transport
//!   [`hsm_agent_tools::tool_search::DeferredCatalog`]; this type only adds
//!   the async coordination upstream folds into `ProviderState`: a `watch`
//!   channel counting pending servers and a bounded `wait_for_discovery`
//!   before every search, so an early `tool_search` waits for background
//!   handshakes instead of answering from a half-empty catalog.
//! - A separate caller registry maps a server name to its governed
//!   [`McpToolCaller`] transport. Upstream stores an rmcp client inside every
//!   tool entry; here entries stay metadata-only and dispatch resolves the
//!   caller at call time, so a server that failed discovery has no caller
//!   and an activated tool without a transport still fails closed.
//!
//! Like upstream, a search after the deadline reports `pending_servers` in
//! its response rather than failing — partial discovery is visible, never
//! silent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use hsm_agent_tools::mcp_protocol::McpToolCallResult;
use hsm_agent_tools::tool_search::{DeferredCatalog, DeferredToolEntry, SearchResponse};
use hsm_agent_tools::ToolDefinition;
use serde_json::{Map, Value};
use tokio::sync::{watch, OnceCell};

/// A governed transport able to call one server's remote MCP tools.
#[async_trait]
pub trait McpToolCaller: Send + Sync {
    /// Calls `remote_name` with `arguments`, returning the accepted result.
    ///
    /// # Errors
    ///
    /// A transport, timeout, or protocol failure message. A server-reported
    /// tool failure is NOT an error — it arrives as `is_error` on the result.
    async fn call_tool(
        &self,
        remote_name: &str,
        arguments: Map<String, Value>,
    ) -> Result<McpToolCallResult, String>;
}

/// One demand-started discovery operation. Implementations own the governed
/// process/network transports and must report one completion per configured
/// server into `discovery` before returning.
#[async_trait]
pub(crate) trait McpDiscoveryStarter: Send + Sync {
    async fn start(&self, discovery: &McpDiscovery);
}

/// Shared async discovery state over the deferred catalog.
pub struct McpDiscovery {
    catalog: Mutex<DeferredCatalog>,
    callers: Mutex<HashMap<String, Arc<dyn McpToolCaller>>>,
    remaining: watch::Sender<usize>,
    discovery_timeout: Duration,
    starter: Option<Arc<dyn McpDiscoveryStarter>>,
    started: OnceCell<()>,
}

impl McpDiscovery {
    /// Discovery state expecting `server_count` completions, with upstream's
    /// bounded search wait.
    #[must_use]
    pub fn new(server_count: usize, discovery_timeout: Duration) -> Arc<Self> {
        let (remaining, _) = watch::channel(server_count);
        Arc::new(Self {
            catalog: Mutex::new(DeferredCatalog::new(server_count)),
            callers: Mutex::new(HashMap::new()),
            remaining,
            discovery_timeout,
            starter: None,
            started: OnceCell::new(),
        })
    }

    /// Discovery state whose governed transports stay dormant until the
    /// first valid search demand. [`OnceCell`] makes concurrent first searches
    /// a synchronous single flight: one starts discovery and all await it.
    #[must_use]
    pub(crate) fn new_dormant(
        server_count: usize,
        discovery_timeout: Duration,
        starter: Arc<dyn McpDiscoveryStarter>,
    ) -> Arc<Self> {
        let (remaining, _) = watch::channel(server_count);
        Arc::new(Self {
            catalog: Mutex::new(DeferredCatalog::new(server_count)),
            callers: Mutex::new(HashMap::new()),
            remaining,
            discovery_timeout,
            starter: Some(starter),
            started: OnceCell::new(),
        })
    }

    /// Records one server's failed discovery. The failure surfaces in every
    /// later search response; no caller is registered.
    pub fn complete_server_failed(&self, server_name: &str, error: String) {
        self.catalog().complete_server(server_name, Err(error));
        self.decrement();
    }

    /// Records discovered tool metadata WITHOUT a live transport — for
    /// embedders whose catalog comes from an external mechanism (for example
    /// a cached listing). The tools stay searchable and activatable, but
    /// dispatch fails closed until a governed transport is registered.
    pub fn complete_server_metadata_only(
        &self,
        server_name: &str,
        entries: Vec<DeferredToolEntry>,
    ) {
        self.catalog().complete_server(server_name, Ok(entries));
        self.decrement();
    }

    /// Records one server's successful discovery and binds its governed
    /// transport for dispatch.
    pub fn complete_server_connected(
        &self,
        server_name: &str,
        entries: Vec<DeferredToolEntry>,
        caller: Arc<dyn McpToolCaller>,
    ) {
        self.callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(server_name.to_owned(), caller);
        self.catalog().complete_server(server_name, Ok(entries));
        self.decrement();
    }

    /// Adds native in-process tool metadata to the same deferred search index
    /// without pretending a remote MCP handshake completed.
    pub fn insert_native_definitions(&self, definitions: Vec<ToolDefinition>) {
        let entries = definitions
            .into_iter()
            .map(DeferredToolEntry::native)
            .collect();
        self.catalog().insert_static_source("native", entries);
    }

    /// BM25 search that first waits (bounded) for background discovery, then
    /// activates matches — upstream `ProviderState::search`.
    ///
    /// # Errors
    ///
    /// The catalog's refusals (empty query, zero limit).
    pub async fn search(
        &self,
        query: &str,
        limit: Option<usize>,
    ) -> Result<SearchResponse, String> {
        // Validate before crossing the demand boundary. Invalid searches are
        // refusals, not authority to launch processes or touch the network.
        if query.trim().is_empty() {
            return Err("query must not be empty".to_owned());
        }
        if limit == Some(0) {
            return Err("limit must be greater than zero".to_owned());
        }
        self.ensure_started().await;
        self.wait_for_discovery().await;
        self.catalog().search(query, limit)
    }

    /// Resolves a tool for dispatch ONLY if a search activated it.
    #[must_use]
    pub fn active_entry(&self, name: &str) -> Option<Arc<DeferredToolEntry>> {
        self.catalog().active_entry(name)
    }

    /// Definitions of ACTIVE tools only (the deferred-prompt contract).
    #[must_use]
    pub fn available_definitions(&self) -> Vec<ToolDefinition> {
        self.catalog().available_definitions()
    }

    #[must_use]
    pub fn pending_servers(&self) -> usize {
        self.catalog().pending_servers()
    }

    /// The governed transport for one server, if its discovery succeeded.
    #[must_use]
    pub fn caller_for(&self, server_name: &str) -> Option<Arc<dyn McpToolCaller>> {
        self.callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(server_name)
            .cloned()
    }

    /// Upstream `wait_for_startup`: wait until every server completed or the
    /// discovery deadline passes. Never an error — partial discovery is
    /// reported by the search response.
    async fn wait_for_discovery(&self) {
        let mut remaining = self.remaining.subscribe();
        if *remaining.borrow() == 0 {
            return;
        }
        let wait = async {
            while *remaining.borrow_and_update() > 0 {
                if remaining.changed().await.is_err() {
                    break;
                }
            }
        };
        drop(tokio::time::timeout(self.discovery_timeout, wait).await);
    }

    async fn ensure_started(&self) {
        let Some(starter) = &self.starter else {
            return;
        };
        self.started
            .get_or_init(|| async { starter.start(self).await })
            .await;
    }

    fn decrement(&self) {
        self.remaining.send_modify(|remaining| {
            *remaining = remaining.saturating_sub(1);
        });
    }

    fn catalog(&self) -> MutexGuard<'_, DeferredCatalog> {
        self.catalog
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use hsm_agent_tools::mcp_protocol::McpToolCallResult;
    use hsm_agent_tools::tool_search::{canonical_tool_name, DeferredToolEntry};
    use serde_json::{Map, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{Barrier, Notify};

    fn entry(server: &str, tool: &str) -> DeferredToolEntry {
        DeferredToolEntry::new(
            server,
            tool,
            None,
            "Echo a message from the deterministic MCP fixture.",
            &Map::new(),
            None,
        )
    }

    struct FixedCaller(bool);

    #[async_trait]
    impl McpToolCaller for FixedCaller {
        async fn call_tool(
            &self,
            remote_name: &str,
            _arguments: Map<String, Value>,
        ) -> Result<McpToolCallResult, String> {
            Ok(McpToolCallResult {
                content: vec![],
                structured_content: None,
                is_error: self.0,
                text: format!("called:{remote_name}"),
            })
        }
    }

    struct ControlledStarter {
        starts: Arc<AtomicUsize>,
        entered: Arc<Barrier>,
        release: Arc<Notify>,
    }

    #[async_trait]
    impl McpDiscoveryStarter for ControlledStarter {
        async fn start(&self, discovery: &McpDiscovery) {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.entered.wait().await;
            self.release.notified().await;
            discovery.complete_server_metadata_only("fixture", vec![entry("fixture", "echo")]);
        }
    }

    #[tokio::test]
    async fn concurrent_first_searches_share_one_synchronous_startup() {
        let starts = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Notify::new());
        let discovery = McpDiscovery::new_dormant(
            1,
            Duration::from_secs(5),
            Arc::new(ControlledStarter {
                starts: Arc::clone(&starts),
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        );

        let first_discovery = Arc::clone(&discovery);
        let first = tokio::spawn(async move { first_discovery.search("echo", None).await });
        entered.wait().await;
        let second_discovery = Arc::clone(&discovery);
        let second = tokio::spawn(async move { second_discovery.search("echo", None).await });
        tokio::task::yield_now().await;

        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert!(!first.is_finished(), "the initiating search awaits startup");
        assert!(
            !second.is_finished(),
            "the concurrent search joins the flight"
        );
        release.notify_one();

        assert_eq!(first.await.unwrap().unwrap().pending_servers, 0);
        assert_eq!(second.await.unwrap().unwrap().pending_servers, 0);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn invalid_search_does_not_start_dormant_discovery() {
        let starts = Arc::new(AtomicUsize::new(0));
        let discovery = McpDiscovery::new_dormant(
            1,
            Duration::from_secs(5),
            Arc::new(ControlledStarter {
                starts: Arc::clone(&starts),
                entered: Arc::new(Barrier::new(2)),
                release: Arc::new(Notify::new()),
            }),
        );

        assert_eq!(
            discovery.search("  ", None).await.unwrap_err(),
            "query must not be empty"
        );
        assert_eq!(
            discovery.search("echo", Some(0)).await.unwrap_err(),
            "limit must be greater than zero"
        );
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn search_waits_until_every_server_completes() {
        let discovery = McpDiscovery::new(1, Duration::from_secs(30));
        let waiting = Arc::clone(&discovery);
        let search = tokio::spawn(async move { waiting.search("echo message", None).await });
        // The search cannot finish while a server is still pending; complete
        // the server and the awaited search must observe its tools.
        tokio::task::yield_now().await;
        assert!(!search.is_finished(), "search must wait for discovery");
        discovery.complete_server_connected(
            "fixture",
            vec![entry("fixture", "echo")],
            Arc::new(FixedCaller(false)),
        );
        let response = search.await.unwrap().unwrap();
        assert_eq!(response.pending_servers, 0);
        assert!(discovery
            .active_entry(&canonical_tool_name("fixture", "echo"))
            .is_some());
    }

    #[tokio::test]
    async fn the_discovery_deadline_bounds_the_wait() {
        let discovery = McpDiscovery::new(1, Duration::from_millis(20));
        let response = discovery.search("echo", None).await.unwrap();
        assert_eq!(
            response.pending_servers, 1,
            "deadline search reports what is still pending"
        );
    }

    #[tokio::test]
    async fn a_failed_server_is_reported_not_fatal() {
        let discovery = McpDiscovery::new(2, Duration::from_secs(5));
        discovery.complete_server_failed("broken", "handshake refused".into());
        discovery.complete_server_connected(
            "fixture",
            vec![entry("fixture", "echo")],
            Arc::new(FixedCaller(false)),
        );
        let response = discovery.search("echo message", None).await.unwrap();
        assert_eq!(response.pending_servers, 0);
        assert_eq!(
            response.failed_servers.get("broken").map(String::as_str),
            Some("handshake refused")
        );
        assert!(discovery.caller_for("broken").is_none());
    }

    #[tokio::test]
    async fn the_caller_registry_binds_the_server_name() {
        let discovery = McpDiscovery::new(1, Duration::from_secs(5));
        discovery.complete_server_connected(
            "fixture",
            vec![entry("fixture", "echo")],
            Arc::new(FixedCaller(true)),
        );
        let caller = discovery.caller_for("fixture").expect("registered caller");
        let result = caller.call_tool("echo", Map::new()).await.unwrap();
        assert!(result.is_error);
        assert_eq!(result.text, "called:echo");
        assert!(discovery.caller_for("other").is_none());
    }

    #[tokio::test]
    async fn activation_and_definitions_pass_through_the_shared_state() {
        let discovery = McpDiscovery::new(1, Duration::from_secs(5));
        discovery.complete_server_connected(
            "fixture",
            vec![entry("fixture", "echo")],
            Arc::new(FixedCaller(false)),
        );
        let name = canonical_tool_name("fixture", "echo");
        assert!(
            discovery.active_entry(&name).is_none(),
            "not active before a search"
        );
        assert!(discovery.available_definitions().is_empty());
        discovery.search("echo message", None).await.unwrap();
        assert!(discovery.active_entry(&name).is_some());
        assert_eq!(discovery.available_definitions().len(), 1);
        assert_eq!(discovery.pending_servers(), 0);
    }
}
