import { execFile } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";

import type { ProviderAdapter, ProviderLaunch, WorkerFrame } from "../types.js";
import { count, providerUsage } from "./usage.js";

export const FREE_MODEL = "opencode/deepseek-v4.1-flash-free";

/** Keep catalog and receipt requests in the same private home as the v2 run. */
async function inspectCli(
  launch: ProviderLaunch,
  env: NodeJS.ProcessEnv,
  args: string[],
): Promise<string> {
  const { stdout } = await promisify(execFile)(launch.binary, [...args, "--standalone"], {
    cwd: launch.home,
    env,
    timeout: 30_000,
    killSignal: "SIGKILL",
    maxBuffer: 8 * 1024 * 1024,
  }).catch(() => {
    throw new Error(`OpenCode v2 ${args[0]} check failed`);
  });
  return stdout;
}

export async function requireFreeModel(
  launch: ProviderLaunch,
  env: NodeJS.ProcessEnv,
): Promise<void> {
  const stdout = await inspectCli(launch, env, ["models"]);
  if (!stdout.split(/\r?\n/u).some((id) => id.trim() === FREE_MODEL)) {
    throw new Error("DeepSeek Flash Free is unavailable in OpenCode");
  }
}

/** v2 text events omit the model. Check the exported assistant turns before settling. */
export async function verifyFreeSession(
  launch: ProviderLaunch,
  env: NodeJS.ProcessEnv,
  session: unknown,
): Promise<WorkerFrame> {
  if (typeof session !== "string" || !/^ses_[a-zA-Z0-9_-]+$/u.test(session)) {
    throw new Error("OpenCode returned no answer session");
  }
  const raw = await inspectCli(launch, env, ["session", "export", session]);
  const data = JSON.parse(raw);
  const answers = data.messages.filter((m: { type: string }) => m.type === "assistant");
  const matches = (turn: { model?: { providerID?: string; id?: string }; cost?: number }) =>
    turn.cost === 0 &&
    turn.model?.providerID === "opencode" &&
    `opencode/${turn.model.id}` === FREE_MODEL;
  if (
    data.info.id !== session ||
    data.info.outcome !== "succeeded" ||
    !matches(data.info) ||
    !answers.every(matches) ||
    answers.at(-1)?.finish !== "stop"
  ) {
    throw new Error("OpenCode free session, model or cost mismatch");
  }
  return { type: "model_observed", model: FREE_MODEL };
}

function selectedModel(launch: ProviderLaunch): string {
  const rawModel = launch.hostModelBinding?.effective_model;
  if (typeof rawModel !== "string" || !rawModel.trim()) {
    throw new Error("host model binding model is required");
  }
  const model = rawModel.trim();
  if (model.startsWith("-") || /[\0\r\n]/u.test(model)) {
    throw new Error("host model binding contains an invalid model identifier");
  }
  return model;
}

export function configPath(home: string): string {
  return join(home, ".config", "opencode", "opencode.json");
}

