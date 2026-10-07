/**
 * OpenAI Codex CLI provider adapter.
 *
 * Codex is the provider that forced the lane's containment model to be honest.
 * It exposes **no tool-level disable** for its native shell and `apply_patch`
 * tools, so asking it not to write is not an option. It runs here anyway
 * because the lane does not depend on that: the clone is read-only to the CLI
 * at the OS level, so a native write fails with `EPERM` and every mutation has
 * to travel the governed path through the out-of-process executor.
 *
 * ## Why its own sandbox is switched off
 *
 * Codex sandboxes itself with Seatbelt on macOS, and Seatbelt cannot nest — a
 * nested attempt fails to launch inside the lane's profile. Its config
 * therefore selects `danger-full-access`, which sounds alarming and is not:
 * that setting only means "Codex applies no boundary of its own", and the
 * boundary that matters is the lane's profile, which is strictly tighter than
 * anything Codex would have applied to itself.
 *
 * Like Gemini, Codex has no flag pointing at a config file, so its
 * `config.toml` is written into the run's disposable HOME.
 */

import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import type { ProviderAdapter, ProviderLaunch, WorkerFrame } from '../types.js';
import { providerUsage } from './usage.js';

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function selectedModel(launch: ProviderLaunch): string | undefined {
  const rawModel = launch.hostModelBinding?.effective_model;
  if (typeof rawModel !== 'string' || !rawModel.trim()) {
    throw new Error('host model binding model is required');
  }
  const model = rawModel.trim();
  if (model.length > 256 || model.startsWith('-') || /[\0\r\n]/u.test(model)) {
    throw new Error('host model binding contains an invalid model identifier');
  }
  return model;
}

export function configPath(home: string): string {
  return join(home, '.codex', 'config.toml');
}

/** TOML basic-string escaping — backslash and quote only, per the spec. */
function tomlString(value: string): string {
  return `"${value.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
}

export const codexAdapter: ProviderAdapter = {
  name: 'codex',

  // `codex exec` is one-shot; no streaming-input mode is documented, so this
  // provider cannot be steered. Must agree with
  // `VendorProvider::supports_steer` on the host.
  promptOnStdin: false,

  encodeUserTurn(): null {
    return null;
  },

  async prepare(launch: ProviderLaunch): Promise<void> {
    const { command, args, env } = launch.mcpServer;
    const envLines = Object.entries(env)
      .map(([key, value]) => `${key} = ${tomlString(value)}`)
      .join('\n');

    // Top-level keys must precede tables in TOML.
    const config = [
      '# Generated per-run by the HSM vendor_cli lane. Do not edit.',
      '#',
      '# danger-full-access means "Codex adds no sandbox of its own". The lane',
      '# already runs this process under a deny-by-default Seatbelt profile in',
      '# which the workspace clone is read-only, and Seatbelt cannot nest.',
      'sandbox_mode = "danger-full-access"',
      '',
      `[mcp_servers.${launch.mcpServerName}]`,
      `command = ${tomlString(command)}`,
      `args = [${args.map(tomlString).join(', ')}]`,
      '',
      `[mcp_servers.${launch.mcpServerName}.env]`,
      envLines,
      '',
    ].join('\n');

    await mkdir(join(launch.home, '.codex'), { recursive: true });
    await writeFile(configPath(launch.home), config, 'utf8');
  },

  buildArgv(launch: ProviderLaunch): string[] {
    // `exec` is the non-interactive subcommand. The prompt is positional.
    const args = ['exec', '--json'];
    const model = selectedModel(launch);
    if (model) args.push('--model', model);
    args.push(launch.prompt);
    return args;
  },

  /** Native JSON events are observations; tool execution still travels over MCP. */
  translate(line: string): WorkerFrame[] {
    let parsed: unknown;
    try { parsed = JSON.parse(line); } catch { return []; }
    if (!isRecord(parsed)) return [];
    if (parsed['type'] === 'turn.completed') {
      const usage = isRecord(parsed['usage']) ? parsed['usage'] : {};
      return [providerUsage('codex-exec-turn', usage['input_tokens'], usage['output_tokens'],
        usage['cached_input_tokens'], null)];
    }
    if (parsed['type'] !== 'item.completed' || !isRecord(parsed['item'])) return [];
    const item = parsed['item'];
    const text = item['text'];
    if (typeof text !== 'string') return [];
    if (item['type'] === 'agent_message') return [{ type: 'text_delta', text }];
    if (item['type'] === 'reasoning') return [{ type: 'thinking_delta', text }];
    return [];
  },
};
