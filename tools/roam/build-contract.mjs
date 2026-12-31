// Pi 1.12 exposes the terminal ID publicly, but keeps the attachment
// contract and VT decoder in the plugin. Compile those exact sources.
import { build } from "esbuild";
import { fileURLToPath } from "node:url";
const root = new URL(
  "../../../../plugins/terminals/",
  import.meta.resolve("@earendil-works/pi-roam/v1"),
);
await build({
  stdin: {
    contents:
      'export { Terminals } from "./own.ts"; export { Ghostty, VtTerminal } from "./ghostty.ts";',
    resolveDir: fileURLToPath(root),
    loader: "ts",
  },
  packages: "external",
  bundle: true,
  platform: "node",
  format: "esm",
  outfile: fileURLToPath(new URL("./build/terminal-contract.mjs", import.meta.url)),
});
