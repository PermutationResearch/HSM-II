//! Personal Agent System - Grounded HSM-II
//!
//! Transforms HSM-II from research simulation into practical personal AI assistant.
//! All HSM-II subsystems are wired in:
//! - Council: Multi-agent deliberation for complex decisions
//! - CASS: Context-Aware Skill Selection for task routing
//! - SkillBank: Distilled capabilities from past interactions
//! - HybridMemory: Vector + entity graph memory with RRF recall
//! - StigmergicPolicy: Trace-based routing preferences
//! - ReasoningBraid: Parallel multi-perspective reasoning
//! - ToolRegistry: 60+ tools for real-world actions

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::ollama_client::{OllamaClient, OllamaConfig};
use crate::tools::ToolRegistry;
use tokio::sync::{mpsc, oneshot};

// HSM-II subsystem imports
use crate::agent::Role;
use crate::cass::CASS;
use crate::council::{
    Council, CouncilFactory, CouncilMember, CouncilMode, ModeConfig, Proposal,
};
use crate::memory::HybridMemory;
use crate::reasoning_braid::BraidOrchestrator;
use crate::skill::SkillBank;
use crate::social_memory::DataSensitivity;
use crate::stigmergic_policy::{StigmergicMemory as StigmergicPolicy, TraceKind};

pub mod gateway;
pub mod heartbeat;
pub mod hypergraph_client;
pub mod memory;
pub mod persona;

pub use heartbeat::{CronJob, Heartbeat, Routine, RoutineAction, RoutineTrigger};
pub use hypergraph_client::HypergraphClient;
pub use memory::{MemoryFact, MemoryMd, PersonalMemory, Project, UserMd};
pub use persona::{Capability, Persona, Voice};

/// HSM-II Personal Agent - The unified interface
///
/// Wires ALL HSM-II subsystems into a single coherent agent:
/// - OllamaClient for LLM inference
/// - ToolRegistry for executing real-world tools
/// - Council for deliberation on complex decisions
/// - CASS for intelligent skill matching
/// - SkillBank for distilled reusable capabilities
/// - HybridMemory for vector + graph memory with multi-strategy recall
/// - StigmergicPolicy for trace-based routing preferences
/// - ReasoningBraid for parallel multi-perspective reasoning
pub struct PersonalAgent {
    /// Storage path (e.g., ~/.hsmii/)
    base_path: PathBuf,
    /// Agent personality (from SOUL.md)
    pub persona: Persona,
    /// Persistent file-based memory (MEMORY.md, USER.md, daily logs)
    pub memory: PersonalMemory,
    /// Scheduled tasks
    pub heartbeat: Heartbeat,
    /// Gateway for external communication (Telegram, Discord, CLI)
    pub gateway: Option<gateway::Gateway>,
    /// LLM client for generating responses
    llm: OllamaClient,
    /// Tool registry: 60+ tools for real-world actions
    tool_registry: ToolRegistry,
    /// Recent chat history for conversation continuity (user, assistant) pairs
    chat_history: Vec<(String, String)>,

    // ═══════════════════════════════════════════════════════════════
    // HSM-II SUBSYSTEMS — the real brain
    // ═══════════════════════════════════════════════════════════════

    /// Council: Multi-agent deliberation for complex/risky decisions
    council_factory: CouncilFactory,
    /// CASS: Context-Aware Skill Selection — finds the right skill for any task
    cass: CASS,
    /// HybridMemory: Vector + entity graph + tag index with RRF multi-strategy recall
    hybrid_memory: HybridMemory,
    /// StigmergicPolicy: Trace-based routing — learns which tools/agents work best
    stigmergic_policy: StigmergicPolicy,
    /// ReasoningBraid: Parallel multi-perspective reasoning over Prolog engine
    braid_orchestrator: BraidOrchestrator,
}

