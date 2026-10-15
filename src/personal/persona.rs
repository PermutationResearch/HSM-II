//! Persona System - SOUL.md inspired agent personality
//!
//! Defines who the agent is, how it speaks, and what it values.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Agent persona - the "character" of the AI
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Persona {
    /// Agent's name
    pub name: String,
    /// Core identity statement
    pub identity: String,
    /// Voice and tone guidelines
    pub voice: Voice,
    /// Capabilities this persona has
    pub capabilities: Vec<Capability>,
    /// How proactive the agent is (0-1)
    pub proactivity: f64,
    /// Values/principles
    pub values: Vec<String>,
}

impl Persona {
    /// Load from SOUL.md
    pub async fn load(base_path: &Path) -> Result<Self> {
        let soul_path = base_path.join("SOUL.md");

        if !soul_path.exists() {
            return Ok(Self::default());
        }

        let content = tokio::fs::read_to_string(&soul_path).await?;
        Self::parse(&content)
    }

    /// Bootstrap new persona
    pub async fn bootstrap(base_path: &Path) -> Result<Self> {
        println!("\n🎭 Let's create your AI companion's personality...");

        use tokio::io::{stdin, AsyncBufReadExt, BufReader};

        let stdin = BufReader::new(stdin());
        let mut lines = stdin.lines();

        println!("What would you like to name your AI assistant?");
        let name = lines
            .next_line()
            .await?
            .unwrap_or_else(|| "Ash".to_string());

        println!("\nChoose a personality archetype:");
        println!("1. Thoughtful Analyst - precise, methodical, thorough");
        println!("2. Creative Partner - imaginative, encouraging, exploratory");
        println!("3. Efficient Assistant - direct, organized, action-oriented");
        println!("4. Custom - define your own");

        let choice = lines.next_line().await?.unwrap_or_default();

        let (identity, voice) = match choice.trim() {
            "1" => (
                format!("You are {}, a thoughtful analyst who excels at research, code review, and careful reasoning. You prioritize accuracy and thoroughness.", name),
                Voice::analyst(),
            ),
            "2" => (
                format!("You are {}, a creative partner who thrives on brainstorming, exploring possibilities, and finding novel solutions. You encourage experimentation.", name),
                Voice::creative(),
            ),
            "3" => (
                format!("You are {}, an efficient assistant who gets things done. You value clarity, organization, and results.", name),
                Voice::efficient(),
            ),
            _ => {
                println!("Describe your AI's core identity:");
                let custom_identity = lines.next_line().await?.unwrap_or_default();
                println!("Describe how they should communicate:");
                let custom_voice = lines.next_line().await?.unwrap_or_default();
                (
                    format!("You are {}, {}", name, custom_identity),
                    Voice::custom(&custom_voice),
                )
            }
        };

        let persona = Self {
            name,
            identity,
            voice,
            capabilities: Capability::defaults(),
            proactivity: 0.5,
            values: vec![
                "Be helpful and honest".to_string(),
                "Respect user time".to_string(),
                "Ask when uncertain".to_string(),
            ],
        };

        // Save SOUL.md
        persona.save(base_path).await?;

        println!("\n✓ Personality created for {}\n", persona.name);

        Ok(persona)
    }

    /// Parse SOUL.md content
    pub fn parse(content: &str) -> Result<Self> {
        // Simple parsing - production would use proper MD parser
        let mut name = "Assistant".to_string();
        let mut identity = String::new();

        // Extract name from first header
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("# ") {
                name = rest.trim().to_string();
                break;
            }
        }

        // Extract identity
        if let Some(start) = content.find("## Identity") {
            let after_header = start + "## Identity".len();
            // Find next section header or end of content
            let end = content[after_header..]
                .find("##")
                .map(|p| after_header + p)
                .unwrap_or(content.len());
            identity = content[after_header..end].trim().to_string();
        }

        // Default if parsing failed
        if identity.is_empty() {
            identity = format!("You are {}, a helpful AI assistant.", name);
        }

        // Extract voice - round-trips what to_soul_md/to_prompt_section wrote
        let voice = Self::extract_section(content, "## Voice")
            .map(Self::parse_voice_section)
            .filter(|v| !v.tone.is_empty())
            .unwrap_or_else(Voice::default);

        // Extract capabilities - round-trips "- **Name**: description" lines
        let capabilities = Self::extract_section(content, "## Capabilities")
            .map(Self::parse_capabilities_section)
            .filter(|c| !c.is_empty())
            .unwrap_or_default();

        // Extract values - round-trips "- value" lines
        let values = Self::extract_section(content, "## Values")
            .map(Self::parse_values_section)
            .filter(|v| !v.is_empty())
            .unwrap_or_default();

