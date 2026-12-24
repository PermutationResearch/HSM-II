/**
 * Vendor coding-CLI shim entry point.
 *
 * The host (`src/company_os/coding_worker_runtime.rs`) spawns this process as
 * the allowlisted executable of the `vendor_cli` containment tier. The shim
 * makes a vendor CLI look, to the host, like a governed worker:
 *
 *   1. read the run manifest from stdin, answer the handshake
 *   2. point the CLI at the Company OS **executor MCP server** as its ONLY
 *      tool source, with its native file mutators refused
 *   3. spawn the CLI, translating its native stream into `WorkerFrame`s
 *   4. emit exactly one `terminal`
 *
 * ## Where governance lives
 *
 * Tool calls go straight from the CLI to the executor's MCP server — the same
 * governed registry the retired Claude harness drove in production. The
 * shim is NOT in the tool path and deliberately owns no capability of its own:
 * it translates a stream and nothing else.
 *
 * Containment comes from three independent things, none of which rely on the
 * CLI cooperating: the executor governs what tools can do, the lane's Seatbelt
 * profile confines reads to the workspace and writes to the run's clone, and
 * the native-mutator deny list keeps file edits on the governed path.
 */

import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import { diagnostic, FrameWriter, readBoundedLines } from "./frames.js";
import { claudeCodeAdapter } from "./providers/claude-code.js";
import { codexAdapter } from "./providers/codex.js";
import { geminiAdapter } from "./providers/gemini.js";
import {
  FREE_MODEL,
  opencodeAdapter,
  requireFreeModel,
  verifyFreeSession,
} from "./providers/opencode.js";
import type {
  EditFormatSelection,
  HostModelBinding,
  McpServerSpec,
  ProviderAdapter,
  ProviderLaunch,
  RunManifest,
  SequencedFrame,
  TerminalOutcome,
} from "./types.js";

export function buildModelFacingPrompt(
  prompt: string,
  selection: EditFormatSelection,
  binding: HostModelBinding,
): string {
  if (selection.schema !== "hsm.company_os.edit_format_selection.v1") {
    throw new Error("edit format selection schema is unsupported");
  }
  if (selection.selector_version !== "model-family-v1") {
    throw new Error("edit format selector version is unsupported");
  }
  if (selection.publication_backend !== "governed_hashline") {
    throw new Error("edit format publication backend must be governed_hashline");
  }
  if (!["apply_patch", "str_replace", "hashline_anchored"].includes(selection.format)) {
    throw new Error("edit format selection is unsupported");
  }
  const digest = /^sha256:[0-9a-f]{64}$/u;
  if (!digest.test(selection.binding_digest) || !digest.test(selection.selection_digest)) {
    throw new Error("edit format selection digests are invalid");
  }
  const canonicalBinding: Record<string, unknown> = {
    schema: binding.schema,
    provider: binding.provider,
    model: binding.model,
    source: binding.source,
    attestation: binding.attestation,
    fallback_policy: binding.fallback_policy,
  };
  if (binding.fallback_reason != null) canonicalBinding.fallback_reason = binding.fallback_reason;
  if (binding.requested_model != null) canonicalBinding.requested_model = binding.requested_model;
  canonicalBinding.effective_model = binding.effective_model;
  const bindingDigest = `sha256:${createHash("sha256")
    .update(JSON.stringify(canonicalBinding))
    .digest("hex")}`;
  if (selection.binding_digest !== bindingDigest) {
    throw new Error("edit format selection binding digest contradicts host model binding");
  }

  const leaf = binding.effective_model.trim().toLowerCase().split("/").at(-1) ?? "";
  const expectedFormat = leaf.includes("claude")
    ? "str_replace"
    : leaf.includes("codex") || leaf.startsWith("gpt-") || /^(?:o1|o3|o4)(?:-|$)/u.test(leaf)
      ? "apply_patch"
      : "hashline_anchored";
  if (selection.format !== expectedFormat) {
    throw new Error("edit format selection format contradicts bound model family");
  }
  const selectionDigest = `sha256:${createHash("sha256")
    .update(
      JSON.stringify({
        schema: selection.schema,
        selector_version: selection.selector_version,
        format: selection.format,
        requested_format: selection.requested_format ?? null,
        publication_backend: selection.publication_backend,
        reason: selection.reason,
        binding_digest: selection.binding_digest,
      }),
    )
    .digest("hex")}`;
  if (selection.selection_digest !== selectionDigest) {
    throw new Error("edit format selection digest contradicts selection receipt");
  }

  const modelFacingSyntax = {
    apply_patch:
      "Plan the change as patch-style hunks, then translate each hunk into an exact old_string/new_string replacement.",
    str_replace:
      "Plan the change as exact old_string/new_string replacements, checking that each old_string uniquely matches the latest governed read.",
    hashline_anchored:
      "Plan the change using line-anchored context from the latest governed read, then translate each edit into an exact old_string/new_string replacement.",
  }[selection.format];

  return [
    "[Company OS model-specific edit contract]",
    `selected edit format: ${selection.format}`,
    `selector: ${selection.selector_version}; publication backend: ${selection.publication_backend}`,
    modelFacingSyntax,
    "The admitted tool wire format is an exact old_string/new_string replacement plus expected_file_digest from the latest governed read.",
    "The selected format is a model preference receipt; this endpoint does not accept patch syntax.",
    "Never use a native filesystem mutator, native apply_patch, or shell redirection.",
    'Publish only through executor code calling tools.call("edit", { path, old_string, new_string, expected_file_digest }).',
    "The host will acquire the lease, synthesize Hashline anchors, revalidate digest/generation/fence, and receipt the publication.",
    "[/Company OS model-specific edit contract]",
    "",
    prompt,
  ].join("\n");
}

