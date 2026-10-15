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
    // Node's ESM resolver requires the extension, while Next's supported
    // application imports are `next/server` and `next/link`. Keep contract
    // tests able to load the same source without changing production imports.
    if (specifier === "next/server" || specifier === "next/link") {
      return nextResolve(`${specifier}.js`, context);
    }
    const isAlias = specifier.startsWith("@/");
    const isRelative = specifier.startsWith("./") || specifier.startsWith("../");
    if (!isAlias && !isRelative) {
      return nextResolve(specifier, context);
    }

    if (isRelative && !context.parentURL) {
      return nextResolve(specifier, context);
    }
    // Do not rewrite package internals. Some dependencies are CommonJS and
    // pass relative paths through this hook; handing them a file URL changes
    // Node's CJS resolution into a package lookup for `file://…`.
    if (isRelative && context.parentURL?.includes("/node_modules/")) {
      return nextResolve(specifier, context);
    }

    const target = isAlias
      ? new URL(specifier.slice(2), consoleRoot)
      : new URL(specifier, context.parentURL);
    // Dotted module names such as `table.styles` still need a source extension.
    const candidates = sourceExtensions.includes(extname(target.pathname))
      ? [target]
      : sourceExtensions.map((extension) => new URL(`${target.href}${extension}`));
    const resolved = candidates.find((candidate) => existsSync(fileURLToPath(candidate)));

    return nextResolve(resolved?.href ?? specifier, context);
  },
});