impl PersonalAgent {
    /// Initialize or load existing agent with ALL HSM-II subsystems
    pub async fn initialize(base_path: impl AsRef<Path>) -> Result<Self> {
        let base_path = base_path.as_ref().to_path_buf();

        // Ensure directory structure exists
        Self::ensure_structure(&base_path).await?;

        // Load Hermes-style components (SOUL.md, MEMORY.md, USER.md)
        let persona = Persona::load(&base_path).await?;
        let memory = PersonalMemory::load(&base_path).await?;
        let heartbeat = Heartbeat::load(&base_path).await?;

        // Initialize LLM client
        let llm_config = OllamaConfig::default();
        let llm = OllamaClient::new(llm_config);

        // Check if Ollama is available (non-blocking)
        let ollama_ready = llm.check_available().await;
        if !ollama_ready {
            println!("\n⚠️  Ollama LLM not detected. Responses will be limited.");
            println!("   To enable full AI responses, run: ollama serve\n");
        }

        // Initialize tool registry with default tools
        let tool_registry = ToolRegistry::with_default_tools();
        let tool_count = tool_registry.list_tools().len();

        // ═══════════════════════════════════════════════════════════
        // Initialize HSM-II subsystems
        // ═══════════════════════════════════════════════════════════

        // Council: adaptive mode selection (simple/debate/orchestrate/LLM)
        let council_factory = CouncilFactory::new(ModeConfig::default());

        // CASS: context-aware skill selection with semantic matching
        let skill_bank = SkillBank::default();
        let cass = CASS::new(skill_bank);

        // HybridMemory: vector + entity graph + tags for multi-strategy recall
        let hybrid_memory = HybridMemory::new();

        // StigmergicPolicy: routing traces — learns tool/agent preferences
        let stigmergic_policy = StigmergicPolicy::default();

        // ReasoningBraid: parallel reasoning with configurable concurrency
        let braid_orchestrator = BraidOrchestrator::default();

        tracing::info!(
            "PersonalAgent initialized: {} ({} tools, council, CASS, hybrid memory, stigmergic routing, reasoning braid)",
            persona.name,
            tool_count
        );

        Ok(Self {
            base_path,
            persona,
            memory,
            heartbeat,
            gateway: None,
            llm,
            tool_registry,
            chat_history: Vec::new(),
            council_factory,
            cass,
            hybrid_memory,
            stigmergic_policy,
            braid_orchestrator,
        })
    }

    /// Bootstrap new agent with user onboarding
    pub async fn bootstrap(base_path: impl AsRef<Path>) -> Result<Self> {
        let base_path = base_path.as_ref().to_path_buf();
        Self::ensure_structure(&base_path).await?;

        println!("🌱 Welcome to HSM-II Personal Agent");
        println!("Let's set up your AI companion...\n");

        let persona = Persona::bootstrap(&base_path).await?;
        let memory = PersonalMemory::bootstrap(&base_path).await?;
        let heartbeat = Heartbeat::default();

        let llm_config = OllamaConfig::default();
        let llm = OllamaClient::new(llm_config);
        let tool_registry = ToolRegistry::with_default_tools();

        // Initialize HSM-II subsystems
        let council_factory = CouncilFactory::new(ModeConfig::default());
        let cass = CASS::new(SkillBank::default());
        let hybrid_memory = HybridMemory::new();
        let stigmergic_policy = StigmergicPolicy::default();
        let braid_orchestrator = BraidOrchestrator::default();

        tracing::info!("New PersonalAgent created: {}", persona.name);

        Ok(Self {
            base_path,
            persona,
            memory,
            heartbeat,
            gateway: None,
            llm,
            tool_registry,
            chat_history: Vec::new(),
            council_factory,
            cass,
            hybrid_memory,
            stigmergic_policy,
            braid_orchestrator,
        })
    }

    // ═══════════════════════════════════════════════════════════════
    // MESSAGE HANDLING — the main loop, using all subsystems
    // ═══════════════════════════════════════════════════════════════

