import assert from 'node:assert/strict';
import test from 'node:test';

import { builtinEditsAllowed, resolveToolArgs } from './runner.js';
import type { RunRequest } from './types.js';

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

test('executor mode restricts to execute/resume regardless of governance', () => {
  const args = resolveToolArgs(req(), '/tmp/mcp.json', GOVERNED);
  assert.ok(args.includes('--mcp-config'));
  const allowed = args[args.indexOf('--allowedTools') + 1];
  assert.equal(allowed, 'execute,resume');
  // The disallow is harmless here (builtins were never in the allow-list) but
  // is a belt-and-suspenders guard on the governed lane.
  assert.ok(args.includes('--disallowedTools'));
});

test('executor mode still rejects an allow-list with no executor tools', () => {
  assert.throws(
    () => resolveToolArgs(req({ allowed_tools: ['Read'] }), '/tmp/mcp.json', GOVERNED),
    /executor MCP mode requires execute or resume/,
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
