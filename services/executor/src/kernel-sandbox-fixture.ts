import { mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const NODE_BIN = realpathSync(process.execPath);

export function workspace(): { root: string; entry: string; outside: string } {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "hsm-kernel-ws-")));
  const entry = join(root, "worker.js");
  writeFileSync(entry, "// placeholder worker\n");
  // A secret OUTSIDE the workspace the worker must never read.
  const outsideDir = realpathSync(mkdtempSync(join(tmpdir(), "hsm-kernel-secret-")));
  const outside = join(outsideDir, "secret.txt");
  writeFileSync(outside, "TOP SECRET\n");
  return { root, entry, outside };
}

export function existsSyncFor(path: string): boolean {
  try {
    return realpathSync(path).length > 0;
  } catch {
    return false;
  }
}
