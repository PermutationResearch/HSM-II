import { spawn } from 'node:child_process';
import * as http from 'node:http';
import { resolveClaudeCommand, validateHostModelBinding } from './runner.js';
import type { HostModelBinding } from './types.js';

/**
 * OpenAI-compatible single-turn chat completions served by the local `claude`
 * CLI (the operator's logged-in Claude session).
 *
 * Exists so Company OS lanes that need one deterministic, capable model — the
 * self-improvement candidate-effect shadow eval in particular — can use the
 * operator's Claude model through the standard OpenAI-compatible provider slot
 * (`HSM_VLLM_BASE_URL=http://127.0.0.1:3848/v1`, bearer =
 * `HSM_EXECUTOR_CONTROL_TOKEN`).
 *
 * Deliberately narrow:
 * - claude-* model ids only, so no other lane's traffic can fail over into the
 *   operator's Claude subscription by accident;
 * - one turn with every tool disallowed — a pure completion, never an agent.
 */

interface ChatMessage {
  role?: string;
  content?: unknown;
}

interface ChatCompletionRequest {
  model?: string;
  messages?: ChatMessage[];
  max_tokens?: number;
  stream?: boolean;
  /** Immutable authority selected by the attended Claude host. */
  host_model_binding?: HostModelBinding;
}

const CHAT_TIMEOUT_MS = Math.max(
  10_000,
  parseInt(process.env['HSM_CHAT_COMPLETIONS_TIMEOUT_MS'] ?? '120000', 10) || 120_000,
);

// A pure completion must never act.
const DISALLOWED_TOOLS = [
  'Bash',
  'Edit',
  'Write',
  'MultiEdit',
  'NotebookEdit',
  'Task',
  'WebFetch',
  'WebSearch',
  'Glob',
  'Grep',
  'Read',
  'LS',
  'TodoWrite',
].join(',');

function partText(content: unknown): string {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content
      .map((part) =>
        part && typeof part === 'object' && typeof (part as { text?: unknown }).text === 'string'
          ? (part as { text: string }).text
          : '',
      )
      .join('');
  }
  return '';
}

function jsonReply(res: http.ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, { 'Content-Type': 'application/json' });
  res.end(JSON.stringify(body));
}