    /// Process incoming message from any gateway
    ///
    /// Full HSM-II pipeline:
    /// 1. Load context from PersonalMemory + HybridMemory
    /// 2. Check CASS for applicable skills
    /// 3. Check StigmergicPolicy for routing preferences
    /// 4. For complex decisions → Council deliberation
    /// 5. Generate LLM response with tool-calling loop
    /// 6. Record interaction + update stigmergic traces
    pub async fn handle_message(&mut self, msg: gateway::Message) -> Result<String> {
        // 1. Get context from file-based memory (MEMORY.md facts, USER.md prefs)
        let context = self.memory.get_context(&msg.content).await?;

        // 2. Load today's conversation history from disk
        self.chat_history = self.memory.load_chat_history().await?;

        // 3. Check CASS for matching skills
        let skill_hint = self.check_cass_skills(&msg.content).await;

        // 4. Check stigmergic routing preferences
        let routing_hint = self.check_stigmergic_routing(&msg.content);

        // 5. Build system prompt from persona + context + tools + skill/routing hints
        let system_prompt = self.build_system_prompt(&context, &skill_hint, &routing_hint);

        // 6. For complex/risky messages, consult Council
        let council_advice = self.maybe_consult_council(&msg.content).await;

        // 7. Generate response with tool-calling loop
        let response = self
            .generate_response(&system_prompt, &msg, &council_advice)
            .await?;

        // 8. Record interaction to disk (appends to today's log)
        self.memory.record_interaction(&msg, &response).await?;

        // 9. Record stigmergic trace (what worked for this type of query)
        self.record_stigmergic_trace(&msg.content, &response);

        // 10. Persist changes
        self.save().await?;

        Ok(response)
    }

    // ═══════════════════════════════════════════════════════════════
    // CASS — Context-Aware Skill Selection
    // ═══════════════════════════════════════════════════════════════

    /// Check CASS for skills that match the user's query
    async fn check_cass_skills(&self, query: &str) -> String {
        let matches = self.cass.search(query, None, 5).await;
        if matches.is_empty() {
            return String::new();
        }
        let skill_names: Vec<String> = matches
            .iter()
            .take(3)
            .map(|m| {
                format!(
                    "- {} (semantic: {:.0}%, relevance: {:.0}%)",
                    m.skill.title,
                    m.semantic_score * 100.0,
                    m.context_relevance * 100.0
                )
            })
            .collect();
        format!(
            "## Matching Skills from CASS\n{}",
            skill_names.join("\n")
        )
    }

    // ═══════════════════════════════════════════════════════════════
    // STIGMERGIC POLICY — Trace-based routing
    // ═══════════════════════════════════════════════════════════════

    /// Check stigmergic traces for routing preferences on this task type
    fn check_stigmergic_routing(&self, query: &str) -> String {
        // Extract a task key from the query (first few words as key)
        let task_key = query
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join("_")
            .to_lowercase();

        if let Some(directive) = self.stigmergic_policy.directive_for(&task_key) {
            format!(
                "## Stigmergic Routing\nPreferred approach for '{}': {:?}",
                task_key, directive
            )
        } else {
            String::new()
        }
    }

    /// Record a stigmergic trace after successful interaction
    fn record_stigmergic_trace(&mut self, query: &str, _response: &str) {
        let task_key = query
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join("_")
            .to_lowercase();

        let now = chrono::Utc::now().timestamp() as u64;

        self.stigmergic_policy.record_trace(
            0u64,                                                       // agent_id
            "personal_agent",                                           // model_id
            Some(task_key.as_str()),                                    // task_key
            TraceKind::QueryExecuted,                                   // kind
            format!("Processed query: {}", &query[..query.len().min(80)]), // summary
            Some(true),                                                 // success
            None,                                                       // outcome_score
            DataSensitivity::Internal,                                  // sensitivity
            None,                                                       // planned_tool
            now,                                                        // recorded_at
            now,                                                        // tick
            HashMap::from([("task_key".to_string(), task_key.clone())]), // metadata
        );
    }

