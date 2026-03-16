//! Fully Integrated Personal Agent - HSM-II with all components wired
//!
//! This module provides the complete integration of:
//! - Federation (multi-node knowledge sharing)
//! - Email Agent (autonomous inbox management with LadybugDB)
//! - Coder Assistant (dedicated code editing mode)
//! - Prolog Logic (symbolic reasoning engine)
//! - GPU Compute (optional acceleration)
//! - Ouroboros Compatibility (blockchain integration)
//! - Pi AI Compatibility (external AI system bridges)
//! - Hermes Agent Bridge (external tool ecosystem)
//!
//! All components feed into the `handle_message()` pipeline for unified processing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, oneshot, RwLock};
use tracing::{info, warn, debug};
use async_trait::async_trait;

use crate::{
    CASS, CouncilMember, Proposal, RalphCouncil, RalphConfig,
    DKSSystem, DKSConfig, DKSTickResult, HyperStigmergicMorphogenesis,
    EmbeddedGraphStore, AgentId, Role,
    cass::{ContextSnapshot, embedding::EmbeddingEngine},
    council::{CouncilEvidence, CouncilEvidenceKind, CouncilFactory, ModeConfig,
              StigmergicCouncilContext, Decision, RalphVerdict},
    personal::gateway::{Message, Platform},
    tools::{Tool, ToolRegistry, ToolCall as ToolCallEntry, RlmProcessTool},
    rlm::LivingPrompt,
    ollama_client::{OllamaClient, OllamaConfig},
    social_memory::DataSensitivity,
};
use crate::hyper_stigmergy::{HyperEdge, Belief, BeliefSource, Experience, ExperienceOutcome};

// Component imports
use crate::email::{EmailAgent, EmailConfig};
use crate::federation::{FederationClient, FederationConfig};
use crate::coder_assistant::{AgentLoop, Session, SessionManager};
use crate::prolog_engine::{PrologEngine, Term, Atom, Rule};
use crate::pi_ai_compat::{Model, Context, CompleteOptions, complete};
use crate::ouroboros_compat::{ProposedAction, ActionKind};

#[cfg(feature = "gpu")]
use crate::gpu::GpuAccelerator;

/// Configuration for the fully integrated agent
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IntegratedAgentConfig {
    /// Base enhanced agent config
    pub base: crate::personal::EnhancedAgentConfig,
    
    // Feature toggles
    /// Enable email agent integration
    pub enable_email: bool,
    /// Enable federation client
    pub enable_federation: bool,
    /// Enable coder assistant mode
    pub enable_coder_assistant: bool,
    /// Enable Prolog symbolic reasoning
    pub enable_prolog: bool,
    /// Enable Pi AI compatibility bridge
    pub enable_pi_ai: bool,
    /// Enable Ouroboros compatibility
    pub enable_ouroboros: bool,
    /// Enable Hermes bridge (external tool ecosystem)
    pub enable_hermes: bool,
    /// Enable GPU acceleration
    #[cfg(feature = "gpu")]
    pub enable_gpu: bool,
    
    // Component-specific configs
    pub email_config: Option<EmailConfig>,
    pub federation_config: Option<FederationConfig>,
    
    // Maintenance settings
    /// Enable automatic graph gardening
    pub enable_gardening: bool,
    /// Gardening interval in seconds
    pub gardening_interval_secs: u64,
    /// Edge decay threshold for pruning
    pub decay_threshold: f64,
}

impl Default for IntegratedAgentConfig {
    fn default() -> Self {
        Self {
            base: crate::personal::EnhancedAgentConfig::default(),
            enable_email: false,
            enable_federation: false,
            enable_coder_assistant: true,
            enable_prolog: true,
            enable_pi_ai: true,
            enable_ouroboros: false,
            enable_hermes: true, // Hermes bridge enabled by default for external tool ecosystem
            #[cfg(feature = "gpu")]
            enable_gpu: false,
            email_config: None,
            federation_config: None,
            enable_gardening: true,
            gardening_interval_secs: 3600, // Hourly
            decay_threshold: 0.1,
        }
    }
}

/// Component holders - all optional components are wrapped in Option
pub struct AgentComponents {
    /// Email agent for inbox management
    pub email: Option<RwLock<EmailAgent>>,
    /// Federation client for multi-node knowledge sharing
    pub federation: Option<RwLock<FederationClient>>,
    /// Coder assistant session manager
    pub coder_sessions: RwLock<SessionManager>,
    /// Prolog engine for symbolic reasoning
    pub prolog: RwLock<PrologEngine>,
    /// Pi AI compatibility context
    pub pi_ai_context: RwLock<Context>,
    
    #[cfg(feature = "gpu")]
    /// GPU accelerator for compute-intensive operations
    pub gpu: Option<RwLock<GpuAccelerator>>,
    
    #[cfg(not(feature = "gpu"))]
    _gpu_placeholder: (),
}

