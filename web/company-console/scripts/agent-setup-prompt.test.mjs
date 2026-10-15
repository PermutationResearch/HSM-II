import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { agentSetupPrompt, agentSetupMcpUrl } from "../app/lib/agent-setup-prompt.ts";
import { AgentSetupPromptCard } from "../app/outside-agents/AgentSetupPrompt.tsx";

const mcpUrl = "https://mcp.example.com/mcp";
const consoleUrl = "https://console.example.com";

test("the prompt carries the company's MCP URL, the skill, and the completion box", () => {
  const prompt = agentSetupPrompt({ mcpUrl, consoleUrl });
  assert.ok(prompt, "a valid HTTPS MCP URL must produce a prompt");
  assert.match(prompt, /^# Company OS agent setup/);
  assert.ok(prompt.includes(`claude mcp add --transport http --scope user company-os ${mcpUrl}`), "Claude Code registration command");
  assert.ok(prompt.includes(`codex mcp add company-os --url ${mcpUrl}`), "Codex registration command");
  assert.ok(prompt.includes(`${consoleUrl}/outside-agents`), "the person approves access in their own console");
  assert.match(prompt, /^name: company-os$/m, "skill frontmatter is embedded");
  assert.match(prompt, /┌─ Company OS Setup Complete ─+┐/, "completion box header");
  assert.match(prompt, /⚡ Restart your agent/);
});

test("the prompt never asks the agent to collect a credential", () => {
  const prompt = agentSetupPrompt({ mcpUrl, consoleUrl });
  assert.match(prompt, /Never ask for, accept, or store a password, API key, or token/);
  assert.doesNotMatch(prompt, /Authorization: Bearer|--header|HSM_COMPANY_OS_REMOTE_MCP_TOKEN/);
});

test("loopback HTTP is accepted for a local console", () => {
  assert.equal(agentSetupMcpUrl("http://127.0.0.1:3850/mcp"), "http://127.0.0.1:3850/mcp");
  assert.equal(agentSetupMcpUrl("http://localhost:3850/mcp"), "http://localhost:3850/mcp");
});

test("unsafe or unusable MCP URLs produce no prompt", () => {
  for (const url of [
    "",
    "not a url",
    "javascript:alert(1)",
    "ftp://mcp.example.com/mcp",
    "http://mcp.example.com/mcp",
    "https://mcp.example.com/mcp'; rm -rf ~; '",
    "https://mcp.example.com/m`id`cp",
    "https://user:secret@mcp.example.com/mcp",
  ]) {
    assert.equal(agentSetupMcpUrl(url), null, `rejects ${JSON.stringify(url)}`);
    assert.equal(agentSetupPrompt({ mcpUrl: url, consoleUrl }), null, `no prompt for ${JSON.stringify(url)}`);
  }
});

test("the card offers the copy button and a readable preview of the exact prompt", () => {
  const html = renderToStaticMarkup(React.createElement(AgentSetupPromptCard, { mcpUrl, consoleUrl }));
  assert.match(html, /Copy setup prompt/);
  assert.match(html, /Preview the prompt/);
  assert.ok(html.includes(`codex mcp add company-os --url ${mcpUrl}`), "preview shows the same text the button copies");
});

test("the card explains a missing MCP URL instead of offering a broken prompt", () => {
  const html = renderToStaticMarkup(React.createElement(AgentSetupPromptCard, { mcpUrl: "http://mcp.example.com/mcp", consoleUrl }));
  assert.doesNotMatch(html, /Copy setup prompt/);
  assert.match(html, /needs an HTTPS MCP URL/);
});
