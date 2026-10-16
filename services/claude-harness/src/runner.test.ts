import assert from 'node:assert/strict';
import test from 'node:test';

import {
  bindHostModel,
  buildArgs,
  buildClaudeCliEnv,
  governedClaudeEnv,
  builtinEditsAllowed,
  resolveToolArgs,
  runTask,
  selectedHostModel,
  validateObservedHostModel,
  validateHostModelBinding,
} from './runner.js';
import type { HostModelBinding, RunRequest } from './types.js';

function req(overrides: Partial<RunRequest> = {}): RunRequest {
  return { task_id: 't1', prompt: 'do the thing', ...overrides };
}

const GOVERNED: NodeJS.ProcessEnv = {};
const OPTED_OUT: NodeJS.ProcessEnv = { HSM_HARNESS_ALLOW_BUILTIN_EDITS: '1' };

test('governed is the default; the opt-out is explicit', () => {
  assert.equal(builtinEditsAllowed(GOVERNED), false);
  assert.equal(builtinEditsAllowed({ HSM_HARNESS_ALLOW_BUILTIN_EDITS: '0' }), false);
  assert.equal(builtinEditsAllowed(OPTED_OUT), true);
});

test('native mode with no allow-list still disallows builtin edits', () => {
  // "all tools allowed" is the escape hatch — an explicit --disallowedTools
  // closes it even though there is no --allowedTools.
  const args = resolveToolArgs(req(), undefined, GOVERNED);
  assert.ok(!args.includes('--allowedTools'), 'no allow-list is added');
  const idx = args.indexOf('--disallowedTools');
  assert.ok(idx >= 0, 'builtin edits are disallowed');
  const disallowed = args[idx + 1];
  for (const tool of ['Edit', 'Write', 'MultiEdit', 'NotebookEdit']) {
    assert.ok(disallowed.includes(tool), `${tool} must be disallowed`);
  }
});

test('native mode strips builtin edits from an explicit allow-list', () => {
  const args = resolveToolArgs(
    req({ allowed_tools: ['Read', 'Edit', 'Bash', 'Write'] }),
    undefined,
    GOVERNED,
  );
  const allowed = args[args.indexOf('--allowedTools') + 1];
  assert.equal(allowed, 'Read,Bash', 'Edit and Write are removed from the allow-list');
  assert.ok(args.includes('--disallowedTools'), 'and also explicitly disallowed');
});

test('opt-out preserves builtin edits in native mode', () => {
  const args = resolveToolArgs(
    req({ allowed_tools: ['Read', 'Edit', 'Write'] }),
    undefined,
    OPTED_OUT,
  );
  const allowed = args[args.indexOf('--allowedTools') + 1];
  assert.equal(allowed, 'Read,Edit,Write', 'allow-list is untouched when opted out');
  assert.ok(!args.includes('--disallowedTools'), 'nothing is disallowed when opted out');
});

test('executor mode restricts to execute regardless of governance', () => {
  const args = resolveToolArgs(req(), '/tmp/mcp.json', GOVERNED);
  assert.ok(args.includes('--mcp-config'));
  const allowed = args[args.indexOf('--allowedTools') + 1];
  assert.equal(allowed, 'execute');
  // The disallow is harmless here (builtins were never in the allow-list) but
  // is a belt-and-suspenders guard on the governed lane.
  assert.ok(args.includes('--disallowedTools'));
});

test('executor mode still rejects an allow-list with no executor tools', () => {
  assert.throws(
    () => resolveToolArgs(req({ allowed_tools: ['Read'] }), '/tmp/mcp.json', GOVERNED),
    /executor MCP mode requires execute/,
  );
});

test('an allow-list of ONLY builtin edits collapses to no allow-list, still disallowed', () => {
  // If every requested tool is a builtin edit, we must not emit an empty
  // --allowedTools (which claude reads as "allow all"); we emit none, and the
  // disallow still blocks the builtins.
  const args = resolveToolArgs(req({ allowed_tools: ['Edit', 'Write'] }), undefined, GOVERNED);
  assert.ok(!args.includes('--allowedTools'), 'no empty allow-list is emitted');
  assert.ok(args.includes('--disallowedTools'));
});