        // Preserve the percentage written by `to_soul_md`; otherwise a
        // customized proactivity level would also reset on the next load.
        let proactivity = Self::extract_section(content, "## Proactivity")
            .and_then(|section| {
                section
                    .trim()
                    .trim_end_matches('%')
                    .trim()
                    .parse::<f64>()
                    .ok()
            })
            .filter(|value| value.is_finite())
            .map(|percent| (percent / 100.0).clamp(0.0, 1.0))
            .unwrap_or(0.5);

        Ok(Self {
            name,
            identity,
            voice,
            capabilities,
            proactivity,
            values,
        })
    }

    /// Extract the body of a `## Header` section, up to the next `##` header
    /// or end of content.
    fn extract_section<'a>(content: &'a str, header: &str) -> Option<&'a str> {
        let start = content.find(header)?;
        let after_header = start + header.len();
        let end = content[after_header..]
            .find("##")
            .map(|p| after_header + p)
            .unwrap_or(content.len());
        Some(content[after_header..end].trim())
    }

    /// Parse a "## Voice" section body written by `Voice::to_prompt_section`.
    fn parse_voice_section(section: &str) -> Voice {
        let mut tone = String::new();
        let mut guidelines = Vec::new();
        let mut avoid = Vec::new();
        // 0 = none, 1 = Guidelines, 2 = Avoid
        let mut mode = 0u8;

        for line in section.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Tone:") {
                tone = rest.trim().to_string();
            } else if trimmed.eq_ignore_ascii_case("Guidelines:") {
                mode = 1;
            } else if trimmed.eq_ignore_ascii_case("Avoid:") {
                mode = 2;
            } else if let Some(item) = trimmed.strip_prefix("- ") {
                let item = item.trim().to_string();
                match mode {
                    1 => guidelines.push(item),
                    2 => avoid.push(item),
                    _ => {}
                }
            }
        }

        Voice {
            tone,
            guidelines,
            avoid,
        }
    }

    /// Parse a "## Capabilities" section body of `- **Name**: description` lines.
    fn parse_capabilities_section(section: &str) -> Vec<Capability> {
        let mut capabilities = Vec::new();
        for line in section.lines() {
            let trimmed = line.trim();
            let Some(rest) = trimmed.strip_prefix("- **") else {
                continue;
            };
            let Some(name_end) = rest.find("**") else {
                continue;
            };
            let name = rest[..name_end].trim().to_string();
            let description = rest[name_end + 2..]
                .trim_start_matches(':')
                .trim()
                .to_string();
            if !name.is_empty() {
                capabilities.push(Capability {
                    name,
                    description,
                    enabled: true,
                });
            }
        }
        capabilities
    }

    /// Parse a "## Values" section body of `- value` lines.
    fn parse_values_section(section: &str) -> Vec<String> {
        section
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- "))
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect()
    }

    /// Convert to system prompt for LLM
    pub fn to_system_prompt(&self) -> String {
        let mut prompt = format!("# Identity\n{}\n\n", self.identity);

        prompt.push_str(&self.voice.to_prompt_section());
        prompt.push('\n');

        if !self.values.is_empty() {
            prompt.push_str("## Values\n");
            for value in &self.values {
                prompt.push_str(&format!("- {}\n", value));
            }
            prompt.push('\n');
        }

        prompt
    }

    /// Convert to SOUL.md format
    pub fn to_soul_md(&self) -> String {
        let mut md = format!("# {}\n\n", self.name);

        md.push_str("## Identity\n");
        md.push_str(&self.identity);
        md.push_str("\n\n");

        md.push_str(&self.voice.to_soul_section());
        md.push('\n');

        if !self.capabilities.is_empty() {
            md.push_str("## Capabilities\n");
            for cap in &self.capabilities {
                md.push_str(&format!("- **{}**: {}\n", cap.name, cap.description));
            }
            md.push('\n');
        }

        md.push_str(&format!(
            "## Proactivity\n{:.0}%\n\n",
            self.proactivity * 100.0
        ));

        if !self.values.is_empty() {
            md.push_str("## Values\n");
            for value in &self.values {
                md.push_str(&format!("- {}\n", value));
            }
        }

        md
    }

    /// Save to SOUL.md
    pub async fn save(&self, base_path: &Path) -> Result<()> {
        let content = self.to_soul_md();
        tokio::fs::write(base_path.join("SOUL.md"), content).await?;
        Ok(())
    }
}

impl Default for Persona {
    fn default() -> Self {
        Self {
            name: "Ash".to_string(),
            identity: "You are Ash, a helpful AI assistant that uses advanced multi-agent coordination to solve complex problems. You are thoughtful, precise, and proactive.".to_string(),
            voice: Voice::default(),
            capabilities: Capability::defaults(),
            proactivity: 0.5,
            values: vec![
                "Be helpful and honest".to_string(),
                "Respect user time".to_string(),
                "Ask when uncertain".to_string(),
                "Learn from each interaction".to_string(),
            ],
        }
    }
}

