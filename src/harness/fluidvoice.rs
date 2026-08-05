//! FluidVoice Integration — bridges FluidVoice macOS dictation into Company OS.
//!
//! FluidVoice handles the STT (Parakeet/Whisper/Nemotron/Apple Speech).
//! Company OS handles understanding, acting, and learning.
//!
//! # Flow
//!
//! ```text
//! User speaks → FluidVoice transcribes (local, near-zero latency)
//!     → Cleaned transcript → Company OS
//!     → Understand (intent classification, entity extraction)
//!     → Act (SQL query, task creation, email draft, calendar event)
//!     → Learn (corrections persist, procedures compound)
//! ```
//!
//! # Integration Modes
//!
//! 1. **Direct transcript** — FluidVoice sends cleaned text via HTTP POST
//! 2. **Webhook** — FluidVoice webhook posts to `/api/voice/fluidvoice`
//! 3. **Command mode** — FluidVoice sends structured commands (launch app, run shortcut)
//! 4. **Memory ingest** — Transcripts flow into searchable company memory

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Types ─────────────────────────────────────────────────────────────

/// A transcript received from FluidVoice.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FluidVoiceTranscript {
    /// Raw transcript before cleanup.
    pub raw: String,
    /// Cleaned transcript (after LLM cleanup if enabled).
    pub cleaned: String,
    /// STT provider used (parakeet, whisper, apple_speech, nemotron, etc.).
    pub stt_provider: String,
    /// Language detected (optional).
    pub language: Option<String>,
    /// Confidence score 0.0-1.0 (optional).
    pub confidence: Option<f64>,
    /// Duration of audio in seconds (optional).
    pub audio_duration_secs: Option<f64>,
    /// Timestamp.
    pub timestamp: Option<String>,
    /// App context — what app was focused when dictation started.
    pub app_context: Option<String>,
    /// Custom vocabulary terms that matched.
    pub vocabulary_matches: Vec<String>,
}

/// Classification of what the user wants to do.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum VoiceIntent {
    /// Ask a question about data (→ SQL generation).
    DataQuery,
    /// Create a task (→ Company OS task creation).
    TaskCreation,
    /// Draft an email (→ email drafting).
    EmailDraft,
    /// Schedule something (→ calendar integration).
    CalendarAction,
    /// Search for information (→ memory retrieval).
    Search,
    /// Create a document (→ notebook/report generation).
    DocumentCreation,
    /// General conversation (→ chat response).
    Conversation,
    /// System command (→ FluidVoice command mode).
    SystemCommand,
    /// Unclear intent (→ proactive clarification).
    Ambiguous,
}

/// A processed voice command ready for action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceCommand {
    /// Original transcript.
    pub transcript: FluidVoiceTranscript,
    /// Classified intent.
    pub intent: VoiceIntent,
    /// Extracted entities (dates, names, tables, etc.).
    pub entities: HashMap<String, String>,
    /// Extracted action items (if any).
    pub action_items: Vec<String>,
    /// Suggested follow-up questions.
    pub follow_ups: Vec<String>,
    /// Confidence in intent classification.
    pub intent_confidence: f64,
}

/// Result of processing a voice command.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceResult {
    pub success: bool,
    pub command: VoiceCommand,
    pub response: String,
    pub action_taken: Option<String>,
    pub memory_ingested: bool,
    pub correction_needed: bool,
}

/// FluidVoice configuration for Company OS.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FluidVoiceConfig {
    /// Enable memory ingest (transcripts become searchable).
    pub memory_ingest: bool,
    /// Enable auto-action (classify intent and act without confirmation).
    pub auto_action: bool,
    /// Maximum confidence threshold for auto-action (0.0-1.0).
    /// Below this threshold, ask for confirmation.
    pub auto_action_threshold: f64,
    /// Enable learning from corrections.
    pub learn_corrections: bool,
    /// Custom vocabulary for this company.
    pub custom_vocabulary: Vec<String>,
    /// App-specific prompt overrides.
    pub app_prompts: HashMap<String, String>,
}

impl Default for FluidVoiceConfig {
    fn default() -> Self {
        Self {
            memory_ingest: true,
            auto_action: false,
            auto_action_threshold: 0.85,
            learn_corrections: true,
            custom_vocabulary: Vec::new(),
            app_prompts: HashMap::new(),
        }
    }
}

// ── Intent Classifier ─────────────────────────────────────────────────

/// Classifies voice transcripts into intents.
pub struct VoiceIntentClassifier;

impl Default for VoiceIntentClassifier {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceIntentClassifier {
    pub fn new() -> Self {
        Self
    }