export async function handleChatCompletions(
  rawBody: string,
  res: http.ServerResponse,
): Promise<void> {
  let request: ChatCompletionRequest;
  try {
    request = JSON.parse(rawBody) as ChatCompletionRequest;
  } catch (e) {
    jsonReply(res, 400, { error: { message: `invalid JSON: ${String(e)}` } });
    return;
  }

  const binding = request.host_model_binding;
  if (!binding) {
    jsonReply(res, 400, {
      error: {
        message: 'host_model_binding is required; raw model names are not authority',
        code: 'host_model_binding_required',
      },
    });
    return;
  }
  try {
    validateHostModelBinding(binding);
  } catch (error) {
    jsonReply(res, 400, {
      error: { message: String(error), code: 'host_model_binding_invalid' },
    });
    return;
  }
  if (binding.provider !== 'claude' || binding.source !== 'claude_host') {
    jsonReply(res, 409, {
      error: {
        message: 'chat completions requires an attended Claude host binding',
        code: 'host_model_binding_run_mismatch',
      },
    });
    return;
  }
  // The optional caller metadata is not part of the receipt authority and may
  // contain host-local paths or credentials. Keep only the canonical binding
  // fields in the response projection.
  const receiptBinding: HostModelBinding = {
    schema: binding.schema,
    effective_model: binding.effective_model,
    model: binding.model,
    provider: binding.provider,
    source: binding.source,
    attestation: binding.attestation,
    fallback_policy: binding.fallback_policy,
    ...(binding.fallback_reason === undefined ? {} : { fallback_reason: binding.fallback_reason }),
    ...(binding.requested_model === undefined ? {} : { requested_model: binding.requested_model }),
  };
  const requestedModel = (request.model ?? '').trim();
  if (requestedModel && requestedModel !== binding.effective_model) {
    jsonReply(res, 409, {
      error: {
        message: `requested model ${JSON.stringify(requestedModel)} contradicts bound effective model ${JSON.stringify(binding.effective_model)}`,
        code: 'model_binding_contradiction',
      },
    });
    return;
  }
  const model = binding.effective_model.trim();
  if (!/^claude[a-z0-9._:-]*$/i.test(model)) {
    jsonReply(res, 400, {
      error: {
        message: `this endpoint serves claude models only; got ${JSON.stringify(model)}`,
      },
    });
    return;
  }
  if (request.stream) {
    jsonReply(res, 400, { error: { message: 'stream: true is not supported' } });
    return;
  }

  const messages = Array.isArray(request.messages) ? request.messages : [];
  const system = messages
    .filter((m) => m.role === 'system')
    .map((m) => partText(m.content))
    .filter(Boolean)
    .join('\n\n');
  const prompt = messages
    .filter((m) => m.role !== 'system')
    .map((m) => (m.role === 'assistant' ? `Assistant: ${partText(m.content)}` : partText(m.content)))
    .filter(Boolean)
    .join('\n\n');
  if (!prompt) {
    jsonReply(res, 400, { error: { message: 'no user content in messages' } });
    return;
  }

  const args = [
    '-p',
    prompt,
    '--output-format',
    'json',
    '--max-turns',
    '1',
    '--model',
    model,
    '--disallowedTools',
    DISALLOWED_TOOLS,
  ];
  if (system) {
    args.push('--system-prompt', system);
  }

  let claudeExec: { cmd: string; argsPrefix: string[] };
  try {
    claudeExec = resolveClaudeCommand();
  } catch (e) {
    jsonReply(res, 502, { error: { message: String(e) } });
    return;
  }

  const env: NodeJS.ProcessEnv = {
    ...process.env,
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
  };
  delete env['HSM_EXECUTOR_CONTROL_TOKEN'];
  delete env['HSM_EXECUTOR_SOURCE_ADMIN_TOKEN'];
  delete env['HSM_COMPANY_API_BEARER_TOKEN'];
  delete env['HSM_COMPANY_API_TOKEN'];

  const child = spawn(claudeExec.cmd, [...claudeExec.argsPrefix, ...args], {
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let stdout = '';
  let stderr = '';
  child.stdout.on('data', (chunk: Buffer) => {
    stdout += chunk.toString('utf-8');
  });
  child.stderr.on('data', (chunk: Buffer) => {
    stderr += chunk.toString('utf-8');
  });

  const code: number | null = await new Promise((resolve) => {
    const timer = setTimeout(() => child.kill('SIGKILL'), CHAT_TIMEOUT_MS);
    child.on('close', (exit) => {
      clearTimeout(timer);
      resolve(exit);
    });
    child.on('error', () => {
      clearTimeout(timer);
      resolve(-1);
    });
  });

  if (code !== 0) {
    jsonReply(res, 502, {
      error: { message: `claude CLI exited ${code}: ${stderr.slice(0, 2000)}` },
    });
    return;
  }

  let content = '';
  let inputTokens = 0;
  let outputTokens = 0;
  let costUsd: number | undefined;
  try {
    const parsed = JSON.parse(stdout) as {
      result?: unknown;
      usage?: { input_tokens?: number; output_tokens?: number };
      total_cost_usd?: number;
    };
    content = typeof parsed.result === 'string' ? parsed.result : '';
    inputTokens = parsed.usage?.input_tokens ?? 0;
    outputTokens = parsed.usage?.output_tokens ?? 0;
    costUsd =
      typeof parsed.total_cost_usd === 'number' && Number.isFinite(parsed.total_cost_usd)
        ? parsed.total_cost_usd
        : undefined;
  } catch {
    jsonReply(res, 502, {
      error: { message: `claude CLI produced non-JSON output: ${stdout.slice(0, 500)}` },
    });
    return;
  }

  jsonReply(res, 200, {
    id: `chatcmpl-claude-${Date.now()}`,
    object: 'chat.completion',
    created: Math.floor(Date.now() / 1000),
    model,
    provider: binding.provider,
    requested_model: binding.requested_model ?? binding.model,
    effective_model: binding.effective_model,
    model_source: binding.source,
    fallback_reason: binding.fallback_reason ?? null,
    host_model_binding: receiptBinding,
    choices: [
      {
        index: 0,
        message: { role: 'assistant', content },
        finish_reason: 'stop',
      },
    ],
    usage: {
      prompt_tokens: inputTokens,
      completion_tokens: outputTokens,
      total_tokens: inputTokens + outputTokens,
    },
    // Claude's JSON result does not always provide a price. Preserve the
    // provider-reported amount when present without fabricating a cost.
    ...(costUsd === undefined ? {} : { cost_usd: costUsd }),
  });
}
