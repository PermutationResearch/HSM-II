// Dialogue-ingest builder contract (bead hsm-durable-dialogue-storage-emn, AgentChat surface).
//
// Pins the pure decision/payload logic that mirrors a completed AgentChat turn
// into the durable dialogue store: skip conditions, stable dedupe id, and the
// company-scoped ingest URL/body. The network/store behavior is covered by the
// Rust `company_os::dialogue_api` ingest tests; this guards the harness half.
//
// Run: node --disable-warning=ExperimentalWarning --experimental-strip-types --test src/dialogue-ingest.test.ts

import test from 'node:test';
import assert from 'node:assert/strict';

import { buildDialogueIngestRequest, dialogueTurnId } from './runner.ts';
import type { AgentChatSessionRecord } from './types.ts';
import {
  companyAdoptedFallback,
  validateHostModelBinding,
} from './host-model-binding.ts';

const BASE = 'http://os.example';
const COMPANY = '11111111-2222-3333-4444-555555555555';

function record(over: Partial<AgentChatSessionRecord> = {}): AgentChatSessionRecord {
  return {
    run_id: 'sess-1',
    web_base_url: 'http://web',
    company_id: COMPANY,
    task_id: 'task-1',
    persona: 'ops',
    host_model_binding: {
      schema: 'hsm.company_os.host_model_binding.v1',
      provider: 'ollama',
      model: 'qwen2.5:1.5b',
      effective_model: 'qwen2.5:1.5b',
      source: 'company_adopted_fallback',
      attestation: { authority: 'company_os', reference: 'company_active_model:qwen2.5:1.5b' },
      fallback_policy: 'company_adopted',
      fallback_reason: 'test fallback',
      requested_model: null,
    },
    updated_at: '2026-07-16T00:00:00Z',
    elapsed_ms: 10,
    raw_lines: ['{"type":"done"}'],
    summary: {
      finalized: true,
      error: false,
      tool_count: 0,
      loop_iters: 0,
      phase_sequence: [],
      last_text: 'the reply',
      score: 1,
    },
    ...over,
  };
}

test('builds a company-scoped ingest request carrying operator + assistant text', () => {
  const req = buildDialogueIngestRequest(record(), 'hello there', BASE, true);
  assert.ok(req);
  assert.equal(
    req.url,
    `${BASE}/api/company/companies/${COMPANY}/dialogue/sessions/sess-1/ingest`,
  );
  assert.equal(req.body.operator_text, 'hello there');
  assert.equal(req.body.assistant_text, 'the reply');
  assert.equal(req.body.actor, 'agent_chat');
  assert.equal(typeof req.body.turn_id, 'string');
});

test('turn id is stable for retries and distinct across turns', () => {
  const a = dialogueTurnId('sess-1', 'hello', 3);
  const again = dialogueTurnId('sess-1', 'hello', 3);
  const different = dialogueTurnId('sess-1', 'world', 3);
  assert.equal(a, again, 'same turn content → same id (retry dedupe)');
  assert.notEqual(a, different, 'different message → different id');
});

test('skips ingest on the conditions that must never write', () => {
  // Disabled.
  assert.equal(buildDialogueIngestRequest(record(), 'hi', BASE, false), null);
  // Fetch-error turn (no real assistant turn happened).
  assert.equal(buildDialogueIngestRequest(record({ fetch_error: 'boom' }), 'hi', BASE, true), null);
  // Empty operator text.
  assert.equal(buildDialogueIngestRequest(record(), '   ', BASE, true), null);
  // No company binding.
  assert.equal(buildDialogueIngestRequest(record({ company_id: '' }), 'hi', BASE, true), null);
});

test('missing assistant text degrades to empty string, not undefined', () => {
  const req = buildDialogueIngestRequest(
    record({ summary: undefined }),
    'operator only',
    BASE,
    true,
  );
  assert.ok(req);
  assert.equal(req.body.assistant_text, '');
});

test('company fallback is explicit and carries the effective model authority', () => {
  const binding = companyAdoptedFallback('qwen2.5:1.5b');
  assert.equal(binding.source, 'company_adopted_fallback');
  assert.equal(binding.provider, 'ollama');
  assert.equal(binding.effective_model, 'qwen2.5:1.5b');
  assert.equal(binding.attestation.authority, 'company_os');
  assert.doesNotThrow(() => validateHostModelBinding(binding));
});

test('contradictory host authority is refused before a network call', () => {
  const binding = companyAdoptedFallback('qwen2.5:1.5b');
  assert.throws(
    () => validateHostModelBinding({ ...binding, attestation: { ...binding.attestation, authority: 'zeron' } }),
    /company fallback model binding authority contradicts source/,
  );
  assert.throws(
    () => validateHostModelBinding({ ...binding, effective_model: 'other/model' }),
    /model\/effective_model contradict|host model binding/,
  );
});
