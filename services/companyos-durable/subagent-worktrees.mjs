import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { mkdir, realpath } from "node:fs/promises";
import { resolve, join } from "node:path";
import { createHash } from "node:crypto";
const exec = promisify(execFile);
export function createWorktreeManager({ cwd, directory }) {
  const base = resolve(directory);
  const git = async (...args) => (await exec("git", ["-C", cwd, ...args])).stdout.trim();
  return { async ensure(id) {
    await mkdir(base, { recursive: true });
    const canonicalBase = await realpath(base);
    const root = await git("rev-parse", "--show-toplevel");
    if (canonicalBase === root || canonicalBase.startsWith(`${root}/`)) throw new Error("Subagent worktree directory must be outside the checkout");
    const key = createHash("sha256").update(id).digest("hex").slice(0, 24);
    const path = join(canonicalBase, key), branch = `codex/subagent-${key}`;
    const entries = (await git("worktree", "list", "--porcelain")).split("\n\n");
    const existing = entries.find(entry => entry.split("\n").includes(`worktree ${path}`));
    if (existing) {
      if (!existing.split("\n").includes(`branch refs/heads/${branch}`)) throw new Error("Worktree ownership mismatch");
      return { path, branch };
    }
    await mkdir(base, { recursive: true });
    await git("worktree", "add", "-b", branch, path, "HEAD");
    return { path, branch };
  } };
}
