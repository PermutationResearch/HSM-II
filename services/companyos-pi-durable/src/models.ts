// Model provider seam. Keys never appear in code: the Anthropic provider reads
// them from Worker secrets through pi-ai's auth context, and only the names on
// the allowlist below are visible to it.
import {
  type AssistantMessage,
  createModels,
  fauxProvider,
  type FauxProviderHandle,
  type Message,
  type Model,
  type MutableModels,
} from "@earendil-works/pi-ai";
import { anthropicProvider } from "@earendil-works/pi-ai/providers/anthropic";
import type { Summarize } from "./optchat/compactor.ts";

const SECRET_ALLOWLIST = new Set(["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"]);

export type ModelPlane = {
  readonly models: MutableModels;
  readonly agentModel: { readonly provider: string; readonly modelId: string };
  readonly compactorModel: Model<string>;
  /** Present when MODEL_PROVIDER is "faux": scripted agent responses for local runs and tests. */
  readonly faux?: FauxProviderHandle;
  /** Present when MODEL_PROVIDER is "faux": scripted compactor responses. */
  readonly fauxCompactor?: FauxProviderHandle;
};

export type ModelEnv = {
  readonly MODEL_PROVIDER?: string;
  readonly MODEL_ID?: string;
  readonly COMPACTOR_MODEL_ID?: string;
  readonly [secret: string]: unknown;
};

export function createModelPlane(env: ModelEnv): ModelPlane {
  const provider = (env.MODEL_PROVIDER ?? "").trim();
  const modelId = (env.MODEL_ID ?? "").trim();
  const compactorId = (env.COMPACTOR_MODEL_ID ?? "").trim() || modelId;
  if (!provider || !modelId) throw new Error("MODEL_PROVIDER and MODEL_ID must be configured");
  const models = createModels({
    authContext: {
      env: async (name) => {
        const value = SECRET_ALLOWLIST.has(name) ? env[name] : undefined;
        return typeof value === "string" && value.length > 0 ? value : undefined;
      },
      fileExists: async () => false,
    },
  });
  if (provider === "anthropic") {
    models.setProvider(anthropicProvider());
    const compactorModel = models.getModel("anthropic", compactorId);
    if (!compactorModel || !models.getModel("anthropic", modelId)) {
      throw new Error(`unknown Anthropic model ${!compactorModel ? compactorId : modelId}`);
    }
    return { models, agentModel: { provider, modelId }, compactorModel: compactorModel as Model<string> };
  }
  if (provider === "faux") {
    // Two providers, so agent turns and compactor calls have separate scripts.
    const faux = fauxProvider({ provider: "faux", api: "faux-agent", models: [{ id: modelId }] });
    const fauxCompactor = fauxProvider({ provider: "faux-compactor", api: "faux-compactor", models: [{ id: compactorId }] });
    models.setProvider(faux.provider);
    models.setProvider(fauxCompactor.provider);
    return {
      models,
      agentModel: { provider: "faux", modelId },
      compactorModel: fauxCompactor.getModel(compactorId)!,
      faux,
      fauxCompactor,
    };
  }
  throw new Error(`unsupported MODEL_PROVIDER ${provider}`);
}

function assistantText(message: AssistantMessage): string {
  return message.content
    .filter((part) => part.type === "text")
    .map((part) => (part as { text: string }).text)
    .join("");
}

/** The compactor's model call: no tools, one fresh conversation per node. */
export function summarizerFor(plane: ModelPlane): Summarize {
  return async ({ system, turns }) => {
    const model = plane.compactorModel;
    const messages: Message[] = turns.map((turn) =>
      turn.role === "user"
        ? { role: "user", content: turn.text, timestamp: Date.now() }
        : {
            role: "assistant",
            content: [{ type: "text", text: turn.text }],
            api: model.api,
            provider: model.provider,
            model: model.id,
            usage: {
              input: 0,
              output: 0,
              cacheRead: 0,
              cacheWrite: 0,
              totalTokens: 0,
              cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
            },
            stopReason: "stop",
            timestamp: Date.now(),
          },
    );
    const reply = await plane.models.completeSimple(model, { systemPrompt: system, messages });
    if (reply.stopReason === "error" || reply.stopReason === "aborted") {
      throw new Error(`compactor model failed: ${reply.errorMessage ?? reply.stopReason}`);
    }
    return assistantText(reply);
  };
}
