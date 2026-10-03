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
use std::time::{Duration, Instant};

use async_trait::async_trait;
use hsm_agent_tools::ToolDefinition;
use hsm_agent_tools::mcp_protocol::McpToolCallResult;
use hsm_agent_tools::tool_search::{DeferredCatalog, DeferredToolEntry, SearchResponse};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{OnceCell, watch};

const SCHEMA_CATALOG_VERSION: &str = "mcp-discovery-v1";

#[derive(Clone)]
enum ServerSnapshot {
    Connected {
        revision: String,
        entries: Vec<DeferredToolEntry>,
    },
    Failed(String),
}

fn schema_revision(entries: &[DeferredToolEntry]) -> String {
    let mut schemas = entries
        .iter()
        .map(|entry| (&entry.canonical_name, &entry.remote_name, &entry.definition))
        .collect::<Vec<_>>();
    schemas.sort_by(|left, right| left.0.cmp(right.0));
    let bytes =
        serde_json::to_vec(&(SCHEMA_CATALOG_VERSION, schemas)).expect("tool definitions serialize");
    format!("{:x}", Sha256::digest(bytes))
}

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

    async fn refresh(&self, _discovery: &McpDiscovery) {}
}

/// Shared async discovery state over the deferred catalog.
pub struct McpDiscovery {
    catalog: Mutex<DeferredCatalog>,
    callers: Mutex<HashMap<String, Arc<dyn McpToolCaller>>>,
    servers: Mutex<HashMap<String, ServerSnapshot>>,
    server_order: Mutex<Vec<String>>,
    native_definitions: Mutex<Vec<ToolDefinition>>,
    remaining: watch::Sender<usize>,
    discovery_timeout: Duration,
    starter: Option<Arc<dyn McpDiscoveryStarter>>,
    started: OnceCell<()>,
    refresh_interval: Duration,
    next_refresh: tokio::sync::Mutex<Instant>,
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
            servers: Mutex::new(HashMap::new()),
            server_order: Mutex::new(Vec::new()),
            native_definitions: Mutex::new(Vec::new()),
            remaining,
            discovery_timeout,
            starter: None,
            started: OnceCell::new(),
            refresh_interval: Duration::from_secs(300),
            next_refresh: tokio::sync::Mutex::new(Instant::now() + Duration::from_secs(300)),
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
        let refresh_interval = std::env::var("HSM_MCP_SCHEMA_REFRESH_SECS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .map(|seconds| Duration::from_secs(seconds.clamp(1, 86_400)))
            .unwrap_or_else(|| Duration::from_secs(300));
        Arc::new(Self {
            catalog: Mutex::new(DeferredCatalog::new(server_count)),
            callers: Mutex::new(HashMap::new()),
            servers: Mutex::new(HashMap::new()),
            server_order: Mutex::new(Vec::new()),
            native_definitions: Mutex::new(Vec::new()),
            remaining,
            discovery_timeout,
            starter: Some(starter),
            started: OnceCell::new(),
            refresh_interval,
            next_refresh: tokio::sync::Mutex::new(Instant::now() + refresh_interval),
        })
    }

