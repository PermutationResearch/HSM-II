import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { transform } from "sucrase";

import "./register-tsconfig-paths.mjs";

// Node strips types from `.ts` but cannot parse JSX. PDF templates are `.tsx`
// React trees rendered outside Next, so scripts and tests that load them
// import this hook. Package code is never transformed.
registerHooks({
  load(url, context, nextLoad) {
    if (!url.startsWith("file:") || !url.endsWith(".tsx") || url.includes("/node_modules/")) {
      return nextLoad(url, context);
    }
    const filePath = fileURLToPath(url);
    const { code } = transform(readFileSync(filePath, "utf8"), {
      filePath,
      jsxRuntime: "automatic",
      production: true,
      transforms: ["typescript", "jsx"],
    });
    return { format: "module", shortCircuit: true, source: code };
  },
});