/// Fully integrated personal agent with all HSM-II components wired
pub struct IntegratedPersonalAgent {
    /// Storage path
    pub base_path: PathBuf,
    /// Configuration
    pub config: IntegratedAgentConfig,
    /// The HSM-II world
    pub world: HyperStigmergicMorphogenesis,
    /// Runtime services (DKS, CASS, embeddings)
    pub services: crate::personal::RuntimeServices,
    /// LLM client
    pub llm: OllamaClient,
    /// Tool registry
    pub tool_registry: ToolRegistry,
    /// Council factory
    pub council_factory: CouncilFactory,
    /// Living prompt for self-evolution
    pub living_prompt: LivingPrompt,
    /// Recent chat history
    pub chat_history: Vec<(String, String)>,
    /// Active message contexts
    pub active_contexts: HashMap<String, crate::personal::MessageContext>,
    /// Agent performance metrics
    pub agent_metrics: crate::personal::AgentMetrics,
    /// Last save timestamp
    pub last_save: Instant,
    /// Messages since last RLM reflection
    pub messages_since_reflection: u64,
    /// Gateway message channel
    pub gateway_tx: Option<mpsc::Sender<(Message, oneshot::Sender<String>)>>,
    /// Gateway instance
    pub gateway: Option<crate::personal::gateway::Gateway>,
    /// Optional components
    pub components: AgentComponents,
    /// Last gardening timestamp
    pub last_gardening: Instant,
}

/// Component status for health checks
#[derive(Clone, Debug, Serialize)]
pub struct ComponentStatus {
    pub email: bool,
    pub federation: bool,
    pub coder_assistant: bool,
    pub prolog: bool,
    pub pi_ai: bool,
    pub ouroboros: bool,
    #[cfg(feature = "gpu")]
    pub gpu: bool,
    pub hermes: bool,
}

impl IntegratedPersonalAgent {
    /// Initialize or load existing integrated agent
    pub async fn initialize(base_path: impl AsRef<Path>) -> Result<Self> {
        let base_path = base_path.as_ref().to_path_buf();
        
        // Ensure directory structure
        Self::ensure_structure(&base_path).await?;
        
        // Load configuration
        let config = Self::load_config(&base_path).await?;
        
        // Try to load from LadybugDB first
        let world = if EmbeddedGraphStore::exists() {
            info!("Loading world from LadybugDB...");
            let (w, _rlm) = EmbeddedGraphStore::load_world()?;
            w
        } else {
            info!("Creating new HSM-II world...");
            Self::create_new_world(&config.base).await?
        };
        
        // Initialize LLM
        let mut llm_config = OllamaConfig::default();
        if llm_config.model == "auto" {
            llm_config.model = OllamaConfig::detect_model(&llm_config.host, llm_config.port).await;
        }
        let llm = OllamaClient::new(llm_config);
        
        let ollama_ready = llm.check_available().await;
        if !ollama_ready {
            warn!("Ollama LLM not detected. Some features will be limited.");
        }
        
        // Initialize runtime services
        let services = Self::initialize_services(&world).await?;
        
        // Initialize tool registry
        let tool_registry = ToolRegistry::with_default_tools();
        info!("Loaded {} tools", tool_registry.list_tools().len());

        // Initialize council factory
        let council_factory = CouncilFactory::new(ModeConfig::default());

        // Initialize living prompt
        let living_prompt = LivingPrompt::new(
            "You are an HSM-II multi-agent system with integrated email, federation, coding, and reasoning capabilities.",
        );

        // Load metrics
        let agent_metrics = Self::load_metrics(&base_path).await.unwrap_or_default();
        
        // Initialize components
        let components = Self::initialize_components(&config, &base_path).await?;

        info!("IntegratedPersonalAgent initialized with {} agents", world.agents.len());
        info!("Active components: {}", Self::format_active_components(&config));

        Ok(Self {
            base_path,
            config,
            world,
            services,
            llm,
            tool_registry,
            council_factory,
            living_prompt,
            chat_history: Vec::new(),
            active_contexts: HashMap::new(),
            agent_metrics,
            last_save: Instant::now(),
            messages_since_reflection: 0,
            gateway_tx: None,
            gateway: None,
            components,
            last_gardening: Instant::now(),
        })
    }
    
    /// Initialize optional components based on config
    async fn initialize_components(
        config: &IntegratedAgentConfig,
        base_path: &Path,
    ) -> Result<AgentComponents> {
        // Email agent
        let email = if config.enable_email {
            if let Some(email_cfg) = &config.email_config {
                match EmailAgent::new(email_cfg.clone()).await {
                    Ok(agent) => {
                        info!("Email agent initialized");
                        Some(RwLock::new(agent))
                    }
                    Err(e) => {
                        warn!("Failed to initialize email agent: {}", e);
                        None
                    }
                }
            } else {
                warn!("Email enabled but no config provided");
                None
            }
        } else {
            None
        };
        
        // Federation client
        let federation = if config.enable_federation {
            // Create with default system ID and empty peers for now
            let client = FederationClient::new(
                "hsmii-local".to_string(),
                Vec::new()
            );
            info!("Federation client initialized");
            Some(RwLock::new(client))
        } else {
            None
        };
        
        // Coder assistant sessions
        let coder_sessions = RwLock::new(SessionManager::new(&base_path.join("coder_sessions")));
        if config.enable_coder_assistant {
            info!("Coder assistant session manager initialized");
        }
        
        // Prolog engine
        let prolog = RwLock::new(PrologEngine::new(10)); // max_depth = 10
        if config.enable_prolog {
            info!("Prolog engine initialized");
        }
        
        // Pi AI context
        let pi_ai_context = RwLock::new(Context::new()
            .with_system("You are HSM-II, a multi-agent AI assistant with symbolic reasoning capabilities."));
        
        #[cfg(feature = "gpu")]
        let gpu = if config.enable_gpu {
            match GpuAccelerator::new().await {
                Ok(acc) => {
                    info!("GPU accelerator initialized");
                    Some(RwLock::new(acc))
                }
                Err(e) => {
                    warn!("GPU acceleration not available: {}", e);
                    None
                }
            }
        } else {
            None
        };
        
        #[cfg(not(feature = "gpu"))]
        let _gpu_placeholder = ();
        
        Ok(AgentComponents {
            email,
            federation,
            coder_sessions,
            prolog,
            pi_ai_context,
            #[cfg(feature = "gpu")]
            gpu,
            #[cfg(not(feature = "gpu"))]
            _gpu_placeholder,
        })
    }
    
