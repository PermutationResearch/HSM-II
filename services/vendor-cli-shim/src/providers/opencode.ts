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

export function configPath(home: string): string {
  return join(home, '.config', 'opencode', 'opencode.json');
}

function assistantFrames(value: unknown): WorkerFrame[] {
  if (!value || typeof value !== 'object') return [];
  const record = value as Record<string, unknown>;
  const frames: WorkerFrame[] = [];
  const part = record.part && typeof record.part === 'object'
    ? record.part as Record<string, unknown>
    : record;
  const type = String(part.type ?? record.type ?? '');
  const text = typeof part.text === 'string'
    ? part.text
    : typeof record.text === 'string'
      ? record.text
      : null;
  const observedModel = [part.model, part.modelID, part.model_id, record.model, record.modelID, record.model_id]
    .find((value): value is string => typeof value === 'string' && value.trim().length > 0);
  if (observedModel) frames.push({ type: 'model_observed', model: observedModel.trim() });
  if (text && ['text', 'assistant', 'message.updated', 'message.part.updated'].includes(type)) {
    frames.push({ type: 'text_delta', text });
  }
  const thinking = typeof part.thinking === 'string'
    ? part.thinking
    : type === 'reasoning' && typeof part.text === 'string'
      ? part.text
      : null;
  if (thinking) frames.push({ type: 'thinking_delta', text: thinking });
  if (type === 'tool' || type === 'tool_use') {
    const toolCallId = String(part.callID ?? part.call_id ?? part.id ?? 'opencode-tool');
    const input = part.input ?? (part.state as Record<string, unknown> | undefined)?.input;
    if (input !== undefined) {
      frames.push({ type: 'tool_input_delta', tool_call_id: toolCallId, partial_json: JSON.stringify(input) });
    }
  }
  return frames;
}

export const opencodeAdapter: ProviderAdapter = {
  name: 'opencode',
  promptOnStdin: false,

  async prepare(launch: ProviderLaunch): Promise<void> {
    if (launch.disallowedNativeTools.length === 0) {
      throw new Error('OpenCode requires a non-empty disallowed native tool list');
    }
    const path = configPath(launch.home);
    await mkdir(join(launch.home, '.config', 'opencode'), { recursive: true });
    const denied = Object.fromEntries(launch.disallowedNativeTools.map((tool) => [tool, 'deny']));
    await writeFile(path, `${JSON.stringify({
      $schema: 'https://opencode.ai/config.json',
      mcp: {
        [launch.mcpServerName]: {
          type: 'local',
          command: [launch.mcpServer.command, ...launch.mcpServer.args],
          environment: launch.mcpServer.env,
          enabled: true,
        },
      },
      permission: denied,
    }, null, 2)}\n`, { mode: 0o600 });
  },

  buildArgv(launch: ProviderLaunch): string[] {
    return ['run', launch.prompt, '--format', 'json', '--model', selectedModel(launch)];
  },

  encodeUserTurn(): null {
    return null;
  },

  translate(line: string): WorkerFrame[] {
    try { return assistantFrames(JSON.parse(line)); }
    catch { return []; }
  },
};