export function validateHostModelBinding(binding: HostModelBinding, providerName: string): void {
  const token = (name: string, value: unknown): string => {
    if (typeof value !== "string") {
      throw new Error(`host model binding ${name} is required`);
    }
    const trimmed = value.trim();
    if (!trimmed || trimmed.length > 256 || /\s/u.test(trimmed) || /[\0\r\n]/u.test(trimmed)) {
      throw new Error(`host model binding ${name} is invalid`);
    }
    return trimmed;
  };
  if (binding.schema !== "hsm.company_os.host_model_binding.v1") {
    throw new Error("host model binding schema is unsupported");
  }
  token("provider", binding.provider);
  token("model", binding.model);
  token("effective_model", binding.effective_model);
  token("source", binding.source);
  token("fallback_policy", binding.fallback_policy);
  token("attestation authority", binding.attestation?.authority);
  token("attestation reference", binding.attestation?.reference);
  if (binding.requested_model != null) token("requested_model", binding.requested_model);
  // A fallback reason is bounded explanatory text, not a model/provider token;
  // spaces are valid here and must agree with the Rust and Claude harness
  // validators so an unattended Company-adopted fallback can cross the shim.
  if (binding.fallback_reason != null) {
    const reason = binding.fallback_reason.trim();
    if (!reason || reason.length > 512 || /[\u0000-\u001f\u007f-\u009f]/u.test(reason)) {
      throw new Error("host model binding fallback_reason is invalid");
    }
  }
  if (
    !["codex_host", "claude_host", "zeron_selected", "company_adopted_fallback"].includes(
      binding.source,
    )
  ) {
    throw new Error("host model binding source is unsupported");
  }
  if (!["deny", "company_adopted"].includes(binding.fallback_policy)) {
    throw new Error("host model binding fallback policy is unsupported");
  }
  if (
    binding.source === "codex_host" &&
    (binding.provider !== "codex" || binding.attestation.authority !== "codex")
  ) {
    throw new Error("codex host model binding authority contradicts provider");
  }
  if (
    binding.source === "claude_host" &&
    (binding.provider !== "claude" || binding.attestation.authority !== "claude")
  ) {
    throw new Error("claude host model binding authority contradicts provider");
  }
  if (binding.source === "zeron_selected" && binding.attestation.authority !== "zeron") {
    throw new Error("zeron model binding authority contradicts source");
  }
  if (
    binding.source === "company_adopted_fallback" &&
    (binding.fallback_policy !== "company_adopted" || !binding.fallback_reason?.trim())
  ) {
    throw new Error("company fallback model binding is incomplete");
  }
  const expectedAuthority = (
    {
      codex_host: "codex",
      claude_host: "claude",
      zeron_selected: "zeron",
      company_adopted_fallback: "company_os",
    } as Record<string, string>
  )[binding.source];
  if (binding.attestation.authority !== expectedAuthority) {
    throw new Error("host model binding attestation authority contradicts source");
  }
  if (
    binding.model !== binding.effective_model &&
    (binding.source !== "company_adopted_fallback" || binding.requested_model !== binding.model)
  ) {
    throw new Error(
      "host model binding model/effective_model contradict without an explicit fallback request",
    );
  }
  if (binding.requested_model != null && binding.requested_model !== binding.model) {
    throw new Error("host model binding requested_model contradicts model");
  }
  if (binding.source !== "company_adopted_fallback" && binding.fallback_policy !== "deny") {
    throw new Error("host-selected model binding must deny fallback");
  }
  const expectedProvider = providerName === "claude_code" ? "claude" : providerName;
  // Zeron's picker selects the inference provider (for example
  // `openrouter`/`ollama`) while the manifest's adapter name identifies the
  // executable wrapper (`opencode`, `gemini`, …).  Keep that distinction
  // explicit instead of forcing Zeron to relabel its selected provider as an
  // adapter.
  const zeronProvider = new Set([
    "anthropic",
    "google",
    "gemini",
    "ollama",
    "openai",
    "openrouter",
    "claude",
    "claude-code",
    "codex",
    "pi",
    "omp",
    "subs",
    "subscription",
    "local",
  ]);
  if (
    binding.provider !== expectedProvider &&
    !(binding.source === "zeron_selected" && zeronProvider.has(binding.provider))
  ) {
    throw new Error(
      `host model provider ${binding.provider} contradicts vendor provider ${expectedProvider}`,
    );
  }
}

