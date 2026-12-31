// Produce a relocatable app payload. Never ship the test server or a profile.
import "./build-contract.mjs";
import { build } from "esbuild";
import { copyFile, mkdir } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const outdir = process.argv[2] || join(import.meta.dirname, "build/roam");
const ghostty = new URL(
  "../../../../plugins/terminals/vendor/ghostty/",
  import.meta.resolve("@earendil-works/pi-roam/v1"),
);
await mkdir(outdir, { recursive: true });
await build({
  absWorkingDir: import.meta.dirname,
  entryPoints: ["adapter.mjs", "pair.mjs", "bridge.mjs", "configure.mjs", "native.mjs"],
  outdir,
  external: ["./bridge.mjs", "./adapter.mjs", "./configure.mjs"],
  platform: "node",
  target: "node26",
  bundle: true,
  format: "esm",
  outExtension: { ".js": ".mjs" },
  legalComments: "eof",
  banner: {
    js: 'import { createRequire as makeRequire } from "node:module"; const require = makeRequire(import.meta.url);',
  },
  define: { BLOOD_ROAM_BUNDLED: "true" },
});
for (const name of ["ghostty-vt.wasm", "LICENSE"]) {
  await copyFile(
    fileURLToPath(new URL(name, ghostty)),
    join(outdir, name === "LICENSE" ? "Ghostty-LICENSE" : name),
  );
}