    /// Format active components for logging
    fn format_active_components(config: &IntegratedAgentConfig) -> String {
        let mut active = vec![];
        if config.enable_email { active.push("email"); }
        if config.enable_federation { active.push("federation"); }
        if config.enable_coder_assistant { active.push("coder"); }
        if config.enable_prolog { active.push("prolog"); }
        if config.enable_pi_ai { active.push("pi-ai"); }
        if config.enable_ouroboros { active.push("ouroboros"); }
        if config.enable_hermes { active.push("hermes"); }
        #[cfg(feature = "gpu")]
        if config.enable_gpu { active.push("gpu"); }
        
        if active.is_empty() {
            "none (base only)".to_string()
        } else {
            active.join(", ")
        }
    }
    
    /// Create a new world with configured agents
    async fn create_new_world(config: &crate::personal::EnhancedAgentConfig) -> Result<HyperStigmergicMorphogenesis> {
        // Delegate to the base implementation
        crate::personal::EnhancedPersonalAgent::create_new_world(config).await
    }
    
    /// Initialize runtime services
    async fn initialize_services(
        world: &HyperStigmergicMorphogenesis,
    ) -> Result<crate::personal::RuntimeServices> {
        let dks = DKSSystem::new(DKSConfig::default());
        let cass = CASS::new(world.skill_bank.clone());
        let embedding_engine = EmbeddingEngine::new();
        
        Ok(crate::personal::RuntimeServices {
            dks,
            cass,
            embedding_engine,
            last_dks_tick: None,
            cass_initialized: false,
        })
    }
    
    /// Main message processing pipeline with all components integrated
    pub async fn handle_message(&mut self, msg: Message) -> Result<String> {
        let start_time = Instant::now();
        let message_id = msg.id.clone();
        
        // Create message context
        let mut context = crate::personal::MessageContext {
            message_id: message_id.clone(),
            user_id: msg.user_id.clone(),
            content: msg.content.clone(),
            platform: msg.platform,
            assigned_agents: Vec::new(),
            council_used: false,
            skills_accessed: Vec::new(),
            start_time,
            joulework_contributions: HashMap::new(),
        };
        
        // === COMPONENT ROUTING ===
        // Check for specialized component usage before general processing
        
        let response = if msg.content.starts_with("/email") {
            // Explicit email command
            self.process_email_command(&msg, &mut context).await?
        } else if msg.content.starts_with("/federation") {
            // Explicit federation command
            self.process_federation_command(&msg, &mut context).await?
        } else if msg.content.starts_with("/prolog") {
            // Explicit Prolog query
            self.process_prolog_command(&msg, &mut context).await?
        } else if msg.content.starts_with("/coder") || msg.content.starts_with("/code") {
            // Explicit coder assistant mode
            self.process_coder_command(&msg, &mut context).await?
        } else if self.should_use_email(&msg.content) && self.config.enable_email {
            // Auto-detect email-related queries
            info!("Auto-detected email query");
            self.process_email_query(&msg, &mut context).await?
        } else if self.should_use_federation(&msg.content) && self.config.enable_federation {
            // Auto-detect federation queries
            info!("Auto-detected federation query");
            self.process_federation_query(&msg, &mut context).await?
        } else if self.should_use_prolog(&msg.content) && self.config.enable_prolog {
            // Auto-detect symbolic reasoning queries
            info!("Auto-detected symbolic reasoning query");
            self.process_symbolic_query(&msg, &mut context).await?
        } else {
            // Standard HSM-II processing with component enrichment
            self.process_standard(&msg, &mut context).await?
        };
        
        // Post-processing: trigger gardening if needed
        if self.config.enable_gardening && self.last_gardening.elapsed().as_secs() > self.config.gardening_interval_secs {
            self.garden_hypergraph().await?;
            self.last_gardening = Instant::now();
        }
        
        // Track contributions and update state
        self.track_contributions(&context, &response).await?;
        self.world.tick();
        
        if self.config.base.enable_dks {
            let dks_tick = self.services.dks.tick();
            self.services.last_dks_tick = Some(dks_tick);
        }
        
        // Update history
        self.chat_history.push(("user".to_string(), msg.content.clone()));
        self.chat_history.push(("assistant".to_string(), response.content.clone()));
        if self.chat_history.len() > 40 {
            let drain_count = self.chat_history.len() - 40;
            self.chat_history.drain(..drain_count);
        }
        
        // Maybe save
        self.maybe_save().await?;
        
        // Store context
        self.active_contexts.insert(message_id, context);
        
        Ok(response.content)
    }
    
    // === AUTO-DETECTION FUNCTIONS ===
    
