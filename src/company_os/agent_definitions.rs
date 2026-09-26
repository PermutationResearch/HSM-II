//! Markdown-defined Company OS agents.
//!
//! A definition is a markdown file with YAML frontmatter for machine-readable
//! routing/tool contracts and a markdown body for human-readable instructions.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const AGENT_DEFINITION_SCHEMA: &str = "hsm.company_os.agent_definition.v1";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CompanyAgentDefinition {
    #[serde(default = "default_schema")]
    pub schema: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub work_mode: Option<String>,
    #[serde(default)]
    pub context_budget: Option<ContextBudgetDeclaration>,
    #[serde(default)]
    pub tools: Vec<ToolDeclaration>,
    #[serde(default)]
    pub mcp: Vec<McpServerDeclaration>,
    #[serde(default)]
    pub runtime: Option<RuntimeDeclaration>,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub instructions_markdown: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ContextBudgetDeclaration {
    #[serde(default)]
    pub max_prompt_tokens: Option<u32>,
    #[serde(default)]
    pub max_tool_output_tokens: Option<u32>,
    #[serde(default)]
    pub max_evidence_items: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ToolDeclaration {
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub permission: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct McpServerDeclaration {
    pub name: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_keys: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RuntimeDeclaration {
    #[serde(default)]
    pub ephemeral_workspace: bool,
    #[serde(default)]
    pub session_ttl_secs: Option<u32>,
    #[serde(default)]
    pub model: Option<String>,
}

fn default_schema() -> String {
    AGENT_DEFINITION_SCHEMA.to_string()
}

pub fn parse_agent_definition_markdown(raw: &str) -> Result<CompanyAgentDefinition> {
    let (yaml, body) = split_frontmatter(raw)?;
    let mut def: CompanyAgentDefinition =
        serde_yaml::from_str(yaml).map_err(|e| anyhow!("agent definition YAML: {e}"))?;
    if def.schema.trim().is_empty() {
        def.schema = default_schema();
    }
    if def.schema != AGENT_DEFINITION_SCHEMA {
        return Err(anyhow!(
            "unsupported agent definition schema {} (expected {})",
            def.schema,
            AGENT_DEFINITION_SCHEMA
        ));
    }
    def.slug = def.slug.trim().to_string();
    def.name = def.name.trim().to_string();
    if def.slug.is_empty() {
        return Err(anyhow!("agent definition slug is required"));
    }
    if def.name.is_empty() {
        return Err(anyhow!("agent definition name is required"));
    }
    for tool in &mut def.tools {
        tool.name = tool.name.trim().to_string();
        if tool.name.is_empty() {
            return Err(anyhow!("agent definition tool name is required"));
        }
    }
    for server in &mut def.mcp {
        server.name = server.name.trim().to_string();
        if server.name.is_empty() {
            return Err(anyhow!("agent definition MCP server name is required"));
        }
        if server.command.as_deref().unwrap_or("").trim().is_empty()
            && server.url.as_deref().unwrap_or("").trim().is_empty()
        {
            return Err(anyhow!(
                "agent definition MCP server {} requires command or url",
                server.name
            ));
        }
    }
    let declared_tools = def.tools.len()
        + def
            .mcp
            .iter()
            .map(|server| server.tools.len())
            .sum::<usize>();
    if declared_tools > crate::tools::MAX_MODEL_VISIBLE_TOOLS {
        return Err(anyhow!(
            "agent definition exposes {declared_tools} tools; constitutional ceiling is {}",
            crate::tools::MAX_MODEL_VISIBLE_TOOLS
        ));
    }
    def.instructions_markdown = body.trim().to_string();
    Ok(def)
}

fn split_frontmatter(raw: &str) -> Result<(&str, &str)> {
    let s = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let Some(rest) = s
        .strip_prefix("---\n")
        .or_else(|| s.strip_prefix("---\r\n"))
    else {
        return Err(anyhow!("agent definition requires YAML frontmatter"));
    };
    // Scan line by line for a line that is exactly "---" (CRLF-tolerant).
    // Line-based scanning (rather than searching for the fixed substring
    // "\n---\n") correctly closes frontmatter at end-of-file with no
    // trailing newline after the delimiter, and correctly recognizes
    // immediately-closed empty frontmatter ("---\n---\n").
    let mut offset = 0usize;
    loop {
        let remaining = &rest[offset..];
        let line_end = remaining.find('\n');
        let line = match line_end {
            Some(idx) => &remaining[..idx],
            None => remaining,
        };
        if line.strip_suffix('\r').unwrap_or(line) == "---" {
            let body_start = match line_end {
                Some(idx) => offset + idx + 1,
                None => rest.len(),
            };
            return Ok((&rest[..offset], &rest[body_start..]));
        }
        match line_end {
            Some(idx) => offset += idx + 1,
            None => return Err(anyhow!("agent definition frontmatter is not closed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tools_and_mcp_from_frontmatter() {
        let raw = r#"---
schema: hsm.company_os.agent_definition.v1
slug: finance-controller
name: Finance Controller
work_mode: decision_memo
context_budget:
  max_prompt_tokens: 9000
tools:
  - name: company_retrieval_program_run
    required: true
    permission: read
mcp:
  - name: ledger
    url: http://127.0.0.1:9001/mcp
    tools: [query_ledger]
runtime:
  ephemeral_workspace: true
  session_ttl_secs: 3600
---
# Mission

Close the books with evidence.
"#;
        let def = parse_agent_definition_markdown(raw).expect("definition");
        assert_eq!(def.slug, "finance-controller");
        assert_eq!(def.tools[0].name, "company_retrieval_program_run");
        assert!(def.tools[0].required);
        assert_eq!(def.mcp[0].tools, vec!["query_ledger"]);
        assert_eq!(def.runtime.unwrap().session_ttl_secs, Some(3600));
        assert!(def.instructions_markdown.contains("Close the books"));
    }

    #[test]
    fn rejects_mcp_without_command_or_url() {
        let raw = r#"---
schema: hsm.company_os.agent_definition.v1
slug: bad
name: Bad
mcp:
  - name: empty
---
Body
"#;
        let err = parse_agent_definition_markdown(raw)
            .unwrap_err()
            .to_string();
        assert!(err.contains("requires command or url"), "{err}");
    }

    #[test]
    fn harness_constitution_rejects_more_than_forty_declared_tools() {
        let tools = (0..41)
            .map(|index| format!("  - name: tool_{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let raw = format!(
            "---\nschema: hsm.company_os.agent_definition.v1\nslug: too-many\nname: Too Many\ntools:\n{tools}\n---\nBody\n"
        );
        let error = parse_agent_definition_markdown(&raw)
            .unwrap_err()
            .to_string();
        assert!(error.contains("exposes 41 tools"), "{error}");
    }
}
