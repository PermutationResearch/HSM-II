import { execFileSync } from 'node:child_process';
import { createReadStream } from 'node:fs';
import { lstat, realpath, readlink, stat } from 'node:fs/promises';
import { join, relative } from 'node:path';
import { createHash } from 'node:crypto';

function git(root, args, env) {
  return execFileSync('/usr/bin/git', ['-C', root, ...args],
    { env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 10000, maxBuffer: 16 * 1024 * 1024 });
}

function requiredRepository(path) {
  const error = new Error(`Required repository is missing or uninitialized: ${path}`);
  error.code = 'EXECUTION_INPUT_REPOSITORY_MISSING';
  return error;
}

export async function inputHashes(root, inputs) {
  const hashes = Object.create(null);
  for (const input of inputs) {
    const entry = typeof input === 'string' ? { path: input, kind: 'file' } : input;
    const hash = createHash('sha256').update(JSON.stringify(entry));
    if (entry.kind === 'file' || entry.kind === 'symlink_file') {
      for await (const chunk of createReadStream(join(root, entry.kind === 'file' ? entry.path : entry.targetPath))) hash.update(chunk);
    }
    hashes[entry.path] = hash.digest('hex');
  }
  return hashes;
}

export async function workspaceInputs(root, env) {
  const inputs = [];
  const rootReal = await realpath(root);
  const visitRepo = async (repository, depth = 0) => {
    if (depth > 16) throw new Error('Repository nesting exceeds input inventory bound');
    const tracked = new Map();
    for (const record of git(repository, ['ls-files', '--stage', '-z'], env).split('\0').filter(Boolean)) {
      const match = record.match(/^(\d+) ([a-f0-9]+) (\d+)\t([\s\S]+)$/);
      if (!match || match[3] !== '0') throw new Error('Unmerged or unrecognized index entry');
      tracked.set(match[4], { mode: match[1], indexCommit: match[2] });
    }
    const names = new Set([...tracked.keys(), ...git(repository, ['ls-files', '--others', '--exclude-standard', '-z'], env)
      .split('\0').filter(Boolean).map(name => name.replace(/\/$/, ''))]);
    for (const optional of ['.cargo/config', '.cargo/config.toml', 'rust-toolchain', 'rust-toolchain.toml']) {
      try { await lstat(join(repository, optional)); names.add(optional); } catch (error) { if (error.code !== 'ENOENT') throw error; }
    }
    for (const name of [...names].sort()) {
      const absolute = join(repository, name), path = relative(rootReal, absolute);
      const index = tracked.get(name);
      let info;
      try { info = await lstat(absolute); }
      catch (error) { if (index?.mode === '160000') throw requiredRepository(path); throw error; }
      if (index?.mode === '160000' || info.isDirectory()) {
        // Separate agent checkouts are not compiled inputs of this checkout.
        if (!index && path.startsWith('.codex-worktrees/')) {
          inputs.push({ path, kind: 'outside_authority', reason: 'Separate agent worktree; not admitted as compilation input' });
          continue;
        }
        let actualRoot, head;
        try {
          actualRoot = await realpath(git(absolute, ['rev-parse', '--show-toplevel'], env).trim());
        } catch { throw requiredRepository(path); }
        if (actualRoot !== await realpath(absolute)) throw requiredRepository(path);
        try { head = git(absolute, ['rev-parse', '--verify', '--quiet', 'HEAD'], env).trim(); }
        catch (error) {
          if (!index && error.status === 1) head = 'unborn';
          else throw requiredRepository(path);
        }
        inputs.push({ path, kind: index?.mode === '160000' ? 'gitlink' : 'nested_repository',
          ...(index?.mode === '160000' ? { indexCommit: index.indexCommit } : {}), head });
        await visitRepo(actualRoot, depth + 1);
      } else if (info.isSymbolicLink()) {
        const target = await readlink(absolute), resolved = await realpath(absolute);
        const targetPath = relative(rootReal, resolved);
        if (targetPath === '..' || targetPath.startsWith('../') || targetPath.startsWith('.codex-worktrees/')) {
          throw new Error(`Symlink target is outside admitted repository authority: ${path}`);
        }
        const targetInfo = await stat(resolved);
        if (targetInfo.isDirectory()) {
          const targetRepo = git(resolved, ['rev-parse', '--show-toplevel'], env).trim();
          const ignored = git(targetRepo, ['ls-files', '--others', '--ignored', '--exclude-standard', '-z', '--', relative(targetRepo, resolved) || '.'], env);
          if (ignored) throw new Error(`Directory symlink has unadmitted ignored target inputs: ${path}`);
          inputs.push({ path, kind: 'symlink_directory', target, targetPath, targetAdmission: 'repository_inventory' });
        } else if (targetInfo.isFile()) inputs.push({ path, kind: 'symlink_file', target, targetPath });
        else throw new Error(`Unsupported symlink target type: ${path}`);
      } else if (info.isFile()) inputs.push({ path, kind: 'file', mode: info.mode & 0o777 });
      else throw new Error(`Unsupported repository input type: ${path}`);
    }
  };
  await visitRepo(rootReal);
  return inputs.sort((a, b) => a.path.localeCompare(b.path));
}