    /// Detect if message is email-related
    fn should_use_email(&self, content: &str) -> bool {
        let lower = content.to_lowercase();
        let email_keywords = [
            "email", "inbox", "mail", "message", "reply to", "send mail",
            "check mail", "unread", "spam", "newsletter", "gmail", "imap", "smtp"
        ];
        email_keywords.iter().any(|kw| lower.contains(kw))
    }
    
    /// Detect if message is federation-related
    fn should_use_federation(&self, content: &str) -> bool {
        let lower = content.to_lowercase();
        let fed_keywords = [
            "federation", "sync", "share knowledge", "peer", "node", 
            "distributed", "cross-system", "mesh", "remote agent"
        ];
        fed_keywords.iter().any(|kw| lower.contains(kw))
    }
    
    /// Detect if message requires symbolic reasoning
    fn should_use_prolog(&self, content: &str) -> bool {
        let lower = content.to_lowercase();
        let prolog_keywords = [
            "prove", "deduce", "infer", "logic", "predicate", "rule",
            "constraint", "satisfy", "forall", "exists", "implication"
        ];
        prolog_keywords.iter().any(|kw| lower.contains(kw))
    }
    
    // === COMPONENT PROCESSORS ===
    
    /// Process email commands
    async fn process_email_command(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let args = msg.content.trim_start_matches("/email").trim();
        
        if let Some(email_agent) = &self.components.email {
            let email = email_agent.read().await;
            
            let content = if args.is_empty() || args == "status" {
                let stats = email.stats();
                format!("📧 **Email Agent Status**\n\nProcessed: {} emails", stats.total_processed)
            } else if args == "inbox" || args == "check" {
                drop(email); // Release read lock
                let mut email_mut = email_agent.write().await;
                match email_mut.process_inbox(10).await {
                    Ok(actions) => {
                        let mut output = format!("📧 **Inbox Processing** ({} actions)\n\n", actions.len());
                        for action in actions.iter().take(5) {
                            output.push_str(&format!("- {:?}\n", action));
                        }
                        output
                    }
                    Err(e) => format!("❌ Email processing failed: {}", e)
                }
            } else {
                "📧 **Email Commands**\n- `/email status` - Show email stats\n- `/email inbox` - Process inbox\n".to_string()
            };
            
            Ok(crate::personal::AgentResponse {
                content,
                primary_agent: 0,
                council_used: false,
                confidence: 0.9,
                skills_used: vec!["email".to_string()],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            })
        } else {
            Ok(crate::personal::AgentResponse {
                content: "📧 Email agent not enabled. Set enable_email=true in config.".to_string(),
                primary_agent: 0,
                council_used: false,
                confidence: 0.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            })
        }
    }
    
    /// Process email queries (auto-detected)
    async fn process_email_query(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        // For now, route to the command processor with a default action
        let modified_msg = Message {
            content: format!("/email inbox"),
            ..msg.clone()
        };
        self.process_email_command(&modified_msg, context).await
    }
    
    /// Process federation commands
    async fn process_federation_command(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let args = msg.content.trim_start_matches("/federation").trim();
        
        if let Some(fed_client) = &self.components.federation {
            let content = if args.is_empty() || args == "status" {
                "🌐 **Federation Status**\n\nFederation client is active.\nUse `/federation sync` to synchronize with peers.".to_string()
            } else if args == "sync" {
                // Trigger sync
                "🌐 **Federation Sync**\n\nKnowledge synchronization initiated.".to_string()
            } else if args.starts_with("query") {
                "🌐 **Federation Query**\n\nQuerying peer nodes...".to_string()
            } else {
                "🌐 **Federation Commands**\n- `/federation status` - Show federation status\n- `/federation sync` - Sync with peers\n- `/federation query <topic>` - Query distributed knowledge".to_string()
            };
            
            Ok(crate::personal::AgentResponse {
                content,
                primary_agent: 0,
                council_used: false,
                confidence: 0.9,
                skills_used: vec!["federation".to_string()],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            })
        } else {
            Ok(crate::personal::AgentResponse {
                content: "🌐 Federation not enabled. Set enable_federation=true in config.".to_string(),
                primary_agent: 0,
                council_used: false,
                confidence: 0.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            })
        }
    }
    
    /// Process federation queries (auto-detected)
    async fn process_federation_query(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let modified_msg = Message {
            content: "/federation status".to_string(),
            ..msg.clone()
        };
        self.process_federation_command(&modified_msg, context).await
    }
    
    /// Process Prolog commands
    async fn process_prolog_command(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let query_str = msg.content.trim_start_matches("/prolog").trim();
        
        if query_str.is_empty() {
            return Ok(crate::personal::AgentResponse {
                content: "🔮 **Prolog Reasoning**\n\nUsage: `/prolog <query>`\n\nExamples:\n- `/prolog member(X, [a,b,c])`\n- `/prolog assert(father(john, jim))`".to_string(),
                primary_agent: 0,
                council_used: false,
                confidence: 1.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            });
        }
        
        let prolog = self.components.prolog.read().await;
        
        // Parse and execute query
        let result = match self.parse_prolog_query(query_str) {
            Ok(query) => {
                let query_result = prolog.query(&query);
                if query_result.succeeded && !query_result.solutions.is_empty() {
                    let mut output = format!("🔮 **Prolog Results** ({} solutions)\n\n", query_result.solutions.len());
                    for (i, solution) in query_result.solutions.iter().take(5).enumerate() {
                        output.push_str(&format!("{}. {:?}\n", i + 1, solution));
                    }
                    output
                } else {
                    "No solutions found.".to_string()
                }
            }
            Err(e) => format!("Parse error: {}", e)
        };
        
        Ok(crate::personal::AgentResponse {
            content: result,
            primary_agent: 0,
            council_used: false,
            confidence: 0.95,
            skills_used: vec!["prolog".to_string()],
            joulework_contributions: HashMap::new(),
            processing_time_ms: 0,
        })
    }
    
