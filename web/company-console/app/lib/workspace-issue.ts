/** Paperclip-style task spec lines for workspace file pointers (relative to company `hsmii_home`). */

export const workspaceFileLine = (path: string) => `Workspace file: ${path}`;

/** Merge `Workspace file: …` lines into spec without duplicating exact lines. */
export function specificationWithWorkspacePaths(spec: string, paths: string[]): string {
  let s = spec.trimEnd();
  for (const p of paths) {
    const line = workspaceFileLine(p);
    if (!s.includes(line)) {
      s += (s ? "\n\n" : "") + line;
    }
  }
  return s;
}

export function truncatePath(p: string, max = 56): string {
  if (p.length <= max) return p;
  return `${p.slice(0, max - 1)}…`;
}
