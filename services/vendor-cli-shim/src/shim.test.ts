/**
 * Deterministic shim tests — no network, no vendor CLI, no database.
 *
 * The shim is not in the tool path (tool calls go CLI → executor MCP), so what
 * matters here is the frame stream the host validates and the launch config
 * that keeps the CLI's native mutators off.
 */

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { test } from "node:test";
import { PassThrough } from "node:stream";
import { mkdtemp, readFile, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { FrameWriter, readBoundedLines } from "./frames.js";
import { buildModelFacingPrompt, validateHostModelBinding, vendorCliEnvironment } from "./index.js";
import { claudeCodeAdapter, mcpToolName } from "./providers/claude-code.js";
import { codexAdapter, configPath as codexConfigPath } from "./providers/codex.js";
import { geminiAdapter, settingsPath } from "./providers/gemini.js";
import {
  opencodeAdapter,
  configPath as opencodeConfigPath,
  verifyFreeSession,
} from "./providers/opencode.js";
import type {
  FrameIdentity,
  HostModelBinding,
  ProviderLaunch,
  EditFormatSelection,
  SequencedFrame,
} from "./types.js";

const CODEX_BINDING: HostModelBinding = {
  schema: "hsm.company_os.host_model_binding.v1",
  provider: "codex",
  model: "openai/gpt-5.3-codex",
  source: "codex_host",
  attestation: { authority: "codex", reference: "sha256:edit-format-test" },
  fallback_policy: "deny",
  requested_model: "openai/gpt-5.3-codex",
  effective_model: "openai/gpt-5.3-codex",
};
const CODEX_BINDING_DIGEST = `sha256:${createHash("sha256")
  .update(JSON.stringify(CODEX_BINDING))
  .digest("hex")}`;
const APPLY_PATCH_SELECTION_DIGEST = `sha256:${createHash("sha256")
  .update(
    JSON.stringify({
      schema: "hsm.company_os.edit_format_selection.v1",
      selector_version: "model-family-v1",
      format: "apply_patch",
      requested_format: null,
      publication_backend: "governed_hashline",
      reason: "codex_family",
      binding_digest: CODEX_BINDING_DIGEST,
    }),
  )
  .digest("hex")}`;
const APPLY_PATCH_SELECTION: EditFormatSelection = {
  schema: "hsm.company_os.edit_format_selection.v1",
  selector_version: "model-family-v1",
  format: "apply_patch",
  publication_backend: "governed_hashline",
  reason: "codex_family",
  binding_digest: CODEX_BINDING_DIGEST,
  selection_digest: APPLY_PATCH_SELECTION_DIGEST,
};

function selectionFor(
  binding: HostModelBinding,
  format: EditFormatSelection["format"],
  reason: string,
): EditFormatSelection {
  const binding_digest = `sha256:${createHash("sha256")
    .update(JSON.stringify(binding))
    .digest("hex")}`;
  const selection = {
    schema: "hsm.company_os.edit_format_selection.v1",
    selector_version: "model-family-v1",
    format,
    requested_format: null,
    publication_backend: "governed_hashline",
    reason,
    binding_digest,
  } as const;
  return {
    ...selection,
    selection_digest: `sha256:${createHash("sha256")
      .update(JSON.stringify(selection))
      .digest("hex")}`,
  };
}

const IDENTITY: FrameIdentity = {
  company_id: "00000000-0000-0000-0000-0000000000c0",
  task_id: "00000000-0000-0000-0000-0000000000ta",
  run_id: "00000000-0000-0000-0000-0000000000r0",
  attempt_id: "00000000-0000-0000-0000-0000000000a0",
};

test(
  "invalid provider evidence makes the launched shim fail even when CLI exits zero",
  { timeout: 10000 },
  async () => {
    const root = await mkdtemp(join(tmpdir(), "shim-evidence-"));
    const binary = join(root, "fake-codex");
    await writeFile(
      binary,
      '#!/bin/sh\nprintf \'%s\\n\' \'{"type":"turn.completed","usage":{"input_tokens":-1,"output_tokens":2}}\'\nexit 0\n',
      { mode: 0o700 },
    );
    const child = spawn(process.execPath, ["--import", "tsx", "src/index.ts"], {
      cwd: process.cwd(),
      env: {
        ...process.env,
        HOME: root,
        HSM_EXECUTOR_MCP_COMMAND: "/unused",
        HSM_EXECUTOR_MCP_SCRIPT: "/unused",
        HSM_EXECUTOR_URL: "http://127.0.0.1:1",
        HSM_EXECUTOR_RUN_TOKEN: "fixture",
      },
      stdio: ["pipe", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += String(chunk);
    });
    child.stderr.on("data", (chunk) => {
      stderr += String(chunk);
    });
    const exit = new Promise<number | null>((resolve, reject) => {
      child.once("error", reject);
      child.once("close", resolve);
    });
    try {
      child.stdin.end(
        `${JSON.stringify({
          protocol_major: 1,
          identity: IDENTITY,
          agent_id: "fixture",
          run_token: "fixture",
          capabilities: [],
          expires_at_epoch_ms: Date.now() + 10000,
          prompt: "fixture",
          host_model_binding: CODEX_BINDING,
          edit_format_selection: APPLY_PATCH_SELECTION,
          provider: { name: "codex", clone_root: root, binary, disallowed_native_tools: [] },
        })}\n`,
      );
      const code = await exit;
      const terminals = stdout
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
        .filter((entry) => entry.frame?.type === "terminal");
      assert.equal(terminals.length, 1, stderr);
      assert.equal(terminals[0].frame.outcome, "failed", stdout);
      assert.match(terminals[0].frame.detail, /provider usage/);
      assert.equal(code, 1);
    } finally {
      child.kill("SIGKILL");
      await exit;
      await rm(root, { recursive: true, force: true });
    }
  },
);

/**
 * Captures frames synchronously. A real stream's `data` events are async, which
 * would race these assertions; `FrameWriter` only ever calls `write`.
 */
class Capture {
  readonly lines: string[] = [];

  write(chunk: string): boolean {
    for (const line of chunk.split("\n")) {
      if (line.trim().length > 0) this.lines.push(line);
    }
    return true;
  }

  frames(): SequencedFrame[] {
    return this.lines.map((line) => JSON.parse(line) as SequencedFrame);
  }

  asStream(): NodeJS.WritableStream {
    return this as unknown as NodeJS.WritableStream;
  }
}

async function launchFixture(overrides: Partial<ProviderLaunch> = {}): Promise<ProviderLaunch> {
  const root = await mkdtemp(join(tmpdir(), "shim-launch-"));
  return {
    binary: "/usr/local/bin/vendor",
    prompt: "do the thing",
    hostModelBinding: {
      schema: "hsm.company_os.host_model_binding.v1",
      effective_model: "test/model",
      model: "test/model",
      provider: "claude",
      source: "claude_host",
      attestation: { authority: "claude", reference: "sha256:test-host" },
      fallback_policy: "deny",
    },
    home: join(root, "home"),
    configDir: root,
    mcpServerName: "executor",
    mcpServer: {
      command: "/usr/bin/tsx",
      args: ["/opt/hsm/services/executor/src/mcp-server.ts"],
      env: { HSM_EXECUTOR_URL: "http://127.0.0.1:3849", HSM_EXECUTOR_RUN_TOKEN: "t" },
    },
    disallowedNativeTools: ["Edit", "Write"],
    allowedTools: ["execute"],
    ...overrides,
  };
}

test("selected edit format becomes an explicit model-facing contract", () => {
  const prompt = buildModelFacingPrompt(
    "Change the greeting.",
    APPLY_PATCH_SELECTION,
    CODEX_BINDING,
  );

  assert.match(prompt, /selected edit format: apply_patch/);
  assert.match(prompt, /Plan the change as patch-style hunks/);
  assert.match(prompt, /tools\.call\("edit"/);
  assert.match(prompt, /governed_hashline/);
  assert.match(prompt, /Change the greeting\./);
});

test("Claude and unknown families receive their selected planning syntax", () => {
  const claudeBinding: HostModelBinding = {
    ...CODEX_BINDING,
    model: "anthropic/claude-opus-5",
    effective_model: "anthropic/claude-opus-5",
    source: "claude_host",
    attestation: { authority: "claude", reference: "sha256:edit-format-test" },
  };
  const claudePrompt = buildModelFacingPrompt(
    "Change it.",
    selectionFor(claudeBinding, "str_replace", "claude_family"),
    claudeBinding,
  );
  assert.match(claudePrompt, /Plan the change as exact old_string\/new_string replacements/);

  const unknownBinding: HostModelBinding = {
    ...CODEX_BINDING,
    model: "research/novel-model-v1",
    effective_model: "research/novel-model-v1",
  };
  const fallbackPrompt = buildModelFacingPrompt(
    "Change it.",
    selectionFor(unknownBinding, "hashline_anchored", "unknown_model_family_fallback"),
    unknownBinding,
  );
  assert.match(fallbackPrompt, /Plan the change using line-anchored context/);
});

test("model-facing edit contract rejects a publication backend substitution", () => {
  assert.throws(
    () =>
      buildModelFacingPrompt(
        "Change it.",
        { ...APPLY_PATCH_SELECTION, publication_backend: "raw_filesystem" },
        CODEX_BINDING,
      ),
    /publication backend must be governed_hashline/,
  );
});

test("model-facing edit contract rejects a binding or model-family substitution", () => {
  assert.throws(
    () =>
      buildModelFacingPrompt(
        "Change it.",
        { ...APPLY_PATCH_SELECTION, binding_digest: `sha256:${"c".repeat(64)}` },
        CODEX_BINDING,
      ),
    /binding digest contradicts/,
  );
  assert.throws(
    () =>
      buildModelFacingPrompt(
        "Change it.",
        { ...APPLY_PATCH_SELECTION, format: "str_replace" },
        CODEX_BINDING,
      ),
    /format contradicts bound model family/,
  );
  assert.throws(
    () =>
      buildModelFacingPrompt(
        "Change it.",
        { ...APPLY_PATCH_SELECTION, selection_digest: `sha256:${"d".repeat(64)}` },
        CODEX_BINDING,
      ),
    /selection digest contradicts/,
  );
});

test("frames carry a gapless sequence the host validator accepts", () => {
  const capture = new Capture();
  const writer = new FrameWriter(IDENTITY, capture.asStream());

  writer.emit({ type: "hello", protocol_major: 1, capabilities: ["read"] });
  writer.emit({ type: "run_start" });
  writer.emit({ type: "text_delta", text: "hi" });

  const frames = capture.frames();
  assert.deepEqual(
    frames.map((f) => f.sequence),
    [0, 1, 2],
  );
  assert.deepEqual(frames[0]?.identity, IDENTITY);
});

test("nothing is emitted after the terminal frame", () => {
  const capture = new Capture();
  const writer = new FrameWriter(IDENTITY, capture.asStream());

  writer.emit({ type: "terminal", outcome: "succeeded", detail: null });
  writer.emit({ type: "text_delta", text: "must not appear" });

  const frames = capture.frames();
  assert.equal(frames.length, 1);
  assert.equal(frames[0]?.frame.type, "terminal");
  assert.equal(writer.terminated, true);
});

test("a bounded line reader refuses an oversized line instead of truncating", async () => {
  const source = new PassThrough();
  source.end(`${"x".repeat(64)}\n`);
  const lines = readBoundedLines(source, 8);
  await assert.rejects(() => lines.next(), /exceeded 8 bytes/);
});

test("claude adapter refuses to launch without a native mutator deny list", async () => {
  const launch = await launchFixture({ disallowedNativeTools: [] });
  await claudeCodeAdapter.prepare(launch);
  assert.throws(() => claudeCodeAdapter.buildArgv(launch), /non-empty disallowed native tool list/);
});

test("claude argv points at the executor MCP and denies builtin mutators", async () => {
  const launch = await launchFixture();
  await claudeCodeAdapter.prepare(launch);
  const argv = claudeCodeAdapter.buildArgv(launch);

  // Allowed tools are the executor's surface, not the run's capability names.
  assert.equal(argv[argv.indexOf("--allowedTools") + 1], mcpToolName("execute", "executor"));
  assert.equal(argv[argv.indexOf("--disallowedTools") + 1], "Edit,Write");
  assert.ok(argv.includes("stream-json"));

  const configPath = argv[argv.indexOf("--mcp-config") + 1] as string;
  const config = JSON.parse(await readFile(configPath, "utf8"));
  assert.equal(config.mcpServers.executor.command, "/usr/bin/tsx");
  assert.equal(config.mcpServers.executor.env.HSM_EXECUTOR_URL, "http://127.0.0.1:3849");
  assert.equal(config.mcpServers.executor.env.HSM_EXECUTOR_RUN_TOKEN, "t");
  assert.equal(config.mcpServers.executor.env.HSM_EXECUTOR_CONTROL_TOKEN, undefined);
  // Evidence is journaled by the executor; the model-reachable MCP server gets
  // no evidence file to write.
  assert.deepEqual(
    Object.keys(config.mcpServers.executor.env).filter((name) =>
      name.startsWith("HSM_VENDOR_MCP_"),
    ),
    [],
  );
});

test("vendor child does not inherit executor credentials", () => {
  const child = vendorCliEnvironment({
    PATH: "/usr/bin",
    HSM_EXECUTOR_RUN_TOKEN: "run-scope",
    HSM_EXECUTOR_CONTROL_TOKEN: "host-control",
    HSM_EXECUTOR_SOURCE_ADMIN_TOKEN: "source-admin",
  });
  assert.equal(child.PATH, "/usr/bin");
  assert.equal(child.HSM_EXECUTOR_RUN_TOKEN, undefined);
  assert.equal(child.HSM_EXECUTOR_CONTROL_TOKEN, undefined);
  assert.equal(child.HSM_EXECUTOR_SOURCE_ADMIN_TOKEN, undefined);
});

test("claude and codex receive the immutable host-selected model", async () => {
  const binding: HostModelBinding = {
    schema: "hsm.company_os.host_model_binding.v1",
    effective_model: "frontier-model-2026",
    model: "frontier-model-2026",
    provider: "claude",
    source: "claude_host",
    attestation: { authority: "claude", reference: "sha256:test-host" },
    fallback_policy: "deny",
    metadata: { picker: "verified-host" },
  };
  const launch = await launchFixture({ hostModelBinding: binding });
  await claudeCodeAdapter.prepare(launch);
  await codexAdapter.prepare(launch);

  const claudeArgv = claudeCodeAdapter.buildArgv(launch);
  assert.equal(claudeArgv[claudeArgv.indexOf("--model") + 1], binding.model);
  assert.deepEqual(codexAdapter.buildArgv(launch), [
    "exec",
    "--json",
    "--model",
    binding.model,
    launch.prompt,
  ]);
  assert.deepEqual(JSON.parse(JSON.stringify(binding)), binding);
});

test("Company-adopted fallback reasons may contain bounded explanatory text", () => {
  const binding: HostModelBinding = {
    schema: "hsm.company_os.host_model_binding.v1",
    effective_model: "qwen2.5:1.5b",
    model: "qwen2.5:1.5b",
    provider: "ollama",
    source: "company_adopted_fallback",
    attestation: { authority: "company_os", reference: "company_active_model:qwen2.5:1.5b" },
    fallback_policy: "company_adopted",
    fallback_reason: "no attended host authority; use the adopted model",
  };
  assert.doesNotThrow(() => validateHostModelBinding(binding, "ollama"));
  assert.throws(
    () => validateHostModelBinding({ ...binding, fallback_reason: "line\nbreak" }, "ollama"),
    /fallback_reason is invalid/,
  );
});

test("provider adapters refuse flag-shaped host model identifiers", async () => {
  const launch = await launchFixture({
    hostModelBinding: { model: "--dangerously-bypass-approvals" } as HostModelBinding,
  });
  await claudeCodeAdapter.prepare(launch);
  assert.throws(
    () => claudeCodeAdapter.buildArgv(launch),
    /model binding (model is required|contains an invalid model identifier)/,
  );
  assert.throws(
    () => codexAdapter.buildArgv(launch),
    /model binding (model is required|contains an invalid model identifier)/,
  );
});

test("every model-aware vendor adapter pins the host-selected model", async () => {
  const geminiBinding: HostModelBinding = {
    schema: "hsm.company_os.host_model_binding.v1",
    effective_model: "gemini-3.1-pro",
    model: "gemini-3.1-pro",
    provider: "gemini",
    source: "zeron_selected",
    attestation: { authority: "zeron", reference: "zeron-run:test" },
    fallback_policy: "deny",
  };
  const geminiLaunch = await launchFixture({ hostModelBinding: geminiBinding });
  await geminiAdapter.prepare(geminiLaunch);
  const geminiArgv = geminiAdapter.buildArgv(geminiLaunch);
  assert.equal(geminiArgv[geminiArgv.indexOf("--model") + 1], geminiBinding.effective_model);

  const opencodeBinding: HostModelBinding = {
    ...geminiBinding,
    effective_model: "openrouter/qwen3-coder",
    model: "openrouter/qwen3-coder",
    // Zeron records the selected inference provider, not the executable
    // adapter name. The shim must preserve that distinction.
    provider: "openrouter",
  };
  const opencodeLaunch = await launchFixture({ hostModelBinding: opencodeBinding });
  await opencodeAdapter.prepare(opencodeLaunch);
  const opencodeArgv = opencodeAdapter.buildArgv(opencodeLaunch);
  assert.equal(opencodeArgv[opencodeArgv.indexOf("--model") + 1], opencodeBinding.effective_model);
});

test("vendor adapters refuse an empty bound model instead of selecting an ambient default", async () => {
  const launch = await launchFixture({
    hostModelBinding: {
      schema: "hsm.company_os.host_model_binding.v1",
      effective_model: "",
      model: "",
      provider: "claude",
      source: "claude_host",
      attestation: { authority: "claude", reference: "sha256:test-host" },
      fallback_policy: "deny",
    } as HostModelBinding,
  });
  await claudeCodeAdapter.prepare(launch);
  assert.throws(
    () => claudeCodeAdapter.buildArgv(launch),
    /model binding.*(required|incomplete)|invalid model identifier/,
  );
});

test("gemini refuses to launch without a deny list, since its deny lives in config", async () => {
  const launch = await launchFixture({ disallowedNativeTools: [] });
  await assert.rejects(
    () => geminiAdapter.prepare(launch),
    /non-empty disallowed native tool list/,
  );
  // Nothing should have been written for a refused launch.
  await assert.rejects(() => readFile(settingsPath(launch.home), "utf8"));
});

test("gemini writes settings into the per-run home, never the operator home", async () => {
  const launch = await launchFixture({
    disallowedNativeTools: ["write_file", "run_shell_command"],
  });
  await geminiAdapter.prepare(launch);

  const settings = JSON.parse(await readFile(settingsPath(launch.home), "utf8"));
  assert.deepEqual(settings.excludeTools, ["write_file", "run_shell_command"]);
  assert.equal(settings.mcpServers.executor.command, "/usr/bin/tsx");
  assert.ok(settingsPath(launch.home).startsWith(launch.home));
});

test("gemini argv runs non-interactively and scopes allowed tools", async () => {
  const launch = await launchFixture({ disallowedNativeTools: ["write_file"] });
  await geminiAdapter.prepare(launch);
  const argv = geminiAdapter.buildArgv(launch);

  assert.equal(argv[argv.indexOf("--prompt") + 1], "do the thing");
  assert.equal(argv[argv.indexOf("--allowed-tools") + 1], "execute");
  assert.equal(argv[argv.indexOf("--output-format") + 1], "json");
});

test("claude stream translation maps text and thinking, and never emits tool_request", () => {
  const line = JSON.stringify({
    type: "assistant",
    message: {
      role: "assistant",
      content: [
        { type: "text", text: "reply" },
        { type: "thinking", thinking: "reasoning" },
        { type: "tool_use", id: "tu-1", name: "mcp__executor__execute", input: { code: "x" } },
      ],
    },
  });

  const frames = claudeCodeAdapter.translate(line);
  assert.deepEqual(frames, [
    { type: "text_delta", text: "reply" },
    { type: "thinking_delta", text: "reasoning" },
    { type: "tool_input_delta", tool_call_id: "tu-1", partial_json: '{"code":"x"}' },
  ]);
  // The shim is not in the tool path; a request frame here would be a lie.
  assert.equal(
    frames.some((f) => f.type === "tool_request"),
    false,
  );
});

test("provider streams expose model observations for host binding verification", () => {
  assert.deepEqual(
    claudeCodeAdapter.translate(
      JSON.stringify({ type: "system", subtype: "init", model: "claude-opus-5" }),
    ),
    [{ type: "model_observed", model: "claude-opus-5" }],
  );
  assert.deepEqual(
    geminiAdapter.translate(JSON.stringify({ model: "gemini-3.1-pro", response: "answer" })),
    [
      { type: "model_observed", model: "gemini-3.1-pro" },
      { type: "text_delta", text: "answer" },
    ],
  );
  assert.deepEqual(
    opencodeAdapter.translate(
      JSON.stringify({ type: "text", modelID: "openrouter/qwen3-coder", text: "answer" }),
    ),
    [
      { type: "model_observed", model: "openrouter/qwen3-coder" },
      { type: "text_delta", text: "answer" },
    ],
  );
});

test("gemini translation extracts assistant text and never emits tool_request", () => {
  assert.deepEqual(geminiAdapter.translate(JSON.stringify({ response: "the answer" })), [
    { type: "text_delta", text: "the answer" },
  ]);
  // An unfamiliar shape is surfaced rather than silently dropped.
  const odd = geminiAdapter.translate(JSON.stringify({ unexpected: 1 }));
  assert.equal(odd.length, 1);
  assert.equal(odd[0]?.type, "text_delta");
  assert.deepEqual(geminiAdapter.translate("not json"), []);
});

test("claude keeps stdin open for turns, which is what makes it steerable", async () => {
  const launch = await launchFixture();
  await claudeCodeAdapter.prepare(launch);
  const argv = claudeCodeAdapter.buildArgv(launch);

  assert.equal(claudeCodeAdapter.promptOnStdin, true);
  assert.equal(argv[argv.indexOf("--input-format") + 1], "stream-json");
  // The prompt is a stdin turn, so it must NOT also be passed in argv.
  assert.ok(!argv.includes(launch.prompt));
  // Injected turns are echoed back, so the transcript shows cause with effect.
  assert.ok(argv.includes("--replay-user-messages"));
});

test("claude encodes a steer as a user turn the CLI will read", () => {
  const turn = claudeCodeAdapter.encodeUserTurn("change course");
  assert.ok(turn, "claude must be able to encode a turn");
  assert.deepEqual(JSON.parse(turn), {
    type: "user",
    message: { role: "user", content: [{ type: "text", text: "change course" }] },
  });
  // One line, or it would corrupt the CLI's NDJSON input stream.
  assert.equal(turn.includes("\n"), false);
});

/**
 * The load-bearing invariant across both halves: a CLI that cannot read stdin
 * turns must also refuse to encode one. If these disagreed, the shim would
 * write bytes into a closed pipe and the operator would be told the agent had
 * been redirected while it carried on with the original task.
 */
test("a provider that does not read stdin turns cannot encode one either", () => {
  for (const adapter of [claudeCodeAdapter, codexAdapter, geminiAdapter, opencodeAdapter]) {
    const encoded = adapter.encodeUserTurn("guidance");
    assert.equal(
      encoded !== null,
      adapter.promptOnStdin,
      `${adapter.name}: promptOnStdin and encodeUserTurn disagree`,
    );
  }
  // Pinned explicitly so a future provider change is a deliberate edit.
  assert.equal(geminiAdapter.promptOnStdin, false);
  assert.equal(geminiAdapter.encodeUserTurn("guidance"), null);
});

test("opencode writes a private MCP config and denies native mutators", async () => {
  const launch = await launchFixture({
    disallowedNativeTools: ["edit", "write", "bash"],
  });
  await opencodeAdapter.prepare(launch);
  const config = JSON.parse(await readFile(opencodeConfigPath(launch.home), "utf8"));
  assert.deepEqual(config.mcp.servers.executor.command, [
    "/usr/bin/tsx",
    "/opt/hsm/services/executor/src/mcp-server.ts",
  ]);
  assert.equal(config.mcp.servers.executor.environment.HSM_EXECUTOR_RUN_TOKEN, "t");
  assert.equal(config.mcp.servers.executor.codemode, false);
  assert.deepEqual(config.permissions, [
    { action: "*", resource: "*", effect: "deny" },
    { action: "executor_execute", resource: "*", effect: "allow" },
  ]);
  assert.deepEqual(opencodeAdapter.buildArgv(launch), [
    "run",
    "--standalone",
    "--title",
    "HSM worker",
    "--format",
    "json",
    "--model",
    "test/model",
    "--",
    "do the thing",
  ]);
});

test("OpenCode v2 free runs pin the model and restrict the provider to OpenCode", async () => {
  const model = "opencode/deepseek-v4.1-flash-free";
  const launch = await launchFixture({
    hostModelBinding: {
      schema: "hsm.company_os.host_model_binding.v1",
      provider: "opencode",
      model,
      effective_model: model,
      source: "company_adopted_fallback",
      fallback_policy: "company_adopted",
      fallback_reason: "adopted model",
      attestation: { authority: "company_os", reference: "company_active_model:" + model },
    },
    disallowedNativeTools: ["edit", "bash"],
  });
  validateHostModelBinding(launch.hostModelBinding!, "opencode");
  await opencodeAdapter.prepare(launch);
  const config = JSON.parse(await readFile(opencodeConfigPath(launch.home), "utf8"));
  assert.deepEqual(
    config.policies.filter((rule: { action: string }) => rule.action === "provider.use"),
    [
      { action: "provider.use", resource: "*", effect: "deny" },
      { action: "provider.use", resource: "opencode", effect: "allow" },
    ],
  );
  assert.equal(config.model, model);
  assert.equal(config.update, "disable");
  assert.ok(opencodeAdapter.buildArgv(launch).includes("--standalone"));
});

test("OpenCode quota errors cannot settle as success even on a zero exit", () => {
  assert.throws(
    () =>
      opencodeAdapter.translate(
        JSON.stringify({
          type: "error",
          error: { type: "provider.free-limit", status: 429, retryAfterMs: 3710000 },
        }),
      ),
    /quota exhausted.*3710 seconds/i,
  );
});

test("OpenCode verifies each assistant charge even with a zero-cost session header", async () => {
  const launch = await launchFixture();
  const root = launch.configDir;
  const binary = join(root, "fixture-opencode");
  const model = { providerID: "opencode", id: "deepseek-v4.1-flash-free" };
  const info = { id: "ses_test", outcome: "succeeded", model, cost: 0 };
  const message = { type: "assistant", finish: "stop", model };
  const receipt = (cost: number) =>
    JSON.stringify({
      info,
      messages: [
        { ...message, cost },
        { type: "idle", outcome: "succeeded" },
      ],
    });
  try {
    await writeFile(
      binary,
      `#!/bin/sh
test "$*" = "session export ses_test --standalone" || exit 1
printf '%s\\n' "$RECEIPT"
`,
      { mode: 0o700 },
    );
    const verify = (cost: number) =>
      verifyFreeSession({ ...launch, binary, home: root }, { RECEIPT: receipt(cost) }, info.id);
    assert.deepEqual(await verify(0), {
      type: "model_observed",
      model: "opencode/deepseek-v4.1-flash-free",
    });
    await assert.rejects(verify(1), /cost mismatch/);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("OpenCode step usage includes cached input and reasoning tokens", () => {
  assert.deepEqual(
    opencodeAdapter.translate(
      JSON.stringify({
        type: "step_finish",
        part: {
          type: "step-finish",
          id: "prt_1",
          reason: "stop",
          cost: 0,
          tokens: { input: 4459, output: 4, reasoning: 50, cache: { read: 1792, write: 0 } },
        },
      }),
    ),
    [
      {
        type: "usage",
        usage_id: "prt_1",
        input_tokens: 6251,
        cached_input_tokens: 1792,
        output_tokens: 54,
        cost_usd: 0,
        source: "provider_reported",
      },
    ],
  );
});

test("opencode refuses an ungoverned launch and translates JSON events", async () => {
  const launch = await launchFixture({ disallowedNativeTools: [] });
  await assert.rejects(
    () => opencodeAdapter.prepare(launch),
    /non-empty disallowed native tool list/,
  );
  assert.deepEqual(opencodeAdapter.translate(JSON.stringify({ type: "text", text: "answer" })), [
    { type: "text_delta", text: "answer" },
  ]);
  assert.deepEqual(
    opencodeAdapter.translate(
      JSON.stringify({
        type: "tool",
        id: "call-1",
        input: { code: "x" },
      }),
    ),
    [{ type: "tool_input_delta", tool_call_id: "call-1", partial_json: '{"code":"x"}' }],
  );
  assert.equal(opencodeAdapter.translate("not json").length, 0);
});

test("gemini still receives its prompt in argv, since it has no stdin turns", async () => {
  const launch = await launchFixture({ disallowedNativeTools: ["write_file"] });
  await geminiAdapter.prepare(launch);
  const argv = geminiAdapter.buildArgv(launch);
  assert.equal(argv[argv.indexOf("--prompt") + 1], launch.prompt);
});

test("codex writes an MCP tool source and disables its own nested sandbox", async () => {
  const launch = await launchFixture({ disallowedNativeTools: [] });
  await codexAdapter.prepare(launch);
  const config = await readFile(codexConfigPath(launch.home), "utf8");

  // MCP is the entry requirement, and it must be reachable.
  assert.match(config, /\[mcp_servers\.executor\]/);
  assert.match(config, /command = "\/usr\/bin\/tsx"/);
  assert.match(config, /HSM_EXECUTOR_URL = "http:\/\/127\.0\.0\.1:3849"/);

  // Seatbelt cannot nest inside the lane's profile, so Codex must add none.
  assert.match(config, /sandbox_mode = "danger-full-access"/);

  // Codex has no tool-level disable, and the lane does not require one — the
  // read-only clone is what stops native writes.
  assert.deepEqual(codexAdapter.buildArgv(launch), [
    "exec",
    "--json",
    "--model",
    "test/model",
    launch.prompt,
  ]);
});

test("codex config escapes TOML strings rather than producing invalid syntax", async () => {
  const launch = await launchFixture({
    mcpServer: {
      command: '/opt/with "quote"/tsx',
      args: ["/opt/a\\b/mcp.ts"],
      env: { HSM_EXECUTOR_URL: "http://x", HSM_EXECUTOR_RUN_TOKEN: 'a"b' },
    },
  });
  await codexAdapter.prepare(launch);
  const config = await readFile(codexConfigPath(launch.home), "utf8");

  assert.ok(config.includes('command = "/opt/with \\"quote\\"/tsx"'));
  assert.ok(config.includes('"/opt/a\\\\b/mcp.ts"'));
  assert.ok(config.includes('HSM_EXECUTOR_RUN_TOKEN = "a\\"b"'));
});

test("non-JSON and non-assistant CLI output produces no frames", () => {
  assert.deepEqual(claudeCodeAdapter.translate("not json at all"), []);
  assert.deepEqual(claudeCodeAdapter.translate(JSON.stringify({ type: "system" })), []);
});