function assistantFrames(value: unknown): WorkerFrame[] {
  if (!value || typeof value !== "object") return [];
  const record = value as Record<string, unknown>;
  if (record.type === "error") {
    const error = record.error as { type?: string; retryAfterMs?: number } | undefined;
    if (error?.type === "provider.free-limit") {
      const ms = error.retryAfterMs;
      const delay =
        typeof ms === "number" && Number.isSafeInteger(ms) && ms > 0
          ? `. Retry after ${Math.ceil(ms / 1000)} seconds.`
          : "";
      throw new Error(`OpenCode free quota exhausted${delay}`);
    }
    throw new Error("OpenCode reported an inference error");
  }
  const frames: WorkerFrame[] = [];
  const part =
    record.part && typeof record.part === "object"
      ? (record.part as Record<string, unknown>)
      : record;
  const type = String(part.type ?? record.type ?? "");
  if (type === "step-finish" && part.tokens) {
    const tokens = part.tokens as Record<string, unknown>;
    const cache = tokens.cache as Record<string, unknown> | undefined;
    const read = count(cache?.read ?? 0, "cache.read");
    const input = count(tokens.input, "input") + read + count(cache?.write ?? 0, "cache.write");
    const output = count(tokens.output, "output") + count(tokens.reasoning ?? 0, "reasoning");
    // Step costs are incremental. Only zero is also a valid cumulative
    // snapshot for the free route. Other routes keep the cost unknown.
    frames.push(
      providerUsage(String(part.id ?? ""), input, output, read, part.cost === 0 ? 0 : null),
    );
  }
  const text =
    typeof part.text === "string"
      ? part.text
      : typeof record.text === "string"
        ? record.text
        : null;
  const observedModel = [
    part.model,
    part.modelID,
    part.model_id,
    record.model,
    record.modelID,
    record.model_id,
  ].find((value): value is string => typeof value === "string" && value.trim().length > 0);
  if (observedModel) {
    const id = observedModel.trim();
    frames.push({
      type: "model_observed",
      model: id === FREE_MODEL.slice("opencode/".length) ? FREE_MODEL : id,
    });
  }
  if (text && ["text", "assistant", "message.updated", "message.part.updated"].includes(type)) {
    frames.push({ type: "text_delta", text });
  }
  const thinking =
    typeof part.thinking === "string"
      ? part.thinking
      : type === "reasoning" && typeof part.text === "string"
        ? part.text
        : null;
  if (thinking) frames.push({ type: "thinking_delta", text: thinking });
  if (type === "tool" || type === "tool_use") {
    const toolCallId = String(part.callID ?? part.call_id ?? part.id ?? "opencode-tool");
    const input = part.input ?? (part.state as Record<string, unknown> | undefined)?.input;
    if (input !== undefined) {
      frames.push({
        type: "tool_input_delta",
        tool_call_id: toolCallId,
        partial_json: JSON.stringify(input),
      });
    }
  }
  return frames;
}

export const opencodeAdapter: ProviderAdapter = {
  name: "opencode",
  promptOnStdin: false,

  async prepare(launch: ProviderLaunch): Promise<void> {
    if (launch.disallowedNativeTools.length === 0) {
      throw new Error("OpenCode requires a non-empty disallowed native tool list");
    }
    const path = configPath(launch.home);
    const free = selectedModel(launch) === FREE_MODEL;
    if (free && launch.hostModelBinding?.provider !== "opencode") {
      throw new Error("OpenCode free inference requires an OpenCode binding");
    }
    await mkdir(join(launch.home, ".config", "opencode"), { recursive: true });
    const tools = launch.allowedTools.map((name) => `${launch.mcpServerName}_${name}`);
    await writeFile(
      path,
      `${JSON.stringify(
        {
          $schema: "https://opencode.ai/config.json",
          model: selectedModel(launch),
          update: "disable",
          permissions: [
            { action: "*", resource: "*", effect: "deny" },
            ...tools.map((action) => ({ action, resource: "*", effect: "allow" })),
          ],
          policies: [
            { action: "tool.use", resource: "*", effect: "deny" },
            ...tools.map((tool) => ({
              action: "tool.use",
              resource: `${tool}:*`,
              effect: "allow",
            })),
            ...(free
              ? [
                  { action: "provider.use", resource: "*", effect: "deny" },
                  { action: "provider.use", resource: "opencode", effect: "allow" },
                ]
              : []),
          ],
          mcp: {
            servers: {
              [launch.mcpServerName]: {
                type: "local",
                command: [launch.mcpServer.command, ...launch.mcpServer.args],
                environment: launch.mcpServer.env,
                codemode: false,
              },
            },
          },
        },
        null,
        2,
      )}\n`,
      { mode: 0o600 },
    );
  },

  buildArgv(launch: ProviderLaunch): string[] {
    const model = selectedModel(launch);
    return [
      "run",
      "--standalone",
      "--title",
      "HSM worker",
      "--format",
      "json",
      "--model",
      model,
      "--",
      launch.prompt,
    ];
  },

  encodeUserTurn(): null {
    return null;
  },

  translate(line: string): WorkerFrame[] {
    let event: unknown;
    try {
      event = JSON.parse(line);
    } catch {
      return [];
    }
    return assistantFrames(event);
  },
};
