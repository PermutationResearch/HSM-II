#!/usr/bin/env node

import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";

const SOURCE_COMMIT = "b6d0400b93f967b7d9f41f0ad4f836eff6d1b4e9";
const SOURCE_URL = `https://raw.githubusercontent.com/awesome-dsh-plugin/awesome-dsh-plugin/${SOURCE_COMMIT}/README.md`;
const OUTPUT = resolve("config/dsh-company-os-adaptations.v1.json");

const categories = [
  ["UI Enhancements", "ui_enhancements", "company_console", "pure"],
  ["Sessions & Messages", "sessions_messages", "company_console", "database_mutation"],
  ["Tools & Capabilities", "tools_capabilities", "native_tool", "read_only"],
  ["Workflow & Automation", "workflow_automation", "workflow", "database_mutation"],
  ["Notifications & Integrations", "notifications_integrations", "connector_gateway", "communication_effect"],
  ["Development & Runtime", "development_runtime", "universal_extension", "read_only"],
  ["Just for Fun", "just_for_fun", "optional_experiment", "pure"],
];

const categoryByTitle = new Map(categories.map((row) => [row[0], row]));

const native = new Map(Object.entries({
  "dsh-at-file": ["company_workspace_session_run", "search_files", "read_file"],
  "dsh-side-panel": ["workspace_files", "governed_diff_review", "web_run"],
  "dsh-focus-chat": ["agent_chat_final_output_projection"],
  "dsh-annotation": ["review_annotations"],
  "dsh-navbar": ["run_story_node_tree"],
  "dsh-task-status": ["run_story", "run_execution_events"],
  "dsh-web-archive": ["run_story_evidence_rail"],
  "dsh-spotlight": ["company_search"],
  "dsh-101": ["reading_store", "reading_generation"],
  "dsh-deeplink": ["company_scoped_routes"],
  "dsh-diff-viewer": ["governed_diff_review", "review_artifacts"],
  "dsh-turn-navigator": ["run_story_node_tree"],
  "distill": ["trace_skill_promotion", "company_skills"],
  "dsh-mnemon": ["memory_engine", "company_memory_search", "company_memory_append"],
  "dsh-sidechain": ["run_fork", "run_fork_execution"],
  "dsh-tool-calculator": ["calculator"],
  "dsh-tool-diff": ["text_diff"],
  "dsh-tool-encoding": ["base64", "url", "hash", "uuid"],
  "dsh-tool-markdown": ["markdown"],
  "dsh-tool-time": ["datetime"],
  "dsh-tool-search": ["company_tool_discover", "company_tool_describe"],
  "dsh-agent-teams": ["squads", "workflow_parallel"],
  "dsh-automation": ["routines", "daemon_scheduler"],
  "dsh-plannotator": ["review_annotations", "workflow_authoring_preview"],
  "dsh-loop": ["company_ralph", "codex_loop"],
  "dsh-sentinel": ["sentinel", "wait_poller", "trigger_subscriptions"],
  "dsh-track": ["tasks", "board", "bead_correlation"],
  "dsh-advisor": ["run_advisor"],
  "dsh-acp-for-bitfun": ["acp_server_mode", "external_adapter"],
  "telegram": ["company_gateway", "company_os_gateway_transports"],
  "dsh-notification": ["notification_connectors", "trigger_delivery"],
  "dsh-session-notification": ["notification_connectors", "run_execution_events"],
  "dsh-web-ui-notify": ["notification_connectors"],
  "dsh-git-identity": ["vcs_broker", "git_commit"],
  "dsh-context-doctor": ["context_policy", "context_map_peek", "agent_red_squigglies"],
  "dsh-plugin-check": ["hsm_extension_conformance"],
  "dsh-security-audit": ["tenant_isolation_audit", "production_readiness"],
  "dsh-session-health": ["dialogue_store", "runtime_invariants"],
  "dsh-trace": ["traces", "run_story", "extension_telemetry"],
  "dsh-agent-budget": ["agent_budgets", "spend"],
  "dsh-llm-fallbacks": ["model_gateway", "provider_recovery"],
  "dsh-tool-approval": ["webauthn", "extension_policy", "requires_human"],
  "plugin-template": ["hsm_extension_manifest.v1", "hsm_extension_conformance"],
  "dsh-tps": ["runtime_console", "observability"],
  "ui-status-label": ["dsh_status_label"],
  "web-components": ["dsh_safe_web_components"],
  "dsh-tool-stat": ["descriptive_statistics"],
  "dsh-ads": ["dsh_parody_ads"],
}));

