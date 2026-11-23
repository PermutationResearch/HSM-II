// Whether a module is the program Node was started with. Comparing import.meta.url with process.argv[1] directly
// fails when the path goes through a symlink (macOS temp folders, some home folders): Node resolves the module's own
// address to the real path, and argv keeps the path as typed. On 2026-11-18 that made a server started from such a
// path exit at once, silently, without serving.
import { realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export function isMain(meta) {
  try { return Boolean(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(meta.url)); } catch { return false; }
}
