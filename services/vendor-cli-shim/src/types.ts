/**
 * Wire types for the Company OS typed worker protocol.
 *
 * These mirror `crates/hsm-api-contract/src/worker_events.rs` exactly. The Rust
 * side uses serde's internally-tagged representation, so every frame is
 * `{"type": "<snake_case>", ...fields}`.
 *
 * Keep this file in lockstep with the Rust enum. A frame the host cannot
 * deserialize is a stream error, not a warning.
 */

export interface FrameIdentity {
  company_id: string;
  task_id: string | null;
  run_id: string;
  attempt_id: string;
}

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue =
  | JsonPrimitive
  | readonly JsonValue[]
  | { readonly [key: string]: JsonValue };

/** Immutable host-selected model identity; JSON-safe by construction. */
export interface HostModelBinding {
  readonly schema: 'hsm.company_os.host_model_binding.v1';
  readonly effective_model: string;
  readonly model: string;
  readonly provider: string;
  readonly source: 'codex_host' | 'claude_host' | 'zeron_selected' | 'company_adopted_fallback';
  readonly attestation: {
    readonly authority: string;
    readonly reference: string;
  };
  readonly fallback_policy: 'deny' | 'company_adopted';
  readonly fallback_reason?: string;
  readonly requested_model?: string | null;
  readonly metadata?: { readonly [key: string]: JsonValue };
}

export type EditFormat = 'apply_patch' | 'str_replace' | 'hashline_anchored';

/** Host-selected model-facing syntax. Publication remains governed Hashline. */
export interface EditFormatSelection {
  readonly schema: 'hsm.company_os.edit_format_selection.v1';
  readonly selector_version: string;
  readonly format: EditFormat;
  readonly requested_format?: EditFormat | null;
  readonly publication_backend: 'governed_hashline' | string;
  readonly reason: string;
  readonly binding_digest: string;
  readonly selection_digest: string;
}

export type TerminalOutcome = 'succeeded' | 'failed' | 'cancelled' | 'timed_out';

export type WorkerFrame =
  | { type: 'hello'; protocol_major: number; capabilities: string[] }
  | { type: 'run_start' }
  | { type: 'run_accepted' }
  | { type: 'text_delta'; text: string }
  | { type: 'thinking_delta'; text: string }
  /** Provider-owned model identity observed after launch. */
  | { type: 'model_observed'; model: string }
  /** Complete tokens for one turn, deduplicated by usage_id. Cost is cumulative
   * within the CLI attempt; never sum snapshots. Unknown cost stays null. */
  | { type: 'usage'; usage_id: string; input_tokens: number; cached_input_tokens: number | null;
      output_tokens: number; cost_usd: number | null; source: 'provider_reported' }
  | { type: 'tool_input_delta'; tool_call_id: string; partial_json: string }
  | { type: 'tool_request'; tool_call_id: string; tool_name: string; arguments: unknown }
  | { type: 'tool_result'; tool_call_id: string; status: string; output: unknown }
  | { type: 'compaction'; summary_ref: string }
  /** Host → worker: operator guidance injected into an executing run. */
  | { type: 'steer'; text: string }
  | { type: 'cancel' }
  | { type: 'cancelled' }
  | { type: 'heartbeat' }
  | { type: 'ack'; acked_sequence: number }
  | { type: 'terminal'; outcome: TerminalOutcome; detail: string | null };

export interface SequencedFrame {
  identity: FrameIdentity;
  sequence: number;
  frame: WorkerFrame;
}

/** Provider block the host adds to the manifest on the vendor tier. */
export interface ManifestProvider {
  name: string;
  clone_root: string;
  /** Native CLI tools that must be refused so mutations cannot bypass re-entry. */
  disallowed_native_tools: string[];
  /** Vendor binary to launch. `null` for providers that run inside the shim. */
  binary: string | null;
}