const partial = new Map(Object.entries({
  "dsh-turn-rewind": ["vcs_rewind", "snapshot_service", "run_fork"],
  "dsh-message-edit": ["dialogue_api", "run_fork"],
  "dsh-share": ["review_artifacts"],
  "dsh-conversation-share": ["review_artifacts"],
  "dsh-explain": ["reading_generation", "company_memory"],
  "dsh-prompt-studio": ["context_policy", "prompt_receipts"],
  "dsh-chat-import": ["dialogue_migration"],
  "dsh-vision-toolkit": ["company_ocr_extract", "browser_screenshot", "review_artifacts"],
  "dsh-computer-use": ["browser_tools", "attended_session"],
  "dsh-data-agent": ["governed_analytics", "db_intelligence"],
  "dsh-toolkit": ["json_parse", "json_validate", "base64", "url", "markdown", "csv_parse", "csv_generate", "calculator", "text_diff", "regex_extract", "datetime", "hash", "uuid"],
  "dsh-tool-csv": ["csv_parse", "csv_generate"],
  "dsh-tool-json": ["json_parse"],
  "dsh-tool-regex": ["regex_extract", "text_replace"],
  "dsh-tool-schema": ["json_validate", "schema_catalog"],
  "dsh-kb-sieve": ["memory_engine", "document_parse", "company_memory_ingest_file"],
  "dsh-plugin-mineru": ["document_parse", "company_ocr_extract"],
  "dsh-openmaic": ["reading_generation", "workflow_definitions"],
  "dsh-scholar": ["research_workflow", "company_web_search", "company_web_extract"],
  "dsh_workflow": ["workflow_definitions", "workflow_frames", "workflow_state"],
  "dsh-deep-research": ["research_workflow", "workflow_definitions"],
  "dsh-inspect": ["workflow_debug_until_green", "review_intelligence"],
  "dsh-open-in-vscode": ["workspace_files"],
  "Qwen-MM-Plugins": ["model_gateway", "document_parse"],
  "dsh-tianshu-tui": ["dsh_operator_tui"],
  "dsh-openpencil": ["dsh_design_canvas"],
  "dsh-visualize": ["dsh_sandboxed_visualization"],
  "dsh-drag-and-drop": ["dsh_safe_file_drop"],
  "dsh-douyin": ["dsh_short_video_sidebar"],
  "dsh-genui": ["dsh_declarative_genui"],
  "ex-setting": ["dsh_capability_settings"],
  "dsh-stickers": ["dsh_sticker_reactions"],
  "whale-girl": ["dsh_desktop_pet"],
  "dsh-gomoku": ["dsh_gomoku"],
  "dsh-stock-market": ["dsh_paper_market"],
  "dsh-emoji": ["dsh_emoji_style"],
  "dsh-minigames": ["dsh_minigames"],
  "deepseek-manners": ["dsh_manners"],
  "dsh-plugin-d399": ["dsh_generation_games"],
  "dsh-auto-chess": ["dsh_auto_chess"],
}));

const blocked = new Map(Object.entries({
  "dsh-custom-tool": "Arbitrary JavaScript execution needs an approved sandboxed extension runtime and adversarial conformance.",
  "dsh-evolve": "Runtime self-modification cannot bypass staged review, tenant admission, rollout, and promotion evidence.",
  "fabric": "A second ambient hook runtime would violate the canonical runtime boundary.",
  "sandbox-micro": "A new sandbox provider needs a separately admitted provider adapter and isolation proof.",
  "sandbox-mxc": "A new sandbox provider needs a separately admitted provider adapter and isolation proof.",
  "sandbox-nono": "A new sandbox provider needs a separately admitted provider adapter and isolation proof.",
  "dsh-webbridge": "Browser bridge authority and external identity need a connector-specific security design.",
}));

const effectOverrides = new Map(Object.entries({
  "dsh-turn-rewind": "workspace_mutation",
  "dsh-message-edit": "database_mutation",
  "dsh-custom-tool": "identity_or_permission_change",
  "dsh-computer-use": "external_mutation",
  "dsh-data-agent": "database_mutation",
  "dsh_workflow": "database_mutation",
  "dsh-open-in-vscode": "external_mutation",
  "dsh-git-identity": "workspace_mutation",
  "dsh-evolve": "identity_or_permission_change",
  "sandbox-micro": "identity_or_permission_change",
  "sandbox-mxc": "identity_or_permission_change",
  "sandbox-nono": "identity_or_permission_change",
}));

