// Addon resolution tests (bead hsm-nanocodex-bindings-e5n, npm packaging).
//
// These cover the resolver only — no kernel, no native load — so they run on
// any platform without a build. The native behaviour is covered by
// node-smoke.mjs.

import { mkdtempSync, writeFileSync, existsSync, utimesSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const { resolveAddonPath } = await import('./index.mjs');

let failures = 0;
function check(name, fn) {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.error(`FAIL ${name}: ${error && error.message}`);
  }
}

const staging = mkdtempSync(join(tmpdir(), 'hsm-addon-resolve-'));
const previous = process.env.HSM_AGENT_ADDON;

check('a missing addon fails with the build command, not a bare ENOENT', () => {
  process.env.HSM_AGENT_ADDON = join(staging, 'absent.dylib');
  assert.throws(resolveAddonPath, (error) => {
    // The message has to tell a caller how to fix it; "no such file" does not.
    assert.match(error.message, /cargo build --features node/);
    assert.match(error.message, /HSM_AGENT_ADDON/);
    return true;
  });
});

check('a cargo library is staged under a .node name Node can require', () => {
  // Node refuses to load anything not named *.node, and cargo never emits that
  // name, so the rename is the load-bearing step.
  const source = join(staging, 'libhsm_agent_bindings.dylib');
  writeFileSync(source, 'v1');
  process.env.HSM_AGENT_ADDON = source;
  const staged = resolveAddonPath();
  assert.ok(staged.endsWith('.node'), staged);
  assert.equal(readFileSync(staged, 'utf8'), 'v1');
});

check('a rebuilt library refreshes the staged copy', () => {
  // Without the mtime check a rebuild is silently ignored and the developer
  // debugs a stale addon.
  const source = join(staging, 'libhsm_agent_bindings.dylib');
  writeFileSync(source, 'v2');
  const future = new Date(Date.now() + 10_000);
  utimesSync(source, future, future);
  process.env.HSM_AGENT_ADDON = source;
  assert.equal(readFileSync(resolveAddonPath(), 'utf8'), 'v2');
});

check('an addon already named .node is used as-is', () => {
  const source = join(staging, 'prebuilt.node');
  writeFileSync(source, 'prebuilt');
  process.env.HSM_AGENT_ADDON = source;
  assert.equal(resolveAddonPath(), source);
});

check('the .so and .dll suffixes are staged too, not just .dylib', () => {
  for (const name of ['libhsm_agent_bindings.so', 'hsm_agent_bindings.dll']) {
    const source = join(staging, name);
    writeFileSync(source, name);
    process.env.HSM_AGENT_ADDON = source;
    const staged = resolveAddonPath();
    assert.ok(staged.endsWith('.node'), `${name} -> ${staged}`);
    assert.ok(existsSync(staged));
  }
});

if (previous === undefined) delete process.env.HSM_AGENT_ADDON;
else process.env.HSM_AGENT_ADDON = previous;

if (failures > 0) {
  console.error(`${failures} failing`);
  process.exit(1);
}
console.log('resolver-smoke: all green');