/** MCP server name the CLI registers the executor under. */
export const MCP_SERVER_NAME = "executor";

/**
 * The executor's MCP tool surface.
 *
 * Mirrors `EXECUTOR_MODE_ALLOWED_TOOLS` in
 * the retired Claude harness runner. The CLI calls `execute` with code
 * that calls into the tool registry; the run's granted capabilities are
 * enforced there, not by this list.
 */
export const EXECUTOR_TOOLS = ["execute"] as const;

export function vendorCliEnvironment(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return Object.fromEntries(
    Object.entries(env).filter(
      ([name]) =>
        name !== "HSM_EXECUTOR_RUN_TOKEN" &&
        name !== "HSM_EXECUTOR_CONTROL_TOKEN" &&
        name !== "HSM_EXECUTOR_SOURCE_ADMIN_TOKEN",
    ),
  );
}

/**
 * Providers this build can drive.
 *
 * Mirrors `VendorProvider::is_enabled` on the host: a provider appears here
 * once its CLI is verified to accept our MCP server as a tool source. The host
 * refuses unlisted providers before spawning us; this map is the second half of
 * the same fail-closed rule.
 *
 * Refusing native mutators is NOT the entry requirement — the lane's sandbox
 * makes the clone read-only, so a CLI that cannot be asked to stop writing
 * simply gets `EPERM` instead.
 */
const ADAPTERS: Record<string, ProviderAdapter> = {
  claude_code: claudeCodeAdapter,
  codex: codexAdapter,
  gemini: geminiAdapter,
  opencode: opencodeAdapter,
};

/**
 * The executor's MCP server, from host-injected env.
 *
 * Paths come from the host rather than being resolved here: the host is what
 * decides the sandbox profile, so it is the only thing that knows which
 * executable and script the CLI is actually permitted to launch and read.
 */
