// Supported entry point for the Node binding (bead hsm-nanocodex-bindings-e5n).
//
// This is a thin wrapper, not a second runtime: it forwards to the native
// AgentSession and does exactly one thing of its own — make the turn callback
// total.
//
// Why that matters: napi converts the callback's return value on the JS thread.
// If the callback throws, an exception is pending, the conversion fails, and
// napi raises FATAL ERROR, which aborts the entire Node process. A user
// callback that throws must fail one turn, not take the host down. So the
// exception is caught here, before it can reach napi, and travels to Rust as
// data.

import { createRequire } from 'node:module';
import { copyFileSync, existsSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';

const require = createRequire(import.meta.url);

/**
 * Wraps a user turn callback so it can never throw across the napi boundary.
 * Returns the envelope `decode_turn_envelope` expects on the Rust side.
 */
export function totalCallback(fn) {
  return (instruction) => {
    try {
      const value = fn(instruction);
      if (value && typeof value.then === 'function') {
        // A promise cannot be awaited here: the kernel is blocking a worker on
        // this reply, and resolving it would need this same thread. Fail loudly
        // rather than hand back "[object Promise]".
        return JSON.stringify({
          ok: false,
          error: 'the turn callback must be synchronous; it returned a promise',
        });
      }
      return JSON.stringify({ ok: true, value: String(value) });
    } catch (error) {
      return JSON.stringify({
        ok: false,
        error: String((error && error.message) || error),
      });
    }
  };
}

/**
 * Native library filename cargo emits for this platform.
 *
 * Node will only `require` a file named `*.node`, while cargo emits
 * `lib<name>.dylib` / `lib<name>.so` / `<name>.dll`. That mismatch is the whole
 * reason this resolver exists: the addon has to be presented to Node under a
 * name cargo never produces.
 */
function cargoLibraryName() {
  switch (process.platform) {
    case 'darwin':
      return 'libhsm_agent_bindings.dylib';
    case 'win32':
      return 'hsm_agent_bindings.dll';
    default:
      // Linux and the other ELF platforms.
      return 'libhsm_agent_bindings.so';
  }
}

/**
 * Where to look for the built addon, in priority order.
 *
 * `HSM_AGENT_ADDON` wins outright so a packaged consumer can point at a
 * prebuilt addon without this file guessing. Otherwise release is preferred
 * over debug: a consumer that has built both wants the optimised one, and a
 * developer running only `cargo build` still gets a hit from debug.
 */
function addonCandidates() {
  const explicit = process.env.HSM_AGENT_ADDON;
  if (explicit) return [explicit];
  const repoRoot = resolve(import.meta.dirname, '../..');
  const library = cargoLibraryName();
  return [
    join(repoRoot, 'target/release', library),
    join(repoRoot, 'target/debug', library),
  ];
}

/**
 * Resolve the addon and present it to Node under a `.node` name.
 *
 * The staged copy sits beside the library rather than in a temp directory so
 * it is not re-copied on every process start, and it is refreshed whenever the
 * source library is newer — otherwise a rebuild would be silently ignored and
 * a developer would debug a stale addon.
 */
export function resolveAddonPath() {
  const candidates = addonCandidates();
  const source = candidates.find((candidate) => existsSync(candidate));
  if (!source) {
    throw new Error(
      `no built agent addon found. Looked for: ${candidates.join(', ')}. ` +
        'Build it with `cargo build --features node` (add --release for the ' +
        'release path), or set HSM_AGENT_ADDON to a prebuilt addon.',
    );
  }
  if (source.endsWith('.node')) return source;

  const staged = `${source.replace(/\.(dylib|so|dll)$/, '')}.node`;
  const stale =
    !existsSync(staged) || statSync(staged).mtimeMs < statSync(source).mtimeMs;
  if (stale) copyFileSync(source, staged);
  return staged;
}

/**
 * Opens an agent session driven by `callback`.
 *
 * `addonPath` is optional: omit it and the addon is resolved for this platform
 * and build profile. It is still accepted so a caller that has already staged
 * an addon — the smoke test does — keeps working unchanged.
 */
export function openAgentSession(addonPath, callback) {
  // Single-argument form: openAgentSession(callback).
  if (typeof addonPath === 'function' && callback === undefined) {
    callback = addonPath;
    addonPath = undefined;
  }
  const { AgentSession } = require(addonPath ?? resolveAddonPath());
  return new AgentSession(totalCallback(callback));
}