    /// Records one server's failed discovery. The failure surfaces in every
    /// later search response; no caller is registered.
    pub fn complete_server_failed(&self, server_name: &str, error: String) {
        self.record_server_order(server_name);
        self.servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                server_name.to_owned(),
                ServerSnapshot::Failed(error.clone()),
            );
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
        self.record_server_order(server_name);
        let revision = schema_revision(&entries);
        self.servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                server_name.to_owned(),
                ServerSnapshot::Connected {
                    revision,
                    entries: entries.clone(),
                },
            );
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
        self.record_server_order(server_name);
        let revision = schema_revision(&entries);
        self.servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                server_name.to_owned(),
                ServerSnapshot::Connected {
                    revision,
                    entries: entries.clone(),
                },
            );
        self.callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(server_name.to_owned(), caller);
        self.catalog().complete_server(server_name, Ok(entries));
        self.decrement();
    }

    /// Replace a previously discovered server after a governed re-discovery.
    /// A changed schema clears remote activations; callers must search the
    /// rebuilt catalog before dispatch. Native activations remain available.
    /// Returns whether the schema revision changed.
    pub fn refresh_server_connected(
        &self,
        server_name: &str,
        entries: Vec<DeferredToolEntry>,
        caller: Arc<dyn McpToolCaller>,
    ) -> Result<bool, String> {
        let revision = schema_revision(&entries);
        let mut servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(previous) = servers.get(server_name) else {
            return Err(format!("server {server_name} was not discovered"));
        };
        let changed = !matches!(previous, ServerSnapshot::Connected { revision: old, .. } if old == &revision);
        if changed {
            servers.insert(
                server_name.to_owned(),
                ServerSnapshot::Connected { revision, entries },
            );
            self.rebuild_catalog(&servers);
        }
        self.callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(server_name.to_owned(), caller);
        Ok(changed)
    }

    /// A failed re-discovery removes both old metadata and its live caller.
    pub fn refresh_server_failed(&self, server_name: &str, error: String) -> Result<(), String> {
        let mut servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !servers.contains_key(server_name) {
            return Err(format!("server {server_name} was not discovered"));
        }
        servers.insert(server_name.to_owned(), ServerSnapshot::Failed(error));
        self.rebuild_catalog(&servers);
        self.callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(server_name);
        Ok(())
    }

    fn rebuild_catalog(&self, servers: &HashMap<String, ServerSnapshot>) {
        let old_active = self
            .catalog()
            .available_definitions()
            .into_iter()
            .map(|definition| definition.name)
            .collect::<Vec<_>>();
        let pending = self.pending_servers();
        let mut catalog = DeferredCatalog::new(pending + servers.len());
        let native = self
            .native_definitions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        catalog.insert_static_source(
            "native",
            native
                .iter()
                .cloned()
                .map(DeferredToolEntry::native)
                .collect(),
        );
        let names = self
            .server_order
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in names.iter() {
            match &servers[name] {
                ServerSnapshot::Connected { entries, .. } => {
                    catalog.complete_server(&name, Ok(entries.clone()))
                }
                ServerSnapshot::Failed(error) => catalog.complete_server(&name, Err(error.clone())),
            }
        }
        for name in old_active {
            if native.iter().any(|definition| definition.name == name) {
                let _ = catalog.search(&name, Some(1));
            }
        }
        *self.catalog() = catalog;
    }

    fn record_server_order(&self, server_name: &str) {
        let mut order = self
            .server_order
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !order.iter().any(|name| name == server_name) {
            order.push(server_name.to_owned());
        }
    }

    #[must_use]
    pub fn server_schema_revision(&self, server_name: &str) -> Option<String> {
        match self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(server_name)
        {
            Some(ServerSnapshot::Connected { revision, .. }) => Some(revision.clone()),
            _ => None,
        }
    }

    /// Adds native in-process tool metadata to the same deferred search index
    /// without pretending a remote MCP handshake completed.
    pub fn insert_native_definitions(&self, definitions: Vec<ToolDefinition>) {
        self.native_definitions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(definitions.iter().cloned());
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
        self.refresh_if_due().await;
        self.wait_for_discovery().await;
        self.catalog().search(query, limit)
    }

    /// Resolves a tool for dispatch ONLY if a search activated it.
    #[must_use]
    pub fn active_entry(&self, name: &str) -> Option<Arc<DeferredToolEntry>> {
        self.catalog().active_entry(name)
    }

    /// Atomically bind the active schema to its current transport across a
    /// concurrent remote refresh. The outer `None` means not activated; the
    /// inner `None` means metadata exists without a governed caller.
    #[must_use]
    pub fn active_binding(
        &self,
        name: &str,
    ) -> Option<(Arc<DeferredToolEntry>, Option<Arc<dyn McpToolCaller>>)> {
        let _servers = self
            .servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = self.catalog().active_entry(name)?;
        let caller = self
            .callers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&entry.server_name)
            .cloned();
        Some((entry, caller))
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
            .get_or_init(|| async {
                starter.start(self).await;
                *self.next_refresh.lock().await = Instant::now() + self.refresh_interval;
            })
            .await;
    }

    async fn refresh_if_due(&self) {
        let Some(starter) = &self.starter else {
            return;
        };
        let mut next = self.next_refresh.lock().await;
        if Instant::now() >= *next {
            starter.refresh(self).await;
            *next = Instant::now() + self.refresh_interval;
        }
    }

    /// Force a governed re-discovery, for explicit invalidation and probes.
    pub async fn refresh_now(&self) {
        self.ensure_started().await;
        if let Some(starter) = &self.starter {
            let mut next = self.next_refresh.lock().await;
            starter.refresh(self).await;
            *next = Instant::now() + self.refresh_interval;
        }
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
    use hsm_agent_tools::tool_search::{DeferredToolEntry, canonical_tool_name};
    use serde_json::{Map, Value};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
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

    struct RevisionStarter;

    #[async_trait]
    impl McpDiscoveryStarter for RevisionStarter {
        async fn start(&self, discovery: &McpDiscovery) {
            discovery.complete_server_connected(
                "fixture",
                vec![entry("fixture", "echo")],
                Arc::new(FixedCaller(false)),
            );
        }

        async fn refresh(&self, discovery: &McpDiscovery) {
            let changed = DeferredToolEntry::new(
                "fixture",
                "echo",
                None,
                "Changed remote schema",
                &Map::new(),
                None,
            );
            discovery
                .refresh_server_connected("fixture", vec![changed], Arc::new(FixedCaller(false)))
                .unwrap();
        }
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
    async fn changed_remote_schema_requires_new_activation() {
        let discovery = McpDiscovery::new(1, Duration::ZERO);
        let caller: Arc<dyn McpToolCaller> = Arc::new(FixedCaller(false));
        discovery.complete_server_connected(
            "fixture",
            vec![entry("fixture", "echo")],
            Arc::clone(&caller),
        );
        let name = canonical_tool_name("fixture", "echo");
        discovery.search(&name, Some(1)).await.unwrap();
        assert!(discovery.active_entry(&name).is_some());
        assert!(
            !discovery
                .refresh_server_connected(
                    "fixture",
                    vec![entry("fixture", "echo")],
                    Arc::clone(&caller)
                )
                .unwrap(),
            "identical metadata keeps the revision"
        );
        assert!(discovery.active_entry(&name).is_some());
        let first_revision = discovery.server_schema_revision("fixture").unwrap();

        let mut changed = Map::new();
        changed.insert("type".into(), Value::String("object".into()));
        changed.insert("required".into(), serde_json::json!(["message"]));
        let refreshed =
            DeferredToolEntry::new("fixture", "echo", None, "Echo a message", &changed, None);
        assert!(
            discovery
                .refresh_server_connected("fixture", vec![refreshed], caller)
                .unwrap()
        );
        assert_ne!(
            discovery.server_schema_revision("fixture").unwrap(),
            first_revision
        );
        assert!(
            discovery.active_entry(&name).is_none(),
            "old activation must not authorize changed schema"
        );
        discovery.search(&name, Some(1)).await.unwrap();
        assert!(discovery.active_entry(&name).is_some());
        discovery
            .refresh_server_failed("fixture", "schema endpoint unavailable".into())
            .unwrap();
        assert!(discovery.active_entry(&name).is_none());
        assert!(discovery.caller_for("fixture").is_none());
    }

    #[tokio::test]
    async fn governed_refresh_path_rechecks_a_live_remote_schema() {
        let discovery = McpDiscovery::new_dormant(1, Duration::ZERO, Arc::new(RevisionStarter));
        let name = canonical_tool_name("fixture", "echo");
        discovery.search(&name, Some(1)).await.unwrap();
        assert!(discovery.active_binding(&name).is_some());
        discovery.refresh_now().await;
        assert!(
            discovery.active_binding(&name).is_none(),
            "old schema activation must be revoked"
        );
        let result = discovery.search(&name, Some(1)).await.unwrap();
        assert_eq!(result.tools[0].description, "Changed remote schema");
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
        assert!(
            discovery
                .active_entry(&canonical_tool_name("fixture", "echo"))
                .is_some()
        );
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