function executorMcpServer(): McpServerSpec {
  const required = (name: string): string => {
    const value = process.env[name]?.trim();
    if (!value) throw new Error(`${name} is required for the vendor CLI tool path`);
    return value;
  };
  return {
    command: required("HSM_EXECUTOR_MCP_COMMAND"),
    args: [required("HSM_EXECUTOR_MCP_SCRIPT")],
    env: {
      HSM_EXECUTOR_URL: required("HSM_EXECUTOR_URL"),
      HSM_EXECUTOR_RUN_TOKEN: required("HSM_EXECUTOR_RUN_TOKEN"),
    },
  };
}

async function main(): Promise<number> {
  // ── 1. Manifest + handshake ──────────────────────────────────────────────
  // ONE generator over stdin for the whole run. A second reader would race this
  // one and lose whatever it had already buffered mid-line.
  const hostLines = readBoundedLines(process.stdin);
  const first = await hostLines.next();
  if (first.done) {
    diagnostic("shim: stdin closed before a manifest arrived");
    return 2;
  }
  const manifest = JSON.parse(first.value) as RunManifest;
  const provider = manifest.provider;
  if (!provider) {
    diagnostic("shim: manifest carries no provider block");
    return 2;
  }
  const adapter = ADAPTERS[provider.name];
  if (!adapter) {
    diagnostic(`shim: provider ${provider.name} has no verified adapter in this build`);
    return 2;
  }
  if (!provider.binary) {
    diagnostic(`shim: provider ${provider.name} names no binary`);
    return 2;
  }
  if (!manifest.host_model_binding) {
    diagnostic("shim: manifest carries no authenticated host model binding");
    return 2;
  }
  try {
    validateHostModelBinding(manifest.host_model_binding, provider.name);
  } catch (error) {
    diagnostic(`shim: host model binding refused: ${error}`);
    return 2;
  }
  if (!manifest.edit_format_selection) {
    diagnostic("shim: manifest carries no model-specific edit format selection");
    return 2;
  }
  let modelFacingPrompt: string;
  try {
    modelFacingPrompt = buildModelFacingPrompt(
      manifest.prompt,
      manifest.edit_format_selection,
      manifest.host_model_binding,
    );
  } catch (error) {
    diagnostic(`shim: edit format selection refused: ${error}`);
    return 2;
  }
  process.stdout.write(`${JSON.stringify({ type: "handshake", run_token: manifest.run_token })}\n`);

  const writer = new FrameWriter(manifest.identity);
  writer.emit({ type: "hello", protocol_major: 1, capabilities: manifest.capabilities });
  writer.emit({ type: "run_start" });

  // ── 2. Configure and launch ──────────────────────────────────────────────
  const launch: ProviderLaunch = {
    binary: provider.binary,
    prompt: modelFacingPrompt,
    ...(manifest.host_model_binding ? { hostModelBinding: manifest.host_model_binding } : {}),
    // The host sets HOME to a disposable scratch directory. Providers
    // whose config lives in the home directory write there, so their settings
    // are per-run and discarded with the clone.
    home: process.env["HOME"] ?? provider.clone_root,
    configDir: await mkdtemp(join(tmpdir(), "hsm-vendor-shim-")),
    mcpServerName: MCP_SERVER_NAME,
    mcpServer: executorMcpServer(),
    disallowedNativeTools: provider.disallowed_native_tools,
    allowedTools: [...EXECUTOR_TOOLS],
  };

  let argv: string[];
  const freeOpenCode =
    adapter === opencodeAdapter && manifest.host_model_binding.effective_model === FREE_MODEL;
  const env = vendorCliEnvironment(process.env);
  try {
    if (freeOpenCode) {
      delete env.OPENROUTER_API_KEY;
      delete env.OPENCODE_API_KEY;
      await requireFreeModel(launch, env);
    }
    await adapter.prepare(launch);
    argv = adapter.buildArgv(launch);
  } catch (error) {
    // An adapter refusing to launch is a governance decision, not a crash:
    // report it and terminate rather than starting the CLI ungoverned.
    diagnostic(`shim: provider ${provider.name} refused to launch: ${error}`);
    writer.emit({ type: "terminal", outcome: "failed", detail: String(error) });
    return 1;
  }

  const child = spawn(provider.binary, argv, {
    // v2 discovers project configuration from cwd. Keep its CLI and MCP
    // settings in the host-owned home, with workspace access via execute.
    cwd: adapter === opencodeAdapter ? launch.home : provider.clone_root,
    env,
    // stdin stays open only for CLIs that read turns from it; that is the same
    // capability that makes a provider steerable.
    stdio: [adapter.promptOnStdin ? "pipe" : "ignore", "pipe", "pipe"],
  });
  let streamFailure: string | null = null;
  // v2 reports refusals as structured stdout events. Discard the free
  // worker's raw provider diagnostics instead of copying them to the ledger.
  if (freeOpenCode) child.stderr?.resume();
  else
    child.stderr?.on("data", (chunk: Buffer) =>
      diagnostic(`vendor-cli: ${chunk.toString("utf8")}`),
    );

  // The prompt is the first user turn for streaming-input CLIs.
  if (adapter.promptOnStdin && child.stdin) {
    const opening = adapter.encodeUserTurn(modelFacingPrompt);
    if (opening) child.stdin.write(`${opening}\n`);
  }

  // ── Operator steer ───────────────────────────────────────────────────────
  // The host writes `steer` frames onto our stdin; each becomes another user
  // turn for the CLI. The host has already refused steer for providers that
  // cannot take one, so reaching here with no encoding is a contract breach
  // worth reporting rather than swallowing.
  const hostReader = (async () => {
    for await (const line of hostLines) {
      let frame: SequencedFrame;
      try {
        frame = JSON.parse(line) as SequencedFrame;
      } catch (error) {
        diagnostic(`shim: dropped unparseable host frame: ${error}`);
        continue;
      }
      if (frame.frame.type !== "steer") continue;
      const turn = adapter.encodeUserTurn(frame.frame.text);
      if (!turn || !child.stdin?.writable) {
        diagnostic(`shim: ${provider.name} cannot accept a steer; guidance not delivered`);
        continue;
      }
      child.stdin.write(`${turn}\n`);
    }
  })();

  // ── 3. Translate the stream ──────────────────────────────────────────────
  let session: unknown;
  const streamPump = (async () => {
    if (!child.stdout) return;
    for await (const line of readBoundedLines(child.stdout)) {
      for (const frame of adapter.translate(line)) {
        if (freeOpenCode && frame.type === "text_delta" && frame.text.trim()) {
          session = JSON.parse(line).sessionID;
        }
        writer.emit(frame);
      }
    }
  })().catch((error: unknown) => {
    streamFailure = `vendor stream evidence failed: ${String(error)}`;
    diagnostic(`shim: ${streamFailure}`);
    child.kill("SIGTERM");
  });

  const exitCode = await new Promise<number>((resolveExit) => {
    child.once("error", (error) => {
      diagnostic(`shim: vendor CLI failed to start: ${error}`);
      resolveExit(-1);
    });
    child.once("close", (code) => resolveExit(code ?? -1));
  });
  await streamPump;
  if (freeOpenCode && !streamFailure && exitCode === 0) {
    try {
      writer.emit(await verifyFreeSession(launch, env, session));
    } catch {
      streamFailure = "OpenCode free session verification failed";
    }
  }

  // ── 4. Exactly one terminal ──────────────────────────────────────────────
  const outcome: TerminalOutcome =
    exitCode === 0 && streamFailure === null ? "succeeded" : "failed";
  writer.emit({
    type: "terminal",
    outcome,
    detail:
      outcome === "succeeded" ? null : (streamFailure ?? `vendor CLI exited with ${exitCode}`),
  });
  // The host closes our stdin at teardown; do not let a pending read hold exit.
  void hostReader.catch((error) => diagnostic(`shim: host reader failed: ${error}`));
  return outcome === "succeeded" ? 0 : 1;
}

// Keep the validator importable by deterministic unit tests and other local
// harnesses without accidentally consuming their stdin. The compiled shim
// still executes exactly when launched as its entrypoint.
if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  main()
    .then((code) => process.exit(code))
    .catch((error) => {
      diagnostic(`shim: fatal: ${error}`);
      process.exit(1);
    });
}
