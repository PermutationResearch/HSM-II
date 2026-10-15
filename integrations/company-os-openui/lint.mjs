import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const here = path.dirname(fileURLToPath(import.meta.url));
const consoleRoot = path.resolve(here, "../../web/company-console");
const sources = ["build.mjs", "catalog.mjs", "schemas.mjs", "library.mjs", "renderer.mjs", "validate.mjs", "lint.mjs", "pipeline.mjs", "pipeline-layout.mjs", "memory-tree.mjs", "chart.mjs", "figure.mjs", "figure-layout.mjs", "test/build.test.mjs", "test/visual.test.mjs", "test/pipeline.test.mjs", "test/memory-tree.test.mjs", "test/chart.test.mjs", "test/figure.test.mjs"].map(name => path.join(here, name));
const result = spawnSync(process.execPath, [path.join(consoleRoot, "node_modules/oxlint/bin/oxlint"), "--config", path.join(consoleRoot, "oxlint.config.mjs"), ...sources], {
  cwd: consoleRoot,
  env: { ...process.env, NODE_OPTIONS: "--experimental-strip-types --disable-warning=ExperimentalWarning" },
  stdio: "inherit",
});
if (result.error) throw result.error;
process.exit(result.status ?? 1);