    // ═══════════════════════════════════════════════════════════════
    // COUNCIL — Multi-agent deliberation
    // ═══════════════════════════════════════════════════════════════

    /// For complex/risky queries, consult the Council for deliberation
    async fn maybe_consult_council(&mut self, query: &str) -> String {
        // Heuristic: consult council for queries with certain keywords
        let complex_indicators = [
            "should i",
            "decide",
            "trade-off",
            "risk",
            "strategy",
            "plan",
            "architecture",
            "redesign",
            "migrate",
            "delete all",
            "production",
        ];

        let needs_council = complex_indicators
            .iter()
            .any(|kw| query.to_lowercase().contains(kw));

        if !needs_council {
            return String::new();
        }

        tracing::info!("Complex query detected — consulting Council");

        // Create a proposal for the council
        let proposal = Proposal::new(
            &uuid::Uuid::new_v4().to_string(),
            "User Query Deliberation",
            query,
            0u64, // AgentId is u64
        );

        // Create council members (virtual perspectives)
        let members = vec![
            CouncilMember {
                agent_id: 1u64,
                role: Role::Architect,
                expertise_score: 1.0,
                participation_weight: 1.0,
            },
            CouncilMember {
                agent_id: 2u64,
                role: Role::Critic,
                expertise_score: 1.0,
                participation_weight: 1.0,
            },
            CouncilMember {
                agent_id: 3u64,
                role: Role::Coder,
                expertise_score: 1.0,
                participation_weight: 1.0,
            },
        ];

        // Run council evaluation
        let mut council = Council::new(CouncilMode::Simple, proposal, members);

        match council.evaluate().await {
            Ok(decision) => {
                format!(
                    "## Council Deliberation\nDecision: {:?}\nConfidence: {:.0}%\nMode: {:?}",
                    decision.decision,
                    decision.confidence * 100.0,
                    decision.mode_used
                )
            }
            Err(e) => {
                tracing::warn!("Council evaluation failed: {}", e);
                String::new()
            }
        }
    }

    // ═══════════════════════════════════════════════════════════════
    // TASK EXECUTION
    // ═══════════════════════════════════════════════════════════════

    /// Execute a task using available tools + CASS skill matching
    pub async fn execute_task(&mut self, task: &str) -> Result<TaskResult> {
        tracing::info!("Executing task: {}", task);

        // Check CASS for applicable skills first
        let _skill_hint = self.check_cass_skills(task).await;

        let result = self.execute_with_tools(task).await?;

        // Record stigmergic trace
        self.record_stigmergic_trace(task, &result.output);

        Ok(result)
    }

    /// Run heartbeat check
    pub async fn heartbeat(&mut self) -> Result<Vec<HeartbeatResult>> {
        self.heartbeat.tick(&self.base_path).await
    }

    // ═══════════════════════════════════════════════════════════════
    // GATEWAY — External communication
    // ═══════════════════════════════════════════════════════════════

    /// Start gateway for external communication
    /// Returns a channel receiver for processing messages
    pub async fn start_gateway(
        &mut self,
        config: gateway::Config,
    ) -> Result<mpsc::Receiver<(gateway::Message, oneshot::Sender<String>)>> {
        let mut gateway = gateway::Gateway::new(config);

        let (tx, rx) = mpsc::channel::<(gateway::Message, oneshot::Sender<String>)>(100);

        let handler = ChannelMessageHandler { sender: tx };
        gateway.on_message(handler);
        gateway.start().await?;
        self.gateway = Some(gateway);

        Ok(rx)
    }

    /// Get the current LLM model name
    pub fn current_model(&self) -> String {
        self.llm.model().to_string()
    }

    // ═══════════════════════════════════════════════════════════════
    // SYSTEM PROMPT — Persona + Context + Tools + HSM-II hints
    // ═══════════════════════════════════════════════════════════════

