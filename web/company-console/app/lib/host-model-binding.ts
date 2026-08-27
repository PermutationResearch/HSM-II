import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const HOST_MODEL_BINDING_SCHEMA_V1 = "hsm.company_os.host_model_binding.v1" as const;

export type HostModelBindingSource =
  | "codex_host"
  | "claude_host"
  | "zeron_selected"
  | "company_adopted_fallback";

export type HostModelBinding = {
  readonly schema: typeof HOST_MODEL_BINDING_SCHEMA_V1;
  readonly provider: string;
  readonly model: string;
  readonly effective_model: string;
  readonly source: HostModelBindingSource;
  readonly attestation: {
    readonly authority: string;
    readonly reference: string;
  };
  readonly fallback_policy: "deny" | "company_adopted";
  readonly fallback_reason?: string;
  readonly requested_model?: string | null;
};

const ZERON_PROVIDERS = new Set([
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

const HOST_MODEL_BINDING_SOURCES: readonly HostModelBindingSource[] = [
  "codex_host",
  "claude_host",
  "zeron_selected",
  "company_adopted_fallback",
];

const HOST_MODEL_FALLBACK_POLICIES: readonly HostModelBinding["fallback_policy"][] = [
  "deny",
  "company_adopted",
];

function isHostModelBindingSource<T>(value: T): value is T & HostModelBindingSource {
  return isStringValue(value) && HOST_MODEL_BINDING_SOURCES.some((source) => source === value);
}

function isHostModelFallbackPolicy<T>(value: T): value is T & HostModelBinding["fallback_policy"] {
  return isStringValue(value) && HOST_MODEL_FALLBACK_POLICIES.some((policy) => policy === value);
}

function hasControlCharacters(value: string): boolean {
  return [...value].some((character) => {
    const code = character.codePointAt(0) ?? 0;
    return code <= 31 || (code >= 127 && code <= 159);
  });
}

function token<T>(name: string, value: T): string {
  if (!isStringValue(value)) throw new Error(`host model binding ${name} is required`);
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > 256 || /\s/u.test(trimmed) || hasControlCharacters(trimmed)) {
    throw new Error(`host model binding ${name} is invalid`);
  }
  return trimmed;
}

function reason<T>(value: T): string | undefined {
  if (value == null) return undefined;
  if (!isStringValue(value)) throw new Error("host model binding fallback_reason is invalid");
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > 512 || hasControlCharacters(trimmed)) {
    throw new Error("host model binding fallback_reason is invalid");
  }
  return trimmed;
}

export function validateHostModelBinding<T>(value: T): asserts value is T & HostModelBinding {
  if (!isRecordValue(value)) throw new Error("host model binding is required");
  if (value.schema !== HOST_MODEL_BINDING_SCHEMA_V1) {
    throw new Error("host model binding schema is unsupported");
  }
  const provider = token("provider", value.provider).toLowerCase();
  const model = token("model", value.model);
  const effective = token("effective_model", value.effective_model);
  const source = value.source;
  const policy = value.fallback_policy;
  if (!isHostModelBindingSource(source)) {
    throw new Error("host model binding source is unsupported");
  }
  if (!isHostModelFallbackPolicy(policy)) {
    throw new Error("host model binding fallback policy is unsupported");
  }
  const attestation = isRecordValue(value.attestation) ? value.attestation : null;
  const authority = token("attestation authority", attestation?.authority);
  token("attestation reference", attestation?.reference);
  const requested = value.requested_model == null ? null : token("requested_model", value.requested_model);
  const fallbackReason = reason(value.fallback_reason);

  if (source === "codex_host" && (provider !== "codex" || authority !== "codex")) {
    throw new Error("codex host model binding authority contradicts provider");
  }
  if (source === "claude_host" && (provider !== "claude" || authority !== "claude")) {
    throw new Error("claude host model binding authority contradicts provider");
  }
  if (source === "zeron_selected" && (authority !== "zeron" || !ZERON_PROVIDERS.has(provider))) {
    throw new Error("zeron model binding authority or provider is not admitted");
  }
  if (source === "company_adopted_fallback" && authority !== "company_os") {
    throw new Error("company fallback model binding authority contradicts source");
  }
  if (requested != null && requested !== model) {
    throw new Error("host model binding requested_model contradicts model");
  }
  if (model !== effective && (source !== "company_adopted_fallback" || requested !== model)) {
    throw new Error("host model binding model/effective_model contradict without an explicit fallback request");
  }
  if (source === "company_adopted_fallback") {
    if (policy !== "company_adopted" || !fallbackReason) {
      throw new Error("company fallback model binding is incomplete");
    }
  } else if (policy !== "deny" || fallbackReason) {
    throw new Error("host-selected model binding must deny fallback and omit a fallback reason");
  }
}

export function parseHostModelBinding<T>(value: T): HostModelBinding | null {
  try {
    validateHostModelBinding(value);
    return value;
  } catch {
    return null;
  }
}

/** Build the only fallback permitted for unattended Company OS work. */
export function companyAdoptedFallback(modelValue: string): HostModelBinding {
  const model = token("model", modelValue);
  const lower = model.toLowerCase();
  const provider =
    model.includes("/")
      ? model.slice(0, model.indexOf("/")).toLowerCase()
      : lower.endsWith(":free") || lower.includes(":cloud") || lower.includes("-cloud")
        ? "openrouter"
        : lower.startsWith("gpt-") || lower.startsWith("o1") || lower.startsWith("o3")
          ? "openai"
          : lower.startsWith("claude-")
            ? "anthropic"
            : lower.startsWith("gemini-")
              ? "google"
              : "ollama";
  const binding: HostModelBinding = {
    schema: HOST_MODEL_BINDING_SCHEMA_V1,
    provider,
    model,
    effective_model: model,
    source: "company_adopted_fallback",
    attestation: {
      authority: "company_os",
      reference: `company_active_model:${model}`,
    },
    fallback_policy: "company_adopted",
    fallback_reason: "no attended host authority; parity-gated company fallback",
    requested_model: null,
  };
  validateHostModelBinding(binding);
  return binding;
}

export function bindingReceiptFields(binding: HostModelBinding) {
  validateHostModelBinding(binding);
  return {
    provider: binding.provider,
    requested_model: binding.requested_model ?? null,
    effective_model: binding.effective_model,
    source: binding.source,
    fallback_reason: binding.fallback_reason ?? null,
  } as const;
}