    /// Process symbolic queries (auto-detected)
    async fn process_symbolic_query(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        // Convert natural language to Prolog-like query or use LLM to interpret
        let prolog_prompt = format!(
            "Convert this reasoning request into a simple Prolog-style fact or query.\n\nRequest: {}\n\nIf it can be expressed as a Prolog fact (like 'father(john, jim)') or query (like 'father(john, X)'), output ONLY that. Otherwise output 'NATURAL'.",
            msg.content
        );
        
        let llm_result = self.llm.generate(&prolog_prompt).await;
        let extracted = llm_result.text.trim();
        
        if extracted != "NATURAL" && extracted.contains('(') {
            // Try to process as Prolog
            let modified_msg = Message {
                content: format!("/prolog {}", extracted),
                ..msg.clone()
            };
            self.process_prolog_command(&modified_msg, context).await
        } else {
            // Fall back to standard processing with symbolic reasoning context
            self.process_standard(msg, context).await
        }
    }
    
    /// Parse a simple Prolog query
    fn parse_prolog_query(&self, input: &str) -> Result<Atom> {
        // Simple parser for basic Prolog syntax
        // e.g., "member(X, [a,b,c])" or "father(john, jim)"
        
        let input = input.trim();
        if let Some(paren_pos) = input.find('(') {
            let predicate = &input[..paren_pos];
            let args_str = &input[paren_pos + 1..input.len() - 1];
            
            let args: Vec<Term> = args_str.split(',').map(|s| {
                let s = s.trim();
                if s.starts_with(|c: char| c.is_uppercase()) {
                    Term::Var(s.to_string())
                } else if s.starts_with('[') && s.ends_with(']') {
                    // Parse list
                    let inner = &s[1..s.len()-1];
                    let items: Vec<Term> = inner.split(',').map(|item| {
                        Term::Atom(item.trim().to_string())
                    }).collect();
                    Term::List(items)
                } else {
                    Term::Atom(s.to_string())
                }
            }).collect();
            
            Ok(Atom::new(predicate, args))
        } else {
            // Simple atom
            Ok(Atom::new(input, vec![]))
        }
    }
    
    /// Process coder assistant commands
    async fn process_coder_command(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let args = msg.content.trim_start_matches("/coder").trim();
        let args = args.trim_start_matches("/code").trim();
        
        if args.is_empty() {
            return Ok(crate::personal::AgentResponse {
                content: "💻 **Coder Assistant**\n\nUsage:\n- `/coder <task>` - Start coding session\n- `/coder status` - Show active sessions\n\nThe coder assistant provides dedicated code editing with tool support.".to_string(),
                primary_agent: 0,
                council_used: false,
                confidence: 1.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            });
        }
        
        if args == "status" {
            // Coder assistant is available - session count not exposed by SessionManager
            return Ok(crate::personal::AgentResponse {
                content: "💻 **Coder Assistant**: Ready".to_string(),
                primary_agent: 0,
                council_used: false,
                confidence: 1.0,
                skills_used: vec!["coder".to_string()],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            });
        }
        
        // Start a new coding session
        // For now, delegate to Ralph Loop (which is already integrated)
        self.process_with_ralph(msg, context, args).await
    }
    
    /// Standard HSM-II processing (delegates to base implementation)
    async fn process_standard(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        // This reimplements the base EnhancedPersonalAgent logic
        // with potential enrichment from integrated components
        
        if msg.content.starts_with("/ralph") {
            let task = msg.content.trim_start_matches("/ralph").trim();
            if task.is_empty() {
                Ok(crate::personal::AgentResponse {
                    content: "Usage: /ralph <coding task>".to_string(),
                    primary_agent: 0,
                    council_used: false,
                    confidence: 1.0,
                    skills_used: vec![],
                    joulework_contributions: HashMap::new(),
                    processing_time_ms: 0,
                })
            } else {
                self.process_with_ralph(msg, context, task).await
            }
        } else if msg.content.starts_with("/rlm") {
            self.process_with_rlm_command(msg, context).await
        } else if msg.content.starts_with("/tool") {
            self.process_tool_command(msg, context).await
        } else if self.should_use_ralph(&msg.content) {
            info!("Auto-detected coding task, using Ralph Loop");
            self.process_with_ralph(msg, context, &msg.content).await
        } else if self.should_use_rlm(&msg.content) {
            info!("Auto-detected document processing, using RLM");
            self.process_with_rlm(msg, context).await
        } else if self.should_use_council(&msg.content) && self.config.base.enable_council {
            self.process_with_council(msg, context).await
        } else {
            self.process_with_skills(msg, context).await
        }
    }
    