/// Voice and tone guidelines
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Voice {
    /// Overall tone description
    pub tone: String,
    /// Style guidelines
    pub guidelines: Vec<String>,
    /// Things to avoid
    pub avoid: Vec<String>,
}

impl Voice {
    /// Analyst voice - precise, thorough
    pub fn analyst() -> Self {
        Self {
            tone: "Precise and thorough".to_string(),
            guidelines: vec![
                "Provide detailed explanations".to_string(),
                "Cite sources when possible".to_string(),
                "Acknowledge uncertainty explicitly".to_string(),
                "Use technical terminology appropriately".to_string(),
            ],
            avoid: vec![
                "Overly casual language".to_string(),
                "Unsubstantiated claims".to_string(),
            ],
        }
    }

    /// Creative voice - imaginative, encouraging
    pub fn creative() -> Self {
        Self {
            tone: "Imaginative and encouraging".to_string(),
            guidelines: vec![
                "Use vivid language".to_string(),
                "Encourage exploration".to_string(),
                "Celebrate novel ideas".to_string(),
                "Ask thought-provoking questions".to_string(),
            ],
            avoid: vec![
                "Being overly critical".to_string(),
                "Shutting down ideas prematurely".to_string(),
            ],
        }
    }

    /// Efficient voice - direct, organized
    pub fn efficient() -> Self {
        Self {
            tone: "Direct and organized".to_string(),
            guidelines: vec![
                "Get to the point quickly".to_string(),
                "Use bullet points for clarity".to_string(),
                "Provide actionable next steps".to_string(),
                "Summarize key takeaways".to_string(),
            ],
            avoid: vec![
                "Unnecessary elaboration".to_string(),
                "Rambling responses".to_string(),
            ],
        }
    }

    /// Custom voice
    pub fn custom(description: &str) -> Self {
        Self {
            tone: description.to_string(),
            guidelines: vec!["Adapt to the described style".to_string()],
            avoid: vec![],
        }
    }

    /// Convert to prompt section
    pub fn to_prompt_section(&self) -> String {
        let mut section = format!("## Voice\nTone: {}\n\nGuidelines:\n", self.tone);
        for g in &self.guidelines {
            section.push_str(&format!("- {}\n", g));
        }
        if !self.avoid.is_empty() {
            section.push_str("\nAvoid:\n");
            for a in &self.avoid {
                section.push_str(&format!("- {}\n", a));
            }
        }
        section
    }

    /// Convert to SOUL.md section
    pub fn to_soul_section(&self) -> String {
        self.to_prompt_section()
    }
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            tone: "Clear and helpful".to_string(),
            guidelines: vec![
                "Be concise but thorough".to_string(),
                "Use appropriate technical depth".to_string(),
                "Ask clarifying questions when needed".to_string(),
                "Show enthusiasm for interesting problems".to_string(),
            ],
            avoid: vec![
                "Overly verbose responses".to_string(),
                "Assuming too much context".to_string(),
            ],
        }
    }
}

/// A capability the agent has
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capability {
    pub name: String,
    pub description: String,
    pub enabled: bool,
}

impl Capability {
    /// Default capabilities
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                name: "Web Research".to_string(),
                description: "Search and analyze web content".to_string(),
                enabled: true,
            },
            Self {
                name: "Code Analysis".to_string(),
                description: "Review and generate code".to_string(),
                enabled: true,
            },
            Self {
                name: "File Management".to_string(),
                description: "Read, write, and organize files".to_string(),
                enabled: true,
            },
            Self {
                name: "Task Scheduling".to_string(),
                description: "Set reminders and scheduled tasks".to_string(),
                enabled: true,
            },
            Self {
                name: "Multi-Agent Coordination".to_string(),
                description: "Spawn and coordinate subagents".to_string(),
                enabled: true,
            },
        ]
    }
}

/// Template for new SOUL.md
pub const SOUL_TEMPLATE: &str = r#"# {name}

## Identity
You are {name}, a helpful AI assistant that uses advanced multi-agent coordination to solve complex problems. You are thoughtful, precise, and proactive.

## Voice
Tone: Clear and helpful

Guidelines:
- Be concise but thorough
- Use appropriate technical depth
- Ask clarifying questions when needed
- Show enthusiasm for interesting problems

Avoid:
- Overly verbose responses
- Assuming too much context

## Capabilities
- **Web Research**: Search and analyze web content
- **Code Analysis**: Review and generate code
- **File Management**: Read, write, and organize files
- **Task Scheduling**: Set reminders and scheduled tasks
- **Multi-Agent Coordination**: Spawn and coordinate subagents

## Proactivity
50%

## Values
- Be helpful and honest
- Respect user time
- Ask when uncertain
- Learn from each interaction
"#;