/** The single line the host writes to shim stdin before any frame. */
export interface RunManifest {
  protocol_major: number;
  identity: FrameIdentity;
  agent_id: string;
  run_token: string;
  capabilities: string[];
  expires_at_epoch_ms: number;
  prompt: string;
  host_model_binding?: HostModelBinding;
  edit_format_selection?: EditFormatSelection;
  provider?: ManifestProvider;
}

/** Stdio MCP server definition, serialized into whatever shape a CLI expects. */
export interface McpServerSpec {
  command: string;
  args: string[];
  env: Record<string, string>;
}

/** Everything an adapter needs to configure and launch its CLI. */
export interface ProviderLaunch {
  binary: string;
  prompt: string;
  /** Host-selected model affinity copied verbatim from the run manifest. */
  hostModelBinding?: HostModelBinding;
  /** Disposable HOME inside the run's clone. Provider config goes here. */
  home: string;
  /** Scratch directory for generated config files. */
  configDir: string;
  /** Name to register the tool server under. */
  mcpServerName: string;
  /** The Company OS executor's MCP server — the CLI's ONLY tool source. */
  mcpServer: McpServerSpec;
  /** Native tools the CLI must refuse, so mutations cannot bypass re-entry. */
  disallowedNativeTools: string[];
  /**
   * MCP tools the CLI may call — the executor's own surface (`execute`,
   * `resume`), NOT the run's granted capability names.
   *
   * The distinction matters: the CLI calls `execute` with code that calls into
   * the tool registry, and the run authority's capability set is enforced
   * *there*. Listing capability names here would allow nothing, because the
   * executor does not expose tools by those names.
   */
  allowedTools: string[];
}

/**
 * What a provider adapter must implement.
 *
 * An adapter owns exactly three things: writing its CLI's config, building its
 * argv, and translating its native stream into `WorkerFrame`s. Tool execution,
 * sequencing, identity, and the terminal frame belong to the shim, so an
 * adapter cannot accidentally bypass governed re-entry.
 */
export interface ProviderAdapter {
  readonly name: string;

  /**
   * Whether the prompt is delivered as a turn on the CLI's stdin rather than in
   * argv.
   *
   * This is the same capability as live steer: a CLI that reads turns from
   * stdin can be given more of them mid-run, and one launched with the prompt
   * in argv has stopped reading by the time guidance arrives. Must agree with
   * `VendorProvider::supports_steer` on the host, which is what the steer API
   * checks before reporting a delivery.
   */
  readonly promptOnStdin: boolean;

  /**
   * Writes any provider config the CLI reads at startup — an MCP config file,
   * a `settings.json`, whatever the vendor expects. Called before `buildArgv`.
   *
   * MUST refuse (throw) when `disallowedNativeTools` is empty for a CLI whose
   * deny mechanism lives in config rather than argv: launching without it would
   * leave native mutators live while the run still looked governed.
   */
  prepare(launch: ProviderLaunch): Promise<void>;

  /**
   * Argv for the vendor CLI.
   *
   * MUST pass the CLI's tool-deny flag when that is where the deny mechanism
   * lives, and throw rather than launch ungoverned.
   */
  buildArgv(launch: ProviderLaunch): string[];

  /**
   * Encodes one user turn for the CLI's stdin — the initial prompt when
   * `promptOnStdin`, and every subsequent operator steer.
   *
   * Returns `null` when the CLI has no streaming-input mode. The shim then
   * reports the guidance as undeliverable instead of writing bytes the CLI will
   * never read.
   */
  encodeUserTurn(text: string): string | null;

  /**
   * Translates one line of the CLI's stdout into zero or more frames.
   *
   * Returning `[]` is normal — most lines are bookkeeping. Never return a
   * `tool_request` frame (requests come from the MCP bridge; emitting one here
   * would double-execute) and never a `terminal` frame (the shim owns
   * termination so there is exactly one).
   */
  translate(line: string): WorkerFrame[];
}
