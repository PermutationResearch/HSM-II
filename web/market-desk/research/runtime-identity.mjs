// The package fingerprint cannot see the host's context builder, gates or tool adapters.
// Capture both at process startup; these settings are also used by the running workspace.
import {createHash} from 'node:crypto';
import {readdirSync, readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {codeVersion} from '../../research/learning/code-version.mjs';
import {turnBudgetMs} from '../../research/latency/turn-budget.mjs';
import {episodeContextMode} from '../../research/learning/context-mode.mjs';

export function workspaceSettings(env = process.env, nodeVersion = process.versions.node) {
  return {node_version: nodeVersion, turn_budget_ms: turnBudgetMs(env), episode_context_mode:episodeContextMode(env.RESEARCH_EPISODE_CONTEXT_MODE),
    memory_wait_ms: Number(env.RESEARCH_MEMORY_WAIT_MS) || 25000,
    handoff_fraction: Number(env.RESEARCH_HANDOFF_FRACTION) || 0.6,
    handoff_tokens: Number(env.RESEARCH_HANDOFF_TOKENS) || 150000};
}

export function workspaceCodeVersion({hostRoot = fileURLToPath(new URL('..', import.meta.url)),
  packageRoot = fileURLToPath(new URL('../../research', import.meta.url)), env = process.env, nodeVersion = process.versions.node} = {}) {
  const paths = [];
  function collect(dir, recursive) {
    for (const entry of readdirSync(join(hostRoot, dir), {withFileTypes: true})) {
      const path = join(dir, entry.name);
      if (recursive && entry.isDirectory() && !entry.name.startsWith('.') && entry.name !== 'node_modules') collect(path, true);
      else if (entry.isFile() && /\.(mjs|py)$/.test(entry.name)) paths.push(path);
    }
  }
  collect('', false); collect('research', true);
  const hash = createHash('sha256');
  for (const path of paths.sort()) hash.update(path + '\0').update(readFileSync(join(hostRoot, path))).update('\0');
  return {...codeVersion(packageRoot), host: {tree_sha256: hash.digest('hex'), files: paths.length}, settings: workspaceSettings(env, nodeVersion)};
}
