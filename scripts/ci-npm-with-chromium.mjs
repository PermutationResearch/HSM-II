// Market Desk spends most of the setup window extracting its wallet dependencies.
// Start Playwright from the same frozen standalone core package while npm ci runs.
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const { packages } = JSON.parse(readFileSync("package-lock.json", "utf8"));
const core = packages["node_modules/playwright-core"];
const browser = packages["node_modules/playwright"];
if (
  !/^\d+\.\d+\.\d+$/.test(core?.version) ||
  !/^sha512-[A-Za-z0-9+/]{86}==$/.test(core.integrity) ||
  core.dependencies ||
  browser?.dependencies?.["playwright-core"] !== core.version ||
  packages["node_modules/playwright/node_modules/playwright-core"]
)
  throw Error("Missing standalone locked Playwright core");

function run(cwd, command, args, env = process.env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, env, stdio: "inherit" });
    child.once("error", reject);
    child.once("close", (status) => resolve(status ?? 1));
  });
}
async function prefetch() {
  const cwd = mkdtempSync(join(tmpdir(), "ci-playwright-"));
  try {
    const pkg = {
      name: "ci-playwright",
      version: "1.0.0",
      private: true,
      devDependencies: { "playwright-core": core.version },
    };
    writeFileSync(join(cwd, "package.json"), JSON.stringify(pkg));
    writeFileSync(
      join(cwd, "package-lock.json"),
      JSON.stringify({
        lockfileVersion: 3,
        packages: { "": pkg, "node_modules/playwright-core": core },
      }),
    );
    const result = await run(cwd, "npm", ["ci"]);
    if (result !== 0) return result;
    // Only zip files belong in shared memory. Keep lifecycle scripts and
    // browser launches on the runner's usual executable temporary volume.
    const scratch = process.env.CI_MARKET_DOWNLOAD_DIR;
    const installed = await run(
      cwd,
      process.execPath,
      ["node_modules/playwright-core/cli.js", "install", "chromium"],
      scratch ? { ...process.env, TMPDIR: scratch } : process.env,
    );
    if (installed !== 0) return installed;
    // Use the same locked core and browser directory while npm is still
    // extracting wallet dependencies. Both browser launches must succeed.
    return await run(cwd, process.execPath, [
      fileURLToPath(new URL("./ci-ensure-chromium.mjs", import.meta.url)),
      "--locked-core",
    ]);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

// Link repeated copies of the same locked wallet libraries. The standalone
// Playwright probe and the renderer retain their regular install layout.
const results = await Promise.allSettled([
  run(process.cwd(), "npm", ["ci"], { ...process.env, npm_config_install_strategy: "linked" }),
  prefetch(),
]);
for (const result of results) {
  if (result.status === "rejected") throw result.reason;
  if (result.value !== 0) {
    process.exitCode = result.value;
    break;
  }
}