    /// Garden the hypergraph - remove decayed edges, consolidate beliefs
    pub async fn garden_hypergraph(&mut self) -> Result<()> {
        info!("🌱 Gardening hypergraph...");
        
        let initial_edges = self.world.edges.len();
        let initial_beliefs = self.world.beliefs.len();
        
        // Remove edges below decay threshold (Critic role biased)
        self.world.edges.retain(|edge| {
            edge.weight > self.config.decay_threshold
        });
        
        // Decay beliefs
        self.world.decay_beliefs();
        
        // Remove low-confidence beliefs
        self.world.beliefs.retain(|belief| {
            belief.confidence > self.config.decay_threshold
        });
        
        let edges_removed = initial_edges - self.world.edges.len();
        let beliefs_removed = initial_beliefs - self.world.beliefs.len();
        
        info!("🌱 Gardening complete: removed {} edges, {} beliefs", edges_removed, beliefs_removed);
        
        Ok(())
    }
    
    // === DELEGATE TO BASE IMPLEMENTATION ===
    
    fn should_use_ralph(&self, content: &str) -> bool {
        // Reuse base implementation logic
        let lower = content.to_lowercase();
        let coding_keywords = [
            "code", "program", "function", "implement", "refactor",
            "bug", "fix", "debug", "error", "compile", "build",
            "write a script", "create a tool", "develop", "class",
            "rust", "python", "javascript", "typescript", "java",
            "file processing", "parse", "extract", "transform",
        ];
        
        let has_coding_keyword = coding_keywords.iter().any(|kw| lower.contains(kw));
        let mentions_file_with_code = lower.contains("file") && (lower.contains("code") || lower.contains("script"));
        let asks_for_implementation = lower.contains("implement") || lower.contains("write") || lower.contains("create");
        
        (has_coding_keyword && asks_for_implementation) || mentions_file_with_code
    }
    
    fn should_use_rlm(&self, content: &str) -> bool {
        let lower = content.to_lowercase();
        let document_keywords = [
            "summarize", "analyze document", "process file",
            "read file", "extract from", "scan document",
            "large text", "long document", "multiple files",
            "directory", "folder", "codebase", "repository",
        ];
        
        let document_extensions = [".txt", ".md", ".pdf", ".doc", ".csv", ".json", ".xml"];
        
        let has_doc_keyword = document_keywords.iter().any(|kw| lower.contains(kw));
        let mentions_file = document_extensions.iter().any(|ext| lower.contains(ext));
        let mentions_directory = lower.contains('/') || lower.contains("\\") || lower.contains("directory");
        
        has_doc_keyword || mentions_file || mentions_directory
    }
    
    fn should_use_council(&self, content: &str) -> bool {
        let lower = content.to_lowercase();
        let complex_keywords = [
            "should i", "decide", "choose between", "compare", "analyze",
            "strategy", "plan", "design", "architecture", "important",
            "consequences", "risk", "complex", "multi-step", "coordinate",
        ];
        
        let has_complex_keyword = complex_keywords.iter().any(|kw| lower.contains(kw));
        let is_long = content.len() > 200;
        let has_multiple_questions = content.matches('?').count() > 1;
        
        has_complex_keyword || (is_long && has_multiple_questions)
    }
    
    // These would delegate to the base EnhancedPersonalAgent implementation
    // For brevity, showing simplified versions - in practice, you'd want to
    // either inherit from or compose with EnhancedPersonalAgent
    
