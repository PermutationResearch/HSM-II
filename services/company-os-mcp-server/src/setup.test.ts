import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { executeCli, parseCliArgs } from "./cli.js";
import {
  detectSetupAgents,
  runInteractiveSetup,
  runSetup,
  selectSetupAgents,
  type SetupEnvironment,
  type SetupReport,
} from "./setup.js";

const PACKAGE = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as {
  name: string;
  version: string;
};
const PINNED = `${PACKAGE.name}@${PACKAGE.version}`;

type Fixture = { home: string; env: SetupEnvironment; execCalls: string[][] };

function fixture(options: { claudeCli?: boolean; platform?: NodeJS.Platform; apiUp?: boolean } = {}): Fixture {
  const home = mkdtempSync(join(tmpdir(), "companyos-setup-"));
  const execCalls: string[][] = [];
  const env: SetupEnvironment = {
    home,
    platform: options.platform ?? "darwin",
    appData: join(home, "AppData", "Roaming"),
    exec: async (file, args) => {
      execCalls.push([file, ...args]);
      if (!options.claudeCli) throw new Error(`spawn ${file} ENOENT`);
      return "";
    },
    fetchImpl: (async () => {
      if (!options.apiUp) throw new Error("connect ECONNREFUSED");
      return new Response("{}", { status: 200 });
    }) as typeof fetch,
  };
  return { home, env, execCalls };
}

function readJson(path: string): { mcpServers: Record<string, { command: string; args: string[]; env: Record<string, string>; type?: string }> } {
  return JSON.parse(readFileSync(path, "utf8"));
}

function agentRow(report: SetupReport, agent: string) {
  const row = report.agents.find((item) => item.agent === agent);
  assert.ok(row, `report must include ${agent}`);
  return row;
}

test("detection reports only agents whose home directories exist", async () => {
  const { home, env } = fixture();
  mkdirSync(join(home, ".cursor"));
  mkdirSync(join(home, ".codex"));
  const detected = (await detectSetupAgents(env)).filter((row) => row.detected).map((row) => row.agent);
  assert.deepEqual(detected, ["codex", "cursor"]);
  assert.deepEqual(selectSetupAgents(undefined, await detectSetupAgents(env)), ["codex", "cursor"]);
  assert.throws(() => selectSetupAgents("cursor,vim", []), /unknown: vim/);
});