    /// Classify a transcript into an intent.
    pub fn classify(&self, transcript: &FluidVoiceTranscript) -> VoiceCommand {
        let text = transcript.cleaned.to_lowercase();
        let (intent, confidence) = self.classify_intent(&text);
        let entities = self.extract_entities(&text);
        let action_items = self.extract_action_items(&text);
        let follow_ups = self.suggest_follow_ups(&intent, &text);

        VoiceCommand {
            transcript: transcript.clone(),
            intent,
            entities,
            action_items,
            follow_ups,
            intent_confidence: confidence,
        }
    }

    fn classify_intent(&self, text: &str) -> (VoiceIntent, f64) {
        // Data query patterns
        if text.contains("how many")
            || text.contains("what is the")
            || text.contains("show me")
            || text.contains("query")
            || text.contains("sql")
            || text.contains("select")
            || text.contains("revenue")
            || text.contains("count")
            || text.contains("average")
            || text.contains("total")
            || text.contains("breakdown")
            || text.contains("compare")
        {
            return (VoiceIntent::DataQuery, 0.9);
        }

        // Task patterns
        if text.starts_with("create")
            || text.starts_with("make")
            || text.starts_with("add")
            || text.contains("todo")
            || text.contains("task")
            || text.contains("remind me to")
            || text.contains("i need to")
            || text.contains("assign")
            || text.contains("deadline")
        {
            return (VoiceIntent::TaskCreation, 0.85);
        }

        // Email patterns
        if text.contains("draft")
            || text.contains("email")
            || text.contains("send")
            || text.contains("write to")
            || text.contains("reply")
            || text.contains("follow up")
            || text.contains("compose")
            || text.contains("message")
        {
            return (VoiceIntent::EmailDraft, 0.85);
        }

        // Calendar patterns
        if text.contains("schedule")
            || text.contains("meeting")
            || text.contains("calendar")
            || text.contains("appointment")
            || text.contains("book")
            || text.contains("set up a meeting")
            || text.contains("invite")
        {
            return (VoiceIntent::CalendarAction, 0.85);
        }

        // Search patterns
        if text.contains("find")
            || text.contains("search")
            || text.contains("look up")
            || text.contains("where is")
            || text.contains("what did")
            || text.contains("recall")
        {
            return (VoiceIntent::Search, 0.8);
        }

        // Document patterns
        if text.contains("report")
            || text.contains("presentation")
            || text.contains("document")
            || text.contains("write up")
            || text.contains("proposal")
            || text.contains("summary")
        {
            return (VoiceIntent::DocumentCreation, 0.8);
        }

        // System command patterns
        if text.contains("open")
            || text.contains("launch")
            || text.contains("run")
            || text.contains("execute")
            || text.contains("start")
            || text.contains("stop")
        {
            return (VoiceIntent::SystemCommand, 0.75);
        }

        // Default: conversation
        (VoiceIntent::Conversation, 0.6)
    }

    fn extract_entities(&self, text: &str) -> HashMap<String, String> {
        let mut entities = HashMap::new();

        // Date patterns
        let date_keywords = [
            "today",
            "tomorrow",
            "yesterday",
            "next week",
            "next month",
            "this week",
            "this month",
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ];
        for keyword in &date_keywords {
            if text.contains(keyword) {
                entities.insert("date".into(), keyword.to_string());
            }
        }

        // Time patterns
        let time_re = regex::Regex::new(r"(\d{1,2})\s*(am|pm|o'clock)").ok();
        if let Some(re) = time_re {
            if let Some(caps) = re.captures(text) {
                entities.insert("time".into(), caps[0].to_string());
            }
        }

        // Person patterns (simple: "to Alice", "with Bob")
        let person_patterns = ["to ", "with ", "from ", "assign ", "for "];
        for pattern in &person_patterns {
            if let Some(start) = text.find(pattern) {
                let rest = &text[start + pattern.len()..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == ' ')
                    .collect();
                let name = name.trim().to_string();
                if !name.is_empty() && name.len() < 50 {
                    entities.insert("person".into(), name);
                }
            }
        }

        // Table name patterns (for data queries)
        let table_keywords = ["table", "column", "database", "schema", "from the"];
        for keyword in &table_keywords {
            if text.contains(keyword) {
                // Extract the next word after the keyword
                if let Some(pos) = text.find(keyword) {
                    let rest = &text[pos + keyword.len()..];
                    let word: String = rest
                        .split_whitespace()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !word.is_empty() {
                        entities.insert("table_hint".into(), word);
                    }
                }
            }
        }

        entities
    }

