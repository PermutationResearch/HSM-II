// Which code produced a trace or an eval (owner, 2026-11-10): a SHA-256 over the research package's runtime files
// (paths and bytes, sorted), the git commit they sit on and whether they differ from it. Recorded with every turn trace
// and every routing-eval report, so a token or accuracy figure names the exact code it measured, committed or not.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync } from 'node:child_process';

export const PACKAGE = dirname(dirname(fileURLToPath(import.meta.url)));
export const CODE_DIRS = Object.freeze(['core', 'eval', 'latency', 'learning', 'memory', 'playbooks', 'schemas', 'sources', 'ui']);

function files(dir) {
  let out = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name.startsWith('.') || e.name === 'node_modules') continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) out = out.concat(files(p)); else if (e.isFile()) out.push(p);
  }
  return out;
}

/** The fingerprint of the research package at `root`: { tree_sha256, files, git_head, dirty }. */
export function codeVersion(root = PACKAGE, dirs = CODE_DIRS) {
  const list = dirs.flatMap(d => { try { return files(join(root, d)); } catch { return []; } }).map(p => relative(root, p)).sort();
  const hash = createHash('sha256');
  for (const rel of list) hash.update(`${rel}\0`).update(readFileSync(join(root, rel))).update('\0');
  const git = args => { try { return execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], timeout: 5000 }).trim(); } catch { return null; } };
  const head = git(['rev-parse', 'HEAD']), status = head ? git(['status', '--porcelain', '--', ...dirs]) : null;
  return { tree_sha256: hash.digest('hex'), files: list.length, git_head: head, dirty: status == null ? null : status.length > 0 };
}