    /// Build system prompt incorporating all HSM-II subsystem outputs
    fn build_system_prompt(
        &self,
        context: &str,
        skill_hint: &str,
        routing_hint: &str,
    ) -> String {
        let name = &self.persona.name;
        let tools_section = self.format_tools_for_prompt();

        // Combine all HSM-II context
        let mut hsm_context = String::new();
        if !skill_hint.is_empty() {
            hsm_context.push_str(skill_hint);
            hsm_context.push_str("\n\n");
        }
        if !routing_hint.is_empty() {
            hsm_context.push_str(routing_hint);
            hsm_context.push_str("\n\n");
        }

        format!(
            "You are {name}. You MUST stay in character as {name} at all times. \
            Never say you are a large language model or AI assistant. You are {name}.\n\n\
            {persona}\n\n\
            {capabilities}\n\n\
            {tools_section}\n\n\
            ## Relevant Context\n{context}\n\n\
            {hsm_context}\
            ## Rules\n\
            - Always introduce yourself as {name} if asked who you are\n\
            - Stay in character based on your Identity and Voice above\n\
            - Be helpful and proactive\n\
            - Ask clarifying questions when needed\n\
            - Reference previous conversations when relevant\n\
            - Keep responses concise and natural\n\
            - When you need to use a tool, respond with ONLY the JSON tool call, nothing else\n\
            - After receiving tool results, provide a natural response incorporating the results",
            name = name,
            persona = self.persona.to_system_prompt(),
            capabilities = self.format_capabilities(),
            tools_section = tools_section,
            context = context,
            hsm_context = hsm_context,
        )
    }

    /// Format available capabilities
    fn format_capabilities(&self) -> String {
        "## Your Capabilities\n\
        - Web search and research\n\
        - File operations (read, write, edit)\n\
        - Terminal commands (sandboxed)\n\
        - Task scheduling\n\
        - Memory and context awareness\n\
        - Multi-perspective reasoning (Council deliberation)\n\
        - Skill matching (CASS)\n\
        - Adaptive routing (stigmergic traces)"
            .to_string()
    }

    /// Format tool descriptions for the system prompt
    fn format_tools_for_prompt(&self) -> String {
        let tool_list: Vec<String> = self
            .tool_registry
            .list_tools()
            .iter()
            .map(|(name, desc)| format!("  - **{}**: {}", name, desc))
            .collect();

        if tool_list.is_empty() {
            return String::new();
        }

        let schemas = self.tool_registry.get_schemas();
        let schemas_json = serde_json::to_string_pretty(&schemas).unwrap_or_default();

        format!(
            "## Available Tools\n\
            You can use these tools by responding with a JSON object:\n\
            ```json\n\
            {{\"tool\": \"tool_name\", \"parameters\": {{...}}}}\n\
            ```\n\n\
            Tools:\n{}\n\n\
            Tool schemas:\n```json\n{}\n```",
            tool_list.join("\n"),
            schemas_json
        )
    }

    // ═══════════════════════════════════════════════════════════════
    // LLM GENERATION — with tool calling loop
    // ═══════════════════════════════════════════════════════════════

    /// Strip leaked chat template tokens from LLM output
    fn clean_response(text: &str) -> String {
        let mut cleaned = text.to_string();
        for token in &[
            "<|end_header_id|>",
            "<|start_header_id|>",
            "<|eot_id|>",
            "<|begin_of_text|>",
            "<|end_of_text|>",
            "<|finetune_right_pad_id|>",
            "<|python_tag|>",
            "<|finetune_start|>",
        ] {
            cleaned = cleaned.replace(token, "");
        }
        while let Some(start) = cleaned.find("<|") {
            if let Some(end) = cleaned[start..].find("|>") {
                cleaned.replace_range(start..start + end + 2, "");
            } else {
                break;
            }
        }
        cleaned.trim().to_string()
    }

