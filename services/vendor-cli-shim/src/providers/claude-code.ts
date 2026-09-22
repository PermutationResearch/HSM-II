/**
 * Claude Code provider adapter.
 *
 * The flag surface here is the one `services/claude-harness/src/runner.ts`
 * already drives in production: `--mcp-config` for the tool source,
 * `--allowedTools` to scope it, `--disallowedTools` to refuse the builtin file
 * mutators, and `--output-format stream-json` for a parseable event stream.
 *
 * Note what `translate` does NOT do: it never emits `tool_request`. Claude's
 * `tool_use` blocks are *observational* — the actual call goes over MCP to the
 * executor, which is where governance lives. The shim is not in the tool path.
 */

import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import type { ProviderAdapter, ProviderLaunch, WorkerFrame } from '../types.js';
import { claudeInputTokens, providerUsage } from './usage.js';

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

/** Claude Code surfaces MCP tools as `mcp__<server>__<tool>`. */
export function mcpToolName(tool: string, server: string): string {
  return `mcp__${server}__${tool}`;
}

function mcpConfigPath(launch: ProviderLaunch): string {
  return join(launch.configDir, 'mcp-config.json');
}

interface TextBlock {
  type: 'text';
  text: string;
}
interface ThinkingBlock {
  type: 'thinking';
  thinking: string;
}
interface ToolUseBlock {
  type: 'tool_use';
  id: string;
  name: string;
  input: Record<string, unknown>;
}
type ContentBlock = TextBlock | ThinkingBlock | ToolUseBlock;

interface AssistantLine {
  type: 'assistant';
  message: { role: 'assistant'; content: ContentBlock[] };
}

interface SystemInitLine {
  type: 'system';
  subtype?: string;
  model?: string;
}

export const claudeCodeAdapter: ProviderAdapter = {
  name: 'claude_code',

  // `--input-format stream-json` keeps stdin open for further user turns, which
  // is what makes this provider steerable. The one-shot `-p <prompt>` form
  // stops reading input immediately and cannot be redirected mid-run.
  promptOnStdin: true,

  encodeUserTurn(text: string): string {
    return JSON.stringify({
      type: 'user',
      message: { role: 'user', content: [{ type: 'text', text }] },
    });
  },

  async prepare(launch: ProviderLaunch): Promise<void> {
    await writeFile(
      mcpConfigPath(launch),
      JSON.stringify({
        mcpServers: {
          [launch.mcpServerName]: {
            command: launch.mcpServer.command,
            args: launch.mcpServer.args,
            env: launch.mcpServer.env,
          },
        },
      }),
      'utf8',
    );
  },

  buildArgv(launch: ProviderLaunch): string[] {
    if (launch.disallowedNativeTools.length === 0) {
      // Refusing native mutators is the whole reason MCP-mediated tools are
      // governed. Launching without it would silently allow ungoverned writes.
      throw new Error('claude_code requires a non-empty disallowed native tool list');
    }
    const args = [
      '-p',
      '--output-format',
      'stream-json',
      // Turns stdin into a stream of user turns, so the prompt and every later
      // steer arrive the same way.
      '--input-format',
      'stream-json',
      // Echoes injected turns back on stdout so the transcript the host sees
      // is complete and ordered, rather than showing effects with no cause.
      '--replay-user-messages',
      '--verbose',
      '--mcp-config',
      mcpConfigPath(launch),
      '--allowedTools',
      launch.allowedTools.map((tool) => mcpToolName(tool, launch.mcpServerName)).join(','),
      '--disallowedTools',
      launch.disallowedNativeTools.join(','),
    ];
    const model = selectedModel(launch);
    if (model) args.push('--model', model);
    args.push('-');
    return args;
  },

  translate(line: string): WorkerFrame[] {
    let parsed: unknown;
    try {
      parsed = JSON.parse(line);
    } catch {
      // Non-JSON chatter on stdout is not a protocol event.
      return [];
    }
    if (typeof parsed !== 'object' || parsed === null) return [];
    const record = parsed as { type?: unknown };
    if (record.type === 'result') {
      const result = parsed as { uuid?: unknown; usage?: Record<string, unknown>; total_cost_usd?: unknown };
      if (!result.usage) return []; // Absence is unknown, never a zero-cost observation.
      if (typeof result.uuid !== 'string') throw new Error('provider usage result identity is missing');
      return [providerUsage(result.uuid, claudeInputTokens(result.usage), result.usage.output_tokens,
        result.usage.cache_read_input_tokens, result.total_cost_usd)];
    }
    if (record.type === 'system') {
      const system = parsed as SystemInitLine;
      const model = typeof system.model === 'string' ? system.model.trim() : '';
      return system.subtype === 'init' && model
        ? [{ type: 'model_observed', model }]
        : [];
    }
    if (record.type !== 'assistant') return [];

    const content = (parsed as AssistantLine).message?.content;
    if (!Array.isArray(content)) return [];

    const frames: WorkerFrame[] = [];
    for (const block of content) {
      switch (block.type) {
        case 'text':
          if (block.text.length > 0) frames.push({ type: 'text_delta', text: block.text });
          break;
        case 'thinking':
          if (block.thinking.length > 0) {
            frames.push({ type: 'thinking_delta', text: block.thinking });
          }
          break;
        case 'tool_use':
          // Observational only — see the module note.
          frames.push({
            type: 'tool_input_delta',
            tool_call_id: block.id,
            partial_json: JSON.stringify(block.input ?? {}),
          });
          break;
        default:
          break;
      }
    }
    return frames;
  },
};
