import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

// Next's route tracing can exclude runtime files when node_modules resolves
// outside the app through a symlink. Ship its runtime package as a complete
// package so bare next/* imports never fall back to a build-machine install.
export function copyNextRuntime(appRoot, standaloneRoot) {
  const require = createRequire(path.join(appRoot, "package.json"));
  const source = fs.realpathSync(path.dirname(require.resolve("next/package.json")));
  const destination = path.join(standaloneRoot, "node_modules", "next");
  fs.rmSync(destination, { recursive: true, force: true });
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.cpSync(source, destination, { recursive: true, dereference: true });
}