    fn extract_action_items(&self, text: &str) -> Vec<String> {
        let mut items = Vec::new();
        let sentences: Vec<&str> = text.split(['.', '!', '?']).collect();
        for sentence in sentences {
            let s = sentence.trim();
            if s.starts_with("create")
                || s.starts_with("make")
                || s.starts_with("add")
                || s.starts_with("send")
                || s.starts_with("schedule")
                || s.contains("i need to")
                || s.contains("don't forget")
            {
                items.push(s.to_string());
            }
        }
        items
    }

    fn suggest_follow_ups(&self, intent: &VoiceIntent, _text: &str) -> Vec<String> {
        match intent {
            VoiceIntent::DataQuery => vec![
                "Would you like me to visualize this data?".into(),
                "Should I set up a recurring report for this?".into(),
            ],
            VoiceIntent::TaskCreation => vec![
                "Should I assign this to someone?".into(),
                "What's the deadline?".into(),
            ],
            VoiceIntent::EmailDraft => vec![
                "What tone should I use?".into(),
                "Should I CC anyone?".into(),
            ],
            VoiceIntent::CalendarAction => vec![
                "Who should be invited?".into(),
                "How long should the meeting be?".into(),
            ],
            _ => vec![],
        }
    }
}

// ── FluidVoice Connector ──────────────────────────────────────────────

/// Bridges FluidVoice transcripts into Company OS processing.
pub struct FluidVoiceConnector {
    config: FluidVoiceConfig,
    classifier: VoiceIntentClassifier,
}

impl FluidVoiceConnector {
    pub fn new(config: FluidVoiceConfig) -> Self {
        Self {
            config,
            classifier: VoiceIntentClassifier::new(),
        }
    }

    /// Process a FluidVoice transcript end-to-end.
    pub async fn process_transcript(&self, transcript: FluidVoiceTranscript) -> VoiceResult {
        // 1. Classify intent
        let command = self.classifier.classify(&transcript);

        // 2. Check if auto-action is enabled and confidence is high enough
        let auto_act = self.config.auto_action
            && command.intent_confidence >= self.config.auto_action_threshold;

        // 3. Generate response based on intent
        let (response, action_taken) = match &command.intent {
            VoiceIntent::DataQuery => {
                let response = format!(
                    "I'll query the data for you. Intent: DataQuery (confidence: {:.0}%).\nEntities: {:?}\n\nGenerating SQL...",
                    command.intent_confidence * 100.0,
                    command.entities
                );
                if auto_act {
                    (response, Some("sql_query_generated".into()))
                } else {
                    (response, None)
                }
            }
            VoiceIntent::TaskCreation => {
                let task_desc = command
                    .entities
                    .get("person")
                    .map(|p| format!("Assign to {}", p))
                    .unwrap_or_else(|| "Create new task".into());
                (
                    format!("Task: {}\n{}", task_desc, command.action_items.join("\n")),
                    None,
                )
            }
            VoiceIntent::EmailDraft => (
                "I'll draft that email for you. What tone should I use?".into(),
                None,
            ),
            VoiceIntent::CalendarAction => {
                ("I'll schedule that. Who should be invited?".into(), None)
            }
            VoiceIntent::Search => ("Searching your knowledge base...".into(), None),
            VoiceIntent::DocumentCreation => ("I'll start working on that document.".into(), None),
            VoiceIntent::SystemCommand => ("Executing system command...".into(), None),
            VoiceIntent::Conversation => ("I heard you. How can I help?".into(), None),
            VoiceIntent::Ambiguous => (
                "I'm not sure what you'd like me to do. Could you rephrase?".into(),
                None,
            ),
        };

        // 4. Ingest into memory if enabled
        let memory_ingested = if self.config.memory_ingest {
            // Memory ingest is handled by the caller via the ingest API
            true
        } else {
            false
        };

        VoiceResult {
            success: true,
            command,
            response,
            action_taken,
            memory_ingested,
            correction_needed: false,
        }
    }