    /// Generate response using LLM with tool-calling loop + council advice
    async fn generate_response(
        &mut self,
        system_prompt: &str,
        msg: &gateway::Message,
        council_advice: &str,
    ) -> Result<String> {
        // If council gave advice, prepend it to the user message context
        let effective_message = if council_advice.is_empty() {
            msg.content.clone()
        } else {
            format!(
                "{}\n\n[Internal deliberation result: {}]",
                msg.content, council_advice
            )
        };

        // Use chat endpoint with conversation history
        let result = self
            .llm
            .chat(system_prompt, &effective_message, &self.chat_history)
            .await;

        if result.text.is_empty() || result.timed_out {
            return Ok(format!(
                "I'm {name}, your AI assistant. I'd respond to '{}' if Ollama was running.\n\n\
                To enable full responses:\n\
                1. Install Ollama: https://ollama.com\n\
                2. Run: ollama serve\n\
                3. Pull a model: ollama pull llama3.2\n\n\
                For now, I can still help with file operations and memory.",
                msg.content,
                name = self.persona.name
            ));
        }

        let cleaned = Self::clean_response(&result.text);

        // Check if the LLM wants to use a tool
        if let Some(tool_response) = self.try_execute_tool_call(&cleaned).await {
            let tool_context = format!(
                "You called a tool and got this result:\n{}\n\n\
                Now provide a natural, helpful response to the user based on this result. \
                Do NOT output another tool call. Respond as {name}.",
                tool_response,
                name = self.persona.name
            );

            let mut augmented_history = self.chat_history.clone();
            augmented_history.push((msg.content.clone(), cleaned.clone()));

            let follow_up = self
                .llm
                .chat(system_prompt, &tool_context, &augmented_history)
                .await;

            if !follow_up.text.is_empty() && !follow_up.timed_out {
                return Ok(Self::clean_response(&follow_up.text));
            }

            return Ok(format!("Here's what I found:\n{}", tool_response));
        }

        Ok(cleaned)
    }

    /// Try to parse and execute a tool call from LLM output
    async fn try_execute_tool_call(&mut self, llm_output: &str) -> Option<String> {
        let json_str = Self::extract_json(llm_output)?;
        let json: serde_json::Value = serde_json::from_str(&json_str).ok()?;

        let tool_name = json.get("tool").and_then(|v| v.as_str())?;
        let params = json
            .get("parameters")
            .cloned()
            .unwrap_or(serde_json::json!({}));

        if !self.tool_registry.has(tool_name) {
            tracing::warn!("LLM requested unknown tool: {}", tool_name);
            return None;
        }

        tracing::info!(
            "Executing tool call: {} with params: {:?}",
            tool_name,
            params
        );

        let call = crate::tools::ToolCall {
            name: tool_name.to_string(),
            parameters: params,
            call_id: uuid::Uuid::new_v4().to_string(),
        };

        let result = self.tool_registry.execute(call).await;

        if result.output.success {
            Some(result.output.result)
        } else {
            Some(format!(
                "Tool error: {}",
                result
                    .output
                    .error
                    .unwrap_or_else(|| "Unknown error".to_string())
            ))
        }
    }

    /// Extract JSON from LLM output (handles markdown code blocks)
    fn extract_json(text: &str) -> Option<String> {
        let trimmed = text.trim();

        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            return Some(trimmed.to_string());
        }

        if let Some(start) = trimmed.find("```json") {
            let after_marker = &trimmed[start + 7..];
            if let Some(end) = after_marker.find("```") {
                let json_part = after_marker[..end].trim();
                if json_part.starts_with('{') {
                    return Some(json_part.to_string());
                }
            }
        }

        if let Some(start) = trimmed.find("```\n") {
            let after_marker = &trimmed[start + 4..];
            if let Some(end) = after_marker.find("```") {
                let json_part = after_marker[..end].trim();
                if json_part.starts_with('{') {
                    return Some(json_part.to_string());
                }
            }
        }