test('host model binding survives the CLI args and emitted events', () => {
  const binding: HostModelBinding = {
    schema: 'hsm.company_os.host_model_binding.v1',
    effective_model: 'claude-opus-5',
    model: 'claude-opus-5',
    provider: 'claude',
    source: 'claude_host',
    attestation: { authority: 'claude', reference: 'sha256:test-host' },
    fallback_policy: 'deny',
    metadata: { picker: 'claude', nested: { effort: 'high' } },
  };
  const request = req({ host_model_binding: binding });

  const args = buildArgs(request);
  assert.equal(args[args.indexOf('--model') + 1], binding.model);

  const events = bindHostModel([
    { event_type: 'state_transition', success: true, message: 'running', ts_ms: 1 },
  ], binding);
  assert.deepEqual(events[0]?.host_model_binding, binding);
});

test('unsafe host model identifiers never become CLI flags', () => {
  assert.throws(
    () => buildArgs(req({ host_model_binding: { model: '--permission-mode' } as HostModelBinding })),
    /invalid model identifier|schema is unsupported/,
  );
});

test('claude host binding validation rejects unknown sources and empty models', () => {
  const unknown = {
    schema: 'hsm.company_os.host_model_binding.v1',
    effective_model: 'model',
    model: 'model',
    provider: 'claude',
    source: 'ambient_default',
    attestation: { authority: 'claude', reference: 'sha256:test' },
    fallback_policy: 'deny',
  } as unknown as HostModelBinding;
  assert.throws(() => validateHostModelBinding(unknown), /source/);

  const empty = {
    ...unknown,
    source: 'claude_host',
    effective_model: '',
    model: '',
  } as HostModelBinding;
  assert.throws(() => selectedHostModel(empty), /model/);
});

test('Claude provider model observation must match the immutable host binding', () => {
  const binding: HostModelBinding = {
    schema: 'hsm.company_os.host_model_binding.v1',
    effective_model: 'claude-opus-5',
    model: 'claude-opus-5',
    provider: 'claude',
    source: 'claude_host',
    attestation: { authority: 'claude', reference: 'sha256:init-model' },
    fallback_policy: 'deny',
  };
  validateObservedHostModel(binding, 'claude-opus-5');
  assert.throws(
    () => validateObservedHostModel(binding, 'claude-sonnet-5'),
    /system\.init model contradicts host binding/,
  );
});

test('Claude CLI refuses a Company fallback reserved for unattended workers', async () => {
  const binding: HostModelBinding = {
    schema: 'hsm.company_os.host_model_binding.v1',
    effective_model: 'ollama/qwen2.5:1.5b',
    model: 'ollama/qwen2.5:1.5b',
    provider: 'claude',
    source: 'company_adopted_fallback',
    attestation: { authority: 'company_os', reference: 'company_active_model:ollama/qwen2.5:1.5b' },
    fallback_policy: 'company_adopted',
    fallback_reason: 'no attended host authority',
  };
  const iterator = runTask(req({ host_model_binding: binding }));
  await assert.rejects(iterator.next(), /attended Claude host binding/);
});

test('Zeron host binding accepts broker, subscription, adapter, local, and OpenRouter lanes only', () => {
  for (const provider of [
    'claude',
    'claude-code',
    'codex',
    'subs',
    'pi',
    'omp',
    'local',
    'openrouter',
  ]) {
    validateHostModelBinding({
      schema: 'hsm.company_os.host_model_binding.v1',
      effective_model: `${provider}/selected-model`,
      model: `${provider}/selected-model`,
      provider,
      source: 'zeron_selected',
      attestation: { authority: 'zeron', reference: 'zeron-run:test' },
      fallback_policy: 'deny',
    });
  }
  assert.throws(() => validateHostModelBinding({
    schema: 'hsm.company_os.host_model_binding.v1',
    effective_model: 'unknown/model',
    model: 'unknown/model',
    provider: 'unknown',
    source: 'zeron_selected',
    attestation: { authority: 'zeron', reference: 'zeron-run:test' },
    fallback_policy: 'deny',
  }), /admitted Zeron lane/);
});

test('a Claude child for Company OS runs without its own auto memory', () => {
  const env = governedClaudeEnv({
    PATH: '/usr/bin',
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: '0',
    HSM_COMPANY_API_TOKEN: 'company-token',
  });
  assert.equal(env['CLAUDE_CODE_DISABLE_AUTO_MEMORY'], '1', 'company context comes from Company OS');
  assert.equal(env['PATH'], '/usr/bin');
  assert.equal(env['HSM_COMPANY_API_TOKEN'], undefined, 'company credentials never reach the CLI');
});

test('a run request cannot turn the CLI auto memory back on', () => {
  const env = buildClaudeCliEnv(req({ env: { CLAUDE_CODE_DISABLE_AUTO_MEMORY: '0' } }));
  assert.equal(env['CLAUDE_CODE_DISABLE_AUTO_MEMORY'], '1');
});
