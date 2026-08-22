import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { executeCli, parseCliArgs } from "./cli.js";

const packageMetadata = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
) as { name: string; version: string };
const packageReference = `${packageMetadata.name}@${packageMetadata.version}`;

test("connect codex compiles a project-scoped, secret-free integration", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-codex-"));
  mkdirSync(join(projectDir, ".codex"));
  writeFileSync(join(projectDir, ".codex", "config.toml"), "[features]\nhooks = true\n", "utf8");

  const authHome = join(projectDir, "company-os-auth");
  const result = await executeCli(parseCliArgs([
    "connect", "codex", "--project-dir", projectDir, "--install-dir", authHome, "--no-start",
  ]));
  assert.deepEqual(result, {
    host: "codex",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".codex", "config.toml"),
    next_step: "Reload Codex in this project, then ask it to start the Company Passport.",
  });

  const manifest = readFileSync(join(projectDir, "companyos.integration.json"), "utf8");
  const config = readFileSync(join(projectDir, ".codex", "config.toml"), "utf8");
  assert.match(manifest, /"transport": "stdio"/);
  assert.match(config, /\[features\]\nhooks = true/);
  assert.match(config, /\[mcp_servers\.company-os\]/);
  assert.match(config, /command = "npx"/);
  assert.match(config, new RegExp(packageReference.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  assert.match(config, new RegExp(`HSMII_HOME = "${authHome.replaceAll("\\", "\\\\")}"`));
  assert.doesNotMatch(`${manifest}\n${config}`, /(?:TOKEN|SECRET|PASSWORD)\s*[=:]/i);
});

test("connect claude merges Company OS into the project MCP config", async () => {
  const projectDir = mkdtempSync(join(tmpdir(), "companyos-connect-claude-"));
  writeFileSync(
    join(projectDir, ".mcp.json"),
    `${JSON.stringify({ mcpServers: { existing: { command: "existing-mcp" } }, projectSetting: true }, null, 2)}\n`,
    "utf8",
  );

  const result = await executeCli(parseCliArgs(["connect", "claude", "--project-dir", projectDir, "--no-start"]));
  assert.deepEqual(result, {
    host: "claude",
    manifest: join(projectDir, "companyos.integration.json"),
    config: join(projectDir, ".mcp.json"),
    next_step: "Reload Claude Code in this project, then ask it to start the Company Passport.",
  });

  const config = JSON.parse(readFileSync(join(projectDir, ".mcp.json"), "utf8"));
  assert.equal(config.projectSetting, true);
  assert.deepEqual(config.mcpServers.existing, { command: "existing-mcp" });
  assert.deepEqual(config.mcpServers["company-os"], {
    type: "stdio",
    command: "npx",
    args: ["--yes", "--package", packageReference, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.doesNotMatch(JSON.stringify(config), /(?:TOKEN|SECRET|PASSWORD)/i);
});

test("connect defaults to companion bootstrap and accepts config-only mode", () => {
  assert.deepEqual(parseCliArgs(["connect", "codex", "--install-dir", "/tmp/company-os"]), {
    kind: "connect",
    host: "codex",
    projectDir: undefined,
    apiBase: undefined,
    installDir: "/tmp/company-os",
    installer: undefined,
    start: true,
    openBrowser: false,
  });
  const explicitlyOpened = parseCliArgs(["connect", "codex", "--open"]);
  assert.equal(explicitlyOpened.kind === "connect" && explicitlyOpened.openBrowser, true);
  const noStart = parseCliArgs(["connect", "claude", "--no-start"]);
  assert.equal(noStart.kind === "connect" && noStart.start, false);
});