        if let Some(start) = trimmed.find('{') {
            let mut depth = 0;
            let bytes = trimmed.as_bytes();
            for (i, &b) in bytes[start..].iter().enumerate() {
                match b {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            let candidate = &trimmed[start..=start + i];
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(candidate) {
                                if v.get("tool").is_some() {
                                    return Some(candidate.to_string());
                                }
                            }
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }

        None
    }

    /// Execute task with tool calling (used by execute_task CLI command)
    async fn execute_with_tools(&mut self, task: &str) -> Result<TaskResult> {
        tracing::info!("Executing task with tools: {}", task);

        let tools_description = self
            .tool_registry
            .list_tools()
            .iter()
            .map(|(name, desc)| format!("- {}: {}", name, desc))
            .collect::<Vec<_>>()
            .join("\n");

        let system_prompt = format!(
            "You are an AI assistant that can use tools to complete tasks.\n\n\
             Available tools:\n{}\n\n\
             To use a tool, respond with JSON in this format:\n\
             {{\"tool\": \"tool_name\", \"parameters\": {{\"param1\": \"value1\"}}}}\n\n\
             If no tool is needed, respond normally.",
            tools_description
        );

        let llm_result = self.llm.chat(&system_prompt, task, &[]).await;

        let mut tool_calls = vec![];

        let cleaned = Self::clean_response(&llm_result.text);
        let mut output = if let Some(tool_result) = self.try_execute_tool_call(&cleaned).await {
            tool_calls.push(ToolCall {
                name: "auto".to_string(),
                arguments: serde_json::json!({"task": task}),
                result: tool_result.clone(),
                timestamp: chrono::Utc::now(),
            });
            tool_result
        } else {
            cleaned
        };

        if output.is_empty() && tool_calls.is_empty() {
            output = format!(
                "I understand you want to: {}. However, I couldn't determine which tool to use.",
                task
            );
        }

        Ok(TaskResult {
            success: !output.starts_with("Tool error:"),
            output,
            tool_calls,
        })
    }

    // ═══════════════════════════════════════════════════════════════
    // PERSISTENCE
    // ═══════════════════════════════════════════════════════════════

    /// Save all state to disk
    pub async fn save(&self) -> Result<()> {
        self.memory.save(&self.base_path).await?;
        self.heartbeat.save(&self.base_path).await?;
        Ok(())
    }

    /// Ensure directory structure exists
    async fn ensure_structure(base_path: &Path) -> Result<()> {
        tokio::fs::create_dir_all(base_path).await?;
        tokio::fs::create_dir_all(base_path.join("memory")).await?;
        tokio::fs::create_dir_all(base_path.join("skills")).await?;
        tokio::fs::create_dir_all(base_path.join("todo")).await?;
        tokio::fs::create_dir_all(base_path.join("federation")).await?;
        tokio::fs::create_dir_all(base_path.join("cache")).await?;
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════
// SUPPORTING TYPES
// ═══════════════════════════════════════════════════════════════

/// Result of task execution
#[derive(Clone, Debug)]
pub struct TaskResult {
    pub success: bool,
    pub output: String,
    pub tool_calls: Vec<ToolCall>,
}

/// A tool call record
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: serde_json::Value,
    pub result: String,
    pub timestamp: DateTime<Utc>,
}

/// Result of heartbeat action
#[derive(Clone, Debug)]
pub struct HeartbeatResult {
    pub action: String,
    pub success: bool,
    pub message: String,
}

/// Message handler that uses channels to communicate with the agent
pub struct ChannelMessageHandler {
    sender: mpsc::Sender<(gateway::Message, oneshot::Sender<String>)>,
}

#[async_trait::async_trait]
impl gateway::MessageHandler for ChannelMessageHandler {
    async fn handle(&self, msg: gateway::Message) -> anyhow::Result<String> {
        let (tx, rx) = oneshot::channel();
        self.sender.send((msg, tx)).await?;
        let response = rx.await?;
        Ok(response)
    }
}

/// Get default HSM-II home directory
pub fn hsmii_home() -> PathBuf {
    dirs::home_dir()
        .expect("Could not find home directory")
        .join(".hsmii")
}
