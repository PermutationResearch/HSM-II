import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";

const consoleRoot = new URL("../", import.meta.url);
const sourceExtensions = [".ts", ".tsx", ".mjs", ".js"];

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "server-only") {
      return { url: "data:text/javascript,export {};", shortCircuit: true };
    }
    const isAlias = specifier.startsWith("@/");
    const isRelative = specifier.startsWith("./") || specifier.startsWith("../");
    if (!isAlias && !isRelative) {
      return nextResolve(specifier, context);
    }

    if (isRelative && !context.parentURL) {
      return nextResolve(specifier, context);
    }

    const target = isAlias
      ? new URL(specifier.slice(2), consoleRoot)
      : new URL(specifier, context.parentURL);
    const candidates = extname(target.pathname)
      ? [target]
      : sourceExtensions.map((extension) => new URL(`${target.href}${extension}`));
    const resolved = candidates.find((candidate) => existsSync(fileURLToPath(candidate)));

    return nextResolve(resolved?.href ?? specifier, context);
  },
});