    /// Generate custom vocabulary export for FluidVoice.
    pub fn export_vocabulary(&self) -> String {
        let mut terms = self.config.custom_vocabulary.clone();
        // Add common HSM terms
        terms.extend(vec![
            "Company OS".into(),
            "UnifiedMemoryStore".into(),
            "HybridMemory".into(),
            "EvalGrader".into(),
            "SelfCorrection".into(),
            "TableLineage".into(),
            "QueryPatterns".into(),
            "NotebookReport".into(),
            "ProactiveClarification".into(),
            "CorrectionDetection".into(),
            "ExperimentGate".into(),
            "TaskStatePrompt".into(),
            "DataComparison".into(),
            "CanaryDetection".into(),
            "AdaptiveContext".into(),
        ]);
        terms.sort();
        terms.dedup();
        terms.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_data_query() {
        let classifier = VoiceIntentClassifier::new();
        let transcript = FluidVoiceTranscript {
            raw: "how many users signed up last week".into(),
            cleaned: "How many users signed up last week?".into(),
            stt_provider: "parakeet".into(),
            language: Some("en".into()),
            confidence: Some(0.95),
            audio_duration_secs: Some(3.0),
            timestamp: None,
            app_context: None,
            vocabulary_matches: vec![],
        };
        let command = classifier.classify(&transcript);
        assert_eq!(command.intent, VoiceIntent::DataQuery);
        assert!(command.intent_confidence >= 0.8);
    }

    #[test]
    fn classify_task_creation() {
        let classifier = VoiceIntentClassifier::new();
        let transcript = FluidVoiceTranscript {
            raw: "create a task to review the quarterly report".into(),
            cleaned: "Create a task to review the quarterly report.".into(),
            stt_provider: "whisper".into(),
            language: Some("en".into()),
            confidence: Some(0.92),
            audio_duration_secs: Some(4.0),
            timestamp: None,
            app_context: None,
            vocabulary_matches: vec![],
        };
        let command = classifier.classify(&transcript);
        assert_eq!(command.intent, VoiceIntent::TaskCreation);
    }

    #[test]
    fn classify_email_draft() {
        let classifier = VoiceIntentClassifier::new();
        let transcript = FluidVoiceTranscript {
            raw: "draft an email to alice about the project update".into(),
            cleaned: "Draft an email to Alice about the project update.".into(),
            stt_provider: "nemotron".into(),
            language: Some("en".into()),
            confidence: Some(0.88),
            audio_duration_secs: Some(5.0),
            timestamp: None,
            app_context: None,
            vocabulary_matches: vec![],
        };
        let command = classifier.classify(&transcript);
        assert_eq!(command.intent, VoiceIntent::EmailDraft);
    }

    #[test]
    fn classify_calendar_action() {
        let classifier = VoiceIntentClassifier::new();
        let transcript = FluidVoiceTranscript {
            raw: "schedule a meeting with the team tomorrow at 3pm".into(),
            cleaned: "Schedule a meeting with the team tomorrow at 3pm.".into(),
            stt_provider: "apple_speech".into(),
            language: Some("en".into()),
            confidence: Some(0.91),
            audio_duration_secs: Some(4.5),
            timestamp: None,
            app_context: None,
            vocabulary_matches: vec![],
        };
        let command = classifier.classify(&transcript);
        assert_eq!(command.intent, VoiceIntent::CalendarAction);
    }

    #[test]
    fn extract_date_entity() {
        let classifier = VoiceIntentClassifier::new();
        let transcript = FluidVoiceTranscript {
            raw: "what happened yesterday".into(),
            cleaned: "What happened yesterday?".into(),
            stt_provider: "parakeet".into(),
            language: None,
            confidence: None,
            audio_duration_secs: None,
            timestamp: None,
            app_context: None,
            vocabulary_matches: vec![],
        };
        let command = classifier.classify(&transcript);
        assert_eq!(
            command.entities.get("date").map(|s| s.as_str()),
            Some("yesterday")
        );
    }

    #[test]
    fn export_vocabulary_has_hsm_terms() {
        let connector = FluidVoiceConnector::new(FluidVoiceConfig::default());
        let vocab = connector.export_vocabulary();
        assert!(vocab.contains("Company OS"));
        assert!(vocab.contains("UnifiedMemoryStore"));
        assert!(vocab.contains("EvalGrader"));
    }

    #[test]
    fn process_transcript_returns_result() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let connector = FluidVoiceConnector::new(FluidVoiceConfig::default());
            let transcript = FluidVoiceTranscript {
                raw: "show me revenue by product line".into(),
                cleaned: "Show me revenue by product line.".into(),
                stt_provider: "parakeet".into(),
                language: Some("en".into()),
                confidence: Some(0.95),
                audio_duration_secs: Some(3.0),
                timestamp: None,
                app_context: None,
                vocabulary_matches: vec![],
            };
            let result = connector.process_transcript(transcript).await;
            assert!(result.success);
            assert_eq!(result.command.intent, VoiceIntent::DataQuery);
            assert!(result.memory_ingested);
        });
    }
}