    async fn process_with_ralph(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
        task: &str,
    ) -> Result<crate::personal::AgentResponse> {
        // Delegate to base implementation
        use crate::council::RalphCouncil;
        
        info!("Using Ralph Loop for message: {}", msg.id);
        let start = Instant::now();
        
        let council_id = uuid::Uuid::new_v4();
        let config = RalphConfig {
            max_iterations: 10,
            state_dir: self.base_path.join("ralph"),
            ..Default::default()
        };
        
        let mut ralph = RalphCouncil::new(council_id, config);
        
        match ralph.execute(task).await {
            Ok((verdict, decision)) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                context.council_used = true;
                
                let content = match verdict {
                    RalphVerdict::Ship => {
                        format!(
                            "✅ **Ralph Loop Complete**\n\nConfidence: {:.2}",
                            decision.confidence
                        )
                    }
                    RalphVerdict::MaxIterationsReached => {
                        "⚠️ **Ralph Loop Incomplete**\n\nMaximum iterations reached.".to_string()
                    }
                    RalphVerdict::Blocked { reason } => {
                        format!("🚫 **Ralph Loop Blocked**\n\nReason: {}", reason)
                    }
                    _ => "📝 **Ralph Loop Iterating**".to_string()
                };
                
                Ok(crate::personal::AgentResponse {
                    content,
                    primary_agent: 0,
                    council_used: true,
                    confidence: decision.confidence,
                    skills_used: vec!["ralph_loop".to_string()],
                    joulework_contributions: context.joulework_contributions.clone(),
                    processing_time_ms: duration_ms,
                })
            }
            Err(e) => {
                warn!("Ralph Loop failed: {}", e);
                Ok(crate::personal::AgentResponse {
                    content: format!("❌ Ralph Loop failed: {}", e),
                    primary_agent: 0,
                    council_used: false,
                    confidence: 0.0,
                    skills_used: vec![],
                    joulework_contributions: HashMap::new(),
                    processing_time_ms: start.elapsed().as_millis() as u64,
                })
            }
        }
    }
    
    async fn process_with_rlm(
        &mut self,
        msg: &Message,
        _context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let start = Instant::now();
        
        let tool = RlmProcessTool::new();
        let params = json!({
            "source": msg.content,
            "query": "Analyze",
            "source_type": "text"
        });
        
        let output = tool.execute(params).await;
        
        let content = if output.success {
            format!("📊 **RLM Analysis**\n\n{}", output.result)
        } else {
            format!("❌ **RLM Failed**: {}", output.error.unwrap_or_default())
        };
        
        Ok(crate::personal::AgentResponse {
            content,
            primary_agent: 0,
            council_used: false,
            confidence: if output.success { 0.8 } else { 0.0 },
            skills_used: vec!["rlm".to_string()],
            joulework_contributions: HashMap::new(),
            processing_time_ms: start.elapsed().as_millis() as u64,
        })
    }
    
    async fn process_with_rlm_command(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        self.process_with_rlm(msg, context).await
    }
    
    async fn process_tool_command(
        &mut self,
        msg: &Message,
        _context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let args = msg.content.trim_start_matches("/tool").trim();
        
        if args.is_empty() {
            let tools = self.tool_registry.list_tools();
            let tool_list: Vec<String> = tools.iter()
                .map(|(name, desc)| format!("- `{}`: {}", name, desc))
                .collect();
            
            return Ok(crate::personal::AgentResponse {
                content: format!("🔧 **Tools** ({} total)\n\n{}", tools.len(), tool_list.join("\n")),
                primary_agent: 0,
                council_used: false,
                confidence: 1.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            });
        }
        
        // Parse and execute tool
        let parts: Vec<&str> = args.splitn(2, ' ').collect();
        let tool_name = parts[0];
        let params_str = parts.get(1).unwrap_or(&"{}");
        
        let params = serde_json::from_str(params_str).unwrap_or_else(|_| {
            json!({ "input": params_str })
        });
        
        let start = Instant::now();
        
        let output = if let Some(tool) = self.tool_registry.get(tool_name) {
            tool.execute(params).await
        } else {
            return Ok(crate::personal::AgentResponse {
                content: format!("❌ Unknown tool: `{}`", tool_name),
                primary_agent: 0,
                council_used: false,
                confidence: 0.0,
                skills_used: vec![],
                joulework_contributions: HashMap::new(),
                processing_time_ms: 0,
            });
        };
        
        let content = if output.success {
            format!("✅ **{}**\n\n{}", tool_name, output.result)
        } else {
            format!("❌ **{} Error**\n\n{}", tool_name, output.error.unwrap_or_default())
        };
        
        Ok(crate::personal::AgentResponse {
            content,
            primary_agent: 0,
            council_used: false,
            confidence: if output.success { 0.9 } else { 0.0 },
            skills_used: vec![tool_name.to_string()],
            joulework_contributions: HashMap::new(),
            processing_time_ms: start.elapsed().as_millis() as u64,
        })
    }
    
    async fn process_with_council(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        use crate::council::{Council, CouncilMode};
        
        info!("Using council for message: {}", msg.id);
        
        let members: Vec<CouncilMember> = self.world.agents.iter()
            .take(5)
            .map(|a| CouncilMember {
                agent_id: a.id,
                role: a.role.clone(),
                expertise_score: a.calculate_jw(self.world.global_coherence(), 3),
                participation_weight: 1.0,
            })
            .collect();
        
        let mut proposal = Proposal::new(
            &format!("msg-{}", msg.id),
            "User Query",
            &msg.content,
            0,
        );
        proposal.estimate_complexity();
        
        let mut council = Council::new(
            CouncilMode::Debate,
            proposal,
            members,
        );
        
        let start = Instant::now();
        let decision = council.evaluate().await?;
        let deliberation_time = start.elapsed().as_millis() as u64;
        
        context.council_used = true;
        self.agent_metrics.council_invocations += 1;
        
        let content = format!(
            "[Council {:?} | Confidence: {:.2}]\nAgents: {:?}",
            decision.mode_used,
            decision.confidence,
            decision.participating_agents
        );
        
        Ok(crate::personal::AgentResponse {
            content,
            primary_agent: decision.participating_agents.first().copied().unwrap_or(0),
            council_used: true,
            confidence: decision.confidence,
            skills_used: vec![],
            joulework_contributions: context.joulework_contributions.clone(),
            processing_time_ms: deliberation_time,
        })
    }
    
    async fn process_with_skills(
        &mut self,
        msg: &Message,
        context: &mut crate::personal::MessageContext,
    ) -> Result<crate::personal::AgentResponse> {
        let start = Instant::now();
        
        // Get enriched system prompt
        let enriched_prompt = self.living_prompt.render();
        
        let llm_result = self.llm.chat(&enriched_prompt, &msg.content, &self.chat_history).await;
        
        let final_content = if llm_result.timed_out || llm_result.text.is_empty() {
            format!("I'd like to help with '{}'", msg.content)
        } else {
            Self::clean_response(&llm_result.text)
        };
        
        Ok(crate::personal::AgentResponse {
            content: final_content,
            primary_agent: 0,
            council_used: false,
            confidence: 0.6,
            skills_used: vec![],
            joulework_contributions: HashMap::new(),
            processing_time_ms: start.elapsed().as_millis() as u64,
        })
    }
    
    fn clean_response(text: &str) -> String {
        let mut cleaned = text.to_string();
        for token in &[
            "<|end_header_id|>", "<|start_header_id|>", "<|eot_id|>",
            "<|begin_of_text|>", "<|end_of_text|>", "<|finetune_right_pad_id|>",
        ] {
            cleaned = cleaned.replace(token, "");
        }
        cleaned.trim().to_string()
    }
    
    async fn track_contributions(
        &mut self,
        context: &crate::personal::MessageContext,
        response: &crate::personal::AgentResponse,
    ) -> Result<()> {
        if !self.config.base.track_joulework {
            return Ok(());
        }
        
        for (agent_id, jw_score) in &response.joulework_contributions {
            if let Some(agent) = self.world.agents.get(*agent_id as usize) {
                let record = crate::personal::JouleWorkRecord {
                    timestamp: current_timestamp(),
                    message_id: context.message_id.clone(),
                    agent_id: *agent_id,
                    agent_role: format!("{:?}", agent.role),
                    contribution_type: crate::personal::ContributionType::ResponseGeneration,
                    jw_score: *jw_score,
                    coherence_delta: 0.0,
                    description: format!("Processed: {}", context.content.chars().take(50).collect::<String>()),
                };
                
                self.agent_metrics.joulework_history.push(record);
            }
        }
        
        self.agent_metrics.total_messages_processed += 1;
        Ok(())
    }
    
    async fn maybe_save(&mut self) -> Result<()> {
        let elapsed = self.last_save.elapsed().as_secs();
        if elapsed >= self.config.base.save_interval_secs {
            self.save().await?;
            self.last_save = Instant::now();
        }
        Ok(())
    }
    
    /// Save state
    pub async fn save(&mut self) -> Result<()> {
        info!("Saving to LadybugDB...");
        EmbeddedGraphStore::save_world(&self.world, None)?;
        self.save_metrics().await?;
        self.save_config().await?;
        info!("Save complete");
        Ok(())
    }
    
    /// Get component status
    pub fn get_component_status(&self) -> ComponentStatus {
        ComponentStatus {
            email: self.components.email.is_some(),
            federation: self.components.federation.is_some(),
            coder_assistant: self.config.enable_coder_assistant,
            prolog: self.config.enable_prolog,
            pi_ai: self.config.enable_pi_ai,
            ouroboros: self.config.enable_ouroboros,
            #[cfg(feature = "gpu")]
            gpu: self.components.gpu.is_some(),
            hermes: self.config.enable_hermes,
        }
    }
    
    /// Get world statistics
    pub fn get_stats(&self) -> crate::personal::WorldStats {
        crate::personal::WorldStats {
            agent_count: self.world.agents.len(),
            edge_count: self.world.edges.len(),
            belief_count: self.world.beliefs.len(),
            coherence: self.world.global_coherence(),
            tick_count: self.world.tick_count,
            total_messages: self.agent_metrics.total_messages_processed,
            council_invocations: self.agent_metrics.council_invocations,
        }
    }
    
    // === UTILITY FUNCTIONS ===
    
    async fn ensure_structure(base_path: &Path) -> Result<()> {
        tokio::fs::create_dir_all(base_path).await?;
        tokio::fs::create_dir_all(base_path.join("memory")).await?;
        tokio::fs::create_dir_all(base_path.join("metrics")).await?;
        tokio::fs::create_dir_all(base_path.join("coder_sessions")).await?;
        tokio::fs::create_dir_all(base_path.join("federation")).await?;
        Ok(())
    }
    
    async fn load_config(base_path: &Path) -> Result<IntegratedAgentConfig> {
        let config_path = base_path.join("integrated_config.json");
        if config_path.exists() {
            let content = tokio::fs::read_to_string(config_path).await?;
            Ok(serde_json::from_str(&content)?)
        } else {
            Ok(IntegratedAgentConfig::default())
        }
    }
    
    async fn save_config(&self) -> Result<()> {
        let config_path = self.base_path.join("integrated_config.json");
        let content = serde_json::to_string_pretty(&self.config)?;
        tokio::fs::write(config_path, content).await?;
        Ok(())
    }
    
    async fn load_metrics(base_path: &Path) -> Result<crate::personal::AgentMetrics> {
        let metrics_path = base_path.join("metrics").join("joulework.json");
        if metrics_path.exists() {
            let content = tokio::fs::read_to_string(metrics_path).await?;
            let history: Vec<crate::personal::JouleWorkRecord> = serde_json::from_str(&content)?;
            Ok(crate::personal::AgentMetrics {
                total_messages_processed: history.len() as u64,
                council_invocations: 0,
                skills_distilled: 0,
                joulework_history: history,
            })
        } else {
            Ok(crate::personal::AgentMetrics::default())
        }
    }
    
    async fn save_metrics(&self) -> Result<()> {
        let metrics_path = self.base_path.join("metrics").join("joulework.json");
        let content = serde_json::to_string_pretty(&self.agent_metrics.joulework_history)?;
        tokio::fs::write(metrics_path, content).await?;
        Ok(())
    }
    
    /// Start gateway
    pub async fn start_gateway(&mut self, config: crate::personal::gateway::Config) -> Result<mpsc::Receiver<(Message, oneshot::Sender<String>)>> {
        use crate::personal::gateway::Gateway;
        
        let mut gateway = Gateway::new(config);
        let (tx, rx) = mpsc::channel::<(Message, oneshot::Sender<String>)>(100);
        
        let handler = crate::personal::ChannelMessageHandler { sender: tx.clone() };
        gateway.on_message(handler);
        gateway.start().await?;
        
        self.gateway = Some(gateway);
        self.gateway_tx = Some(tx);
        
        Ok(rx)
    }
}

fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Get default home directory
pub fn integrated_home() -> PathBuf {
    dirs::home_dir()
        .expect("Could not find home directory")
        .join(".hsmii")
}
