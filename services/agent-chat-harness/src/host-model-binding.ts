import type { HostModelBinding, HostModelBindingSource } from './types.js';

export const HOST_MODEL_BINDING_SCHEMA_V1 = 'hsm.company_os.host_model_binding.v1' as const;

const ZERON_PROVIDERS = new Set([
  'anthropic',
  'google',
  'gemini',
  'ollama',
  'openai',
  'openrouter',
  'claude',
  'claude-code',
  'codex',
  'pi',
  'omp',
  'subs',
  'subscription',
  'local',
]);

function token(name: string, value: unknown): string {
  if (typeof value !== 'string') throw new Error(`host model binding ${name} is required`);
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > 256 || /\s/u.test(trimmed) || /[\0\r\n]/u.test(trimmed)) {
    throw new Error(`host model binding ${name} is invalid`);
  }
  return trimmed;
}

function fallbackReason(value: unknown): string | undefined {
  if (value == null) return undefined;
  if (typeof value !== 'string') throw new Error('host model binding fallback_reason is invalid');
  const trimmed = value.trim();
  if (!trimmed || trimmed.length > 512 || /[\u0000-\u001f\u007f-\u009f]/u.test(trimmed)) {
    throw new Error('host model binding fallback_reason is invalid');
  }
  return trimmed;
}

/** Validate a decoded binding without consulting mutable process configuration. */
export function validateHostModelBinding(binding: HostModelBinding): void {
  if (!binding || typeof binding !== 'object') throw new Error('host model binding is required');
  if (binding.schema !== HOST_MODEL_BINDING_SCHEMA_V1) {
    throw new Error('host model binding schema is unsupported');
  }
  const provider = token('provider', binding.provider).toLowerCase();
  const model = token('model', binding.model);
  const effective = token('effective_model', binding.effective_model);
  const source = token('source', binding.source) as HostModelBindingSource;
  const policy = token('fallback_policy', binding.fallback_policy);
  const authority = token('attestation authority', binding.attestation?.authority);
  token('attestation reference', binding.attestation?.reference);
  const requested = binding.requested_model == null ? null : token('requested_model', binding.requested_model);
  const reason = fallbackReason(binding.fallback_reason);

  if (!['codex_host', 'claude_host', 'zeron_selected', 'company_adopted_fallback'].includes(source)) {
    throw new Error('host model binding source is unsupported');
  }
  if (!['deny', 'company_adopted'].includes(policy)) {
    throw new Error('host model binding fallback policy is unsupported');
  }
  if (source === 'codex_host' && (provider !== 'codex' || authority !== 'codex')) {
    throw new Error('codex host model binding authority contradicts provider');
  }
  if (source === 'claude_host' && (provider !== 'claude' || authority !== 'claude')) {
    throw new Error('claude host model binding authority contradicts provider');
  }
  if (source === 'zeron_selected' && (authority !== 'zeron' || !ZERON_PROVIDERS.has(provider))) {
    throw new Error('zeron model binding authority or provider is not admitted');
  }
  if (source === 'company_adopted_fallback' && authority !== 'company_os') {
    throw new Error('company fallback model binding authority contradicts source');
  }
  if (requested != null && requested !== model) {
    throw new Error('host model binding requested_model contradicts model');
  }
  if (model !== effective && (source !== 'company_adopted_fallback' || requested !== model)) {
    throw new Error('host model binding model/effective_model contradict without an explicit fallback request');
  }
  if (source === 'company_adopted_fallback') {
    if (policy !== 'company_adopted' || !reason) {
      throw new Error('company fallback model binding is incomplete');
    }
  } else {
    if (policy !== 'deny' || reason) {
      throw new Error('host-selected model binding must deny fallback and omit a fallback reason');
    }
  }
}

export function parseHostModelBinding(value: unknown): HostModelBinding | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  try {
    const binding = value as HostModelBinding;
    validateHostModelBinding(binding);
    return binding;
  } catch {
    return null;
  }
}

/** Construct only the explicit Company-owned fallback shape. */
export function companyAdoptedFallback(modelValue: string): HostModelBinding {
  const model = token('model', modelValue);
  const lower = model.toLowerCase();
  const provider =
    model.split('/', 1)[0] !== model
      ? model.split('/', 1)[0].toLowerCase()
      : lower.endsWith(':free') || lower.includes(':cloud') || lower.includes('-cloud')
        ? 'openrouter'
        : lower.startsWith('gpt-') || lower.startsWith('o1') || lower.startsWith('o3')
          ? 'openai'
          : lower.startsWith('claude-')
            ? 'anthropic'
            : lower.startsWith('gemini-')
              ? 'google'
              : 'ollama';
  const binding: HostModelBinding = {
    schema: HOST_MODEL_BINDING_SCHEMA_V1,
    provider,
    model,
    effective_model: model,
    source: 'company_adopted_fallback',
    attestation: {
      authority: 'company_os',
      reference: `company_active_model:${model}`,
    },
    fallback_policy: 'company_adopted',
    fallback_reason: 'no attended host authority; parity-gated company fallback',
    requested_model: null,
  };
  validateHostModelBinding(binding);
  return binding;
}

export function bindingReceiptFields(binding: HostModelBinding): {
  provider: string;
  requested_model: string | null;
  effective_model: string;
  source: HostModelBindingSource;
  fallback_reason: string | null;
} {
  validateHostModelBinding(binding);
  return {
    provider: binding.provider,
    requested_model: binding.requested_model ?? null,
    effective_model: binding.effective_model,
    source: binding.source,
    fallback_reason: binding.fallback_reason ?? null,
  };
}