const laneOverrides = new Map(Object.entries({
  "dsh-tianshu-tui": "external_adapter",
  "dsh-openpencil": "connector_gateway",
  "dsh-custom-tool": "universal_extension",
  "dsh-computer-use": "universal_extension",
  "dsh-data-agent": "native_tool",
  "dsh-kb-sieve": "company_skill",
  "dsh-plugin-mineru": "connector_gateway",
  "dsh-openmaic": "company_console",
  "dsh-scholar": "company_skill",
  "dsh-open-in-vscode": "external_adapter",
  "dsh-acp-for-bitfun": "external_adapter",
  "dsh-webbridge": "connector_gateway",
  "dsh-git-identity": "native_tool",
  "dsh-context-doctor": "company_skill",
  "dsh-plugin-check": "company_skill",
  "dsh-security-audit": "company_skill",
  "dsh-session-health": "company_skill",
  "dsh-trace": "connector_gateway",
  "dsh-agent-budget": "native_tool",
  "dsh-llm-fallbacks": "native_tool",
  "dsh-tool-approval": "native_tool",
  "plugin-template": "universal_extension",
  "dsh-tps": "company_console",
}));

function slug(value) {
  return value.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

function parse(readme) {
  const entries = [];
  let category = null;
  for (const line of readme.split(/\r?\n/)) {
    const heading = line.match(/^## (?:[^A-Za-z]*)(.+)$/);
    if (heading) category = categoryByTitle.get(heading[1].trim()) ?? null;
    const item = line.match(/^- \[([^\]]+)\]\((https:\/\/github\.com\/[^)]+)\) — (.+)$/);
    if (!category || !item) continue;
    const [, categoryId, defaultLane, defaultEffect] = category;
    const name = item[1];
    const refs = native.get(name) ?? partial.get(name) ?? [];
    const status = blocked.has(name)
      ? "blocked"
      : native.has(name)
        ? "native_equivalent"
        : partial.has(name)
          ? "partial_equivalent"
          : "candidate";
    entries.push({
      id: `dsh/${slug(name)}`,
      name,
      upstream_url: item[2],
      category: categoryId,
      description: item[3],
      adaptation_lane: laneOverrides.get(name) ?? defaultLane,
      effect_class: effectOverrides.get(name) ?? defaultEffect,
      status,
      native_refs: refs,
      ...(blocked.has(name) ? { blocker: blocked.get(name) } : {}),
    });
  }
  return entries;
}

const inputFlag = process.argv.indexOf("--input");
const readme = inputFlag >= 0
  ? await readFile(resolve(process.argv[inputFlag + 1]), "utf8")
  : await fetch(SOURCE_URL).then((response) => {
      if (!response.ok) throw new Error(`catalog fetch failed: ${response.status}`);
      return response.text();
    });
const entries = parse(readme);
const expectedCounts = {
  ui_enhancements: 20,
  sessions_messages: 10,
  tools_capabilities: 20,
  workflow_automation: 10,
  notifications_integrations: 7,
  development_runtime: 17,
  just_for_fun: 11,
};
if (entries.length !== 95) throw new Error(`expected 95 catalog entries, parsed ${entries.length}`);
if (new Set(entries.map((entry) => entry.id)).size !== entries.length) throw new Error("duplicate adaptation id");
if (new Set(entries.map((entry) => entry.upstream_url)).size !== entries.length) throw new Error("duplicate upstream URL");
for (const [category, expected] of Object.entries(expectedCounts)) {
  const actual = entries.filter((entry) => entry.category === category).length;
  if (actual !== expected) throw new Error(`${category}: expected ${expected}, parsed ${actual}`);
}

const counts = (field) => Object.fromEntries(
  [...new Set(entries.map((entry) => entry[field]))].sort().map((value) => [value, entries.filter((entry) => entry[field] === value).length]),
);
const document = {
  schema: "hsm.company_os.dsh_adaptation_catalog.v1",
  source: {
    repository: "awesome-dsh-plugin/awesome-dsh-plugin",
    commit: SOURCE_COMMIT,
    readme_url: SOURCE_URL,
    headline_count_at_source: 94,
    parsed_count: entries.length,
  },
  policy: {
    catalog_import_is_not_activation: true,
    canonical_execution_authority: "Company OS",
    source_reuse_requires_license_clearance: true,
  },
  summary: {
    total: entries.length,
    by_category: expectedCounts,
    by_status: counts("status"),
    by_lane: counts("adaptation_lane"),
  },
  entries,
};
await writeFile(OUTPUT, `${JSON.stringify(document, null, 2)}\n`);
console.log(`wrote ${OUTPUT}: ${entries.length} entries`);
