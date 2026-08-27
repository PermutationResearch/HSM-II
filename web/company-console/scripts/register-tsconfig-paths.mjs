import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";

const consoleRoot = new URL("../", import.meta.url);
const sourceExtensions = [".ts", ".tsx", ".mjs", ".js"];

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (!specifier.startsWith("@/")) {
      return nextResolve(specifier, context);
    }

    const target = new URL(specifier.slice(2), consoleRoot);
    const candidates = extname(target.pathname)
      ? [target]
      : sourceExtensions.map((extension) => new URL(`${target.href}${extension}`));
    const resolved = candidates.find((candidate) => existsSync(fileURLToPath(candidate)));

    return nextResolve(resolved?.href ?? specifier, context);
  },
});
