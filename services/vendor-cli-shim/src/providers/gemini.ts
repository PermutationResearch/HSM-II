/**
 * Gemini CLI provider adapter.
 *
 * Gemini differs from Claude Code in one structural way: **it has no flag to
 * point at a settings file**. Both the MCP server registration (`mcpServers`)
 * and the tool deny list (`excludeTools`) live in `settings.json`, which the
 * CLI reads from the user's home directory.
 *
 * That is safe here only because the host gives each vendor run a disposable
 * `HOME` inside its copy-on-write clone. We write `$HOME/.gemini/settings.json`
 * into that per-run home, so the settings are scoped to this run and thrown
 * away with the clone — we never touch the operator's real Gemini config.
 *
 * `excludeTools` is documented as a blocklist, and the vendor's own docs note
 * blocklisting is weaker than allowlisting. It is sufficient here because it is
 * not the only control: the lane's Seatbelt profile confines reads to the
 * workspace and writes to the clone, and the executor governs what the MCP
 * tools can actually do.
 */

import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import type { ProviderAdapter, ProviderLaunch, WorkerFrame } from '../types.js';

function selectedModel(launch: ProviderLaunch): string {
  const rawModel = launch.hostModelBinding?.effective_model;
  if (typeof rawModel !== 'string' || !rawModel.trim()) {
    throw new Error('host model binding model is required');
  }
  const model = rawModel.trim();
  if (model.startsWith('-') || /[\0\r\n]/u.test(model)) {
    throw new Error('host model binding contains an invalid model identifier');
  }
  return model;
}

export function settingsPath(home: string): string {
  return join(home, '.gemini', 'settings.json');
}

/** Fields a Gemini JSON result may carry the assistant text under. */
const TEXT_FIELDS = ['response', 'content', 'text', 'output'] as const;

export const geminiAdapter: ProviderAdapter = {
  name: 'gemini',

  // `--prompt` is one-shot: the CLI has stopped reading input by the time any
  // guidance could arrive. Must stay in step with
  // `VendorProvider::supports_steer` on the host, which refuses steer for this
  // provider rather than reporting a delivery that would be discarded.
  promptOnStdin: false,

  encodeUserTurn(): null {
    return null;
  },

  async prepare(launch: ProviderLaunch): Promise<void> {
    if (launch.disallowedNativeTools.length === 0) {
      // Gemini's deny mechanism is config-only. Writing a settings file with an
      // empty excludeTools would leave every native mutator live while the run
      // still looked governed.
      throw new Error('gemini requires a non-empty disallowed native tool list');
    }
    const path = settingsPath(launch.home);
    await mkdir(join(launch.home, '.gemini'), { recursive: true });
    await writeFile(
      path,
      JSON.stringify(
        {
          mcpServers: {
            [launch.mcpServerName]: {
              command: launch.mcpServer.command,
              args: launch.mcpServer.args,
              env: launch.mcpServer.env,
            },
          },
          excludeTools: launch.disallowedNativeTools,
        },
        null,
        2,
      ),
      'utf8',
    );
  },

  buildArgv(launch: ProviderLaunch): string[] {
    const model = selectedModel(launch);
    return [
      '--model',
      model,
      '--prompt',
      launch.prompt,
      '--output-format',
      'json',
      // Bypasses the interactive confirmation dialog for the governed tools.
      // Not an authorization: the host's run authority is what actually scopes
      // them, and anything outside that set is refused at the bridge.
      '--allowed-tools',
      launch.allowedTools.join(','),
    ];
  },

  /**
   * Gemini's `--output-format json` emits a result document rather than the
   * per-block event stream Claude Code produces, so observability here is
   * coarser: assistant text only, no thinking or tool-input deltas. That costs
   * nothing in governance — tool traffic is carried by MCP, not by this stream.
   */
  translate(line: string): WorkerFrame[] {
    let parsed: unknown;
    try {
      parsed = JSON.parse(line);
    } catch {
      return [];
    }
    if (typeof parsed === 'string') {
      return parsed.length > 0 ? [{ type: 'text_delta', text: parsed }] : [];
    }
    if (typeof parsed !== 'object' || parsed === null) return [];

    const record = parsed as Record<string, unknown>;
    const observedModel = ['model', 'model_id', 'modelId']
      .map((field) => record[field])
      .find((value): value is string => typeof value === 'string' && value.trim().length > 0);
    const frames: WorkerFrame[] = observedModel
      ? [{ type: 'model_observed', model: observedModel.trim() }]
      : [];
    for (const field of TEXT_FIELDS) {
      const value = record[field];
      if (typeof value === 'string' && value.length > 0) {
        frames.push({ type: 'text_delta', text: value });
        return frames;
      }
    }
    // An unrecognized document shape is surfaced rather than dropped — losing
    // the model's answer silently would be worse than an ugly one.
    frames.push({ type: 'text_delta', text: line });
    return frames;
  },
};