test("setup merges a pinned, secret-free entry and keeps the agent's other servers", async () => {
  const { home, env } = fixture();
  const path = join(home, ".cursor", "mcp.json");
  mkdirSync(join(home, ".cursor"));
  writeFileSync(path, JSON.stringify({ mcpServers: { other: { command: "other-server", args: [] } }, theme: "dark" }));

  const report = await runSetup({ agents: ["cursor"], apiBase: "http://127.0.0.1:3847/", dryRun: false, env });

  assert.equal(report.ok, true);
  assert.equal(agentRow(report, "cursor").status, "written");
  assert.equal(agentRow(report, "cursor").action, "add");
  const config = readJson(path) as unknown as { mcpServers: Record<string, unknown>; theme: string };
  assert.equal(config.theme, "dark", "unrelated keys survive");
  assert.deepEqual(config.mcpServers.other, { command: "other-server", args: [] }, "other servers survive");
  assert.deepEqual(config.mcpServers["company-os"], {
    command: "npx",
    args: ["--yes", "--package", PINNED, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.doesNotMatch(readFileSync(path, "utf8"), /hsmp_|TOKEN|SECRET|PASSWORD|Bearer/i);
});

test("re-running setup is idempotent and does not rewrite an unchanged config", async () => {
  const { home, env } = fixture();
  mkdirSync(join(home, ".gemini"));
  await runSetup({ agents: ["gemini"], dryRun: false, env });
  const path = join(home, ".gemini", "settings.json");
  const before = statSync(path).mtimeMs;
  const again = await runSetup({ agents: ["gemini"], dryRun: false, env });
  assert.equal(agentRow(again, "gemini").status, "unchanged");
  assert.equal(statSync(path).mtimeMs, before, "an unchanged config is not rewritten");
  assert.equal(again.next_step, "Every selected agent is already configured.");
});

test("an unparseable config is left untouched while other agents still configure", async () => {
  const { home, env } = fixture();
  mkdirSync(join(home, ".cursor"));
  mkdirSync(join(home, ".codeium", "windsurf"), { recursive: true });
  const broken = join(home, ".cursor", "mcp.json");
  writeFileSync(broken, "{ // a comment makes this JSONC\n}");

  const report = await runSetup({ agents: ["cursor", "windsurf"], dryRun: false, env });

  assert.equal(report.ok, false);
  assert.equal(agentRow(report, "cursor").status, "failed");
  assert.match(agentRow(report, "cursor").error ?? "", /left untouched/);
  assert.equal(readFileSync(broken, "utf8"), "{ // a comment makes this JSONC\n}");
  assert.equal(agentRow(report, "windsurf").status, "written");
  assert.ok(readJson(join(home, ".codeium", "windsurf", "mcp_config.json")).mcpServers["company-os"]);
});

test("dry run reports the plan and writes nothing", async () => {
  const { home, env } = fixture();
  const report = await runSetup({ agents: ["cursor", "codex"], dryRun: true, env });
  assert.deepEqual(
    report.agents.map((row) => [row.agent, row.action, row.status]),
    [
      ["cursor", "add", "planned"],
      ["codex", "add", "planned"],
    ],
  );
  assert.throws(() => statSync(join(home, ".cursor", "mcp.json")));
  assert.throws(() => statSync(join(home, ".codex", "config.toml")));
  assert.match(report.next_step, /Dry run: nothing was written/);
});

test("codex gets a managed TOML block in CODEX_HOME that re-runs replace, not duplicate", async () => {
  const { home, env } = fixture();
  const codexHome = join(home, "codex-home");
  mkdirSync(codexHome);
  const path = join(codexHome, "config.toml");
  writeFileSync(path, 'model = "o3"\n');
  const withHome = { ...env, codexHome };

  await runSetup({ agents: ["codex"], dryRun: false, env: withHome });
  const again = await runSetup({ agents: ["codex"], apiBase: "http://127.0.0.1:9999", dryRun: false, env: withHome });

  assert.equal(agentRow(again, "codex").action, "update");
  const toml = readFileSync(path, "utf8");
  assert.match(toml, /^model = "o3"/, "the user's settings survive");
  assert.equal(toml.match(/\[mcp_servers\.company-os\]/g)?.length, 1);
  assert.match(toml, /HSM_COMPANY_API_BASE = "http:\/\/127\.0\.0\.1:9999"/);
  assert.ok(toml.includes(`"${PINNED}"`), "the entry pins this package version");
});

test("Claude Code is configured through its own CLI when installed, never by editing its live file", async () => {
  const { home, env, execCalls } = fixture({ claudeCli: true });
  const path = join(home, ".claude.json");
  writeFileSync(path, JSON.stringify({ userID: "u", mcpServers: {} }));

  const report = await runSetup({ agents: ["claude-code"], dryRun: false, env });

  assert.equal(agentRow(report, "claude-code").via, "claude-cli");
  assert.equal(readFileSync(path, "utf8"), JSON.stringify({ userID: "u", mcpServers: {} }), "the live file is not edited");
  const add = execCalls.find((call) => call[2] === "add-json");
  assert.ok(add, "add-json is invoked");
  assert.deepEqual(add.slice(0, 6), ["claude", "mcp", "add-json", "-s", "user", "company-os"]);
  assert.deepEqual(JSON.parse(add[6]), {
    type: "stdio",
    command: "npx",
    args: ["--yes", "--package", PINNED, "company-os-mcp-server"],
    env: { HSM_COMPANY_API_BASE: "http://127.0.0.1:3847" },
  });
  assert.equal(execCalls.some((call) => call[2] === "remove"), false, "nothing to remove on first add");
});

test("an outdated Claude Code entry is removed then re-added, because add-json refuses an existing name", async () => {
  const { home, env, execCalls } = fixture({ claudeCli: true });
  writeFileSync(
    join(home, ".claude.json"),
    JSON.stringify({ mcpServers: { "company-os": { type: "stdio", command: "npx", args: ["old"], env: {} } } }),
  );
  await runSetup({ agents: ["claude-code"], dryRun: false, env });
  assert.deepEqual(
    execCalls.filter((call) => call[1] === "mcp").map((call) => call[2]),
    ["remove", "add-json"],
  );
});

test("without the Claude CLI, Claude Code's user config is merged as a file", async () => {
  const { home, env } = fixture({ claudeCli: false });
  writeFileSync(join(home, ".claude.json"), JSON.stringify({ userID: "u" }));
  const report = await runSetup({ agents: ["claude-code"], dryRun: false, env });
  assert.equal(agentRow(report, "claude-code").via, "file");
  const config = readJson(join(home, ".claude.json")) as unknown as { userID: string; mcpServers: Record<string, { type?: string }> };
  assert.equal(config.userID, "u");
  assert.equal(config.mcpServers["company-os"].type, "stdio");
});

test("Claude Desktop's config path follows the operating system", async () => {
  const mac = fixture({ platform: "darwin" });
  const windows = fixture({ platform: "win32" });
  assert.equal(
    agentRow(await runSetup({ agents: ["claude-desktop"], dryRun: true, env: mac.env }), "claude-desktop").path,
    join(mac.home, "Library", "Application Support", "Claude", "claude_desktop_config.json"),
  );
  assert.equal(
    agentRow(await runSetup({ agents: ["claude-desktop"], dryRun: true, env: windows.env }), "claude-desktop").path,
    join(windows.home, "AppData", "Roaming", "Claude", "claude_desktop_config.json"),
  );
});

test("the API probe is informational: an unreachable Company OS still configures agents", async () => {
  const down = fixture({ apiUp: false });
  mkdirSync(join(down.home, ".cursor"));
  const report = await runSetup({ agents: ["cursor"], dryRun: false, env: down.env });
  assert.equal(report.ok, true);
  assert.equal(report.api.reachable, false);
  const up = fixture({ apiUp: true });
  assert.equal((await runSetup({ agents: [], dryRun: true, env: up.env })).api.reachable, true);
});

test("an API base carrying credentials is refused before anything is written", async () => {
  const { env } = fixture();
  await assert.rejects(
    runSetup({ agents: ["cursor"], apiBase: "http://admin:pw@127.0.0.1:3847", dryRun: false, env }),
    /must not carry credentials/,
  );
});

function scriptedIo(answers: string[]) {
  const asked: string[] = [];
  let written = "";
  return {
    io: {
      ask: async (question: string) => {
        asked.push(question);
        return answers.shift() ?? "";
      },
      write: (text: string) => {
        written += text;
      },
    },
    asked,
    written: () => written,
  };
}

test("the guided flow preselects detected agents and writes only after confirmation", async () => {
  const { home, env } = fixture();
  mkdirSync(join(home, ".cursor"));
  const declined = scriptedIo(["", "", "n"]);
  const cancelled = await runInteractiveSetup(declined.io, { env });
  assert.deepEqual(cancelled, { schema: "hsm.company_os.setup.v1", ok: true, cancelled: true });
  assert.throws(() => statSync(join(home, ".cursor", "mcp.json")), "declining writes nothing");
  assert.match(declined.written(), /\[x\] Cursor/);
  assert.match(declined.asked[0], /\[4\]/, "the detected agent's number is the default selection");
  assert.match(declined.written(), /add .*mcp\.json/, "the review lists the exact file");

  const accepted = scriptedIo(["", "http://127.0.0.1:4000", ""]);
  const report = (await runInteractiveSetup(accepted.io, { env })) as SetupReport;
  assert.equal(agentRow(report, "cursor").status, "written");
  assert.equal(readJson(join(home, ".cursor", "mcp.json")).mcpServers["company-os"].env.HSM_COMPANY_API_BASE, "http://127.0.0.1:4000");
});

test("the guided flow accepts agent ids as well as numbers and rejects unknown ones", async () => {
  const { home, env } = fixture();
  const byId = scriptedIo(["windsurf", "", "y"]);
  const report = (await runInteractiveSetup(byId.io, { env })) as SetupReport;
  assert.deepEqual(report.agents.map((row) => row.agent), ["windsurf"]);
  assert.ok(readJson(join(home, ".codeium", "windsurf", "mcp_config.json")).mcpServers["company-os"]);
  await assert.rejects(runInteractiveSetup(scriptedIo(["emacs"]).io, { env }), /unknown agent "emacs"/);
});

test("setup parses its flags and refuses to write non-interactively without --yes", async () => {
  assert.deepEqual(parseCliArgs(["setup", "--agents", "cursor,codex", "--api-base", "http://127.0.0.1:3847", "--yes"]), {
    kind: "setup",
    agents: "cursor,codex",
    apiBase: "http://127.0.0.1:3847",
    authHome: undefined,
    yes: true,
    dryRun: false,
  });
  assert.throws(() => parseCliArgs(["setup", "cursor"]), /setup expects 0 positional arguments/);
  await assert.rejects(executeCli(parseCliArgs(["setup", "--agents", "cursor"])), /pass --yes \(or --dry-run\)/);
});
