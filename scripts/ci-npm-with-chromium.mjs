// Probe the locked browser while npm unpacks the wallet tree. The workspace
// install must finish and match both probed packages before publishing a path.
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const { packages } = JSON.parse(readFileSync("package-lock.json", "utf8"));
const core = packages["node_modules/playwright-core"];
const playwright = packages["node_modules/playwright"];
if (
  !/^\d+\.\d+\.\d+$/.test(core?.version) ||
  !/^sha512-[A-Za-z0-9+/]{86}==$/.test(core.integrity) ||
  core.dependencies
)
  throw Error("Missing standalone locked Playwright core");
if (
  playwright?.version !== core.version ||
  playwright.dependencies?.["playwright-core"] !== core.version ||
  !/^sha512-[A-Za-z0-9+/]{86}==$/.test(playwright.integrity)
)
  throw Error("Missing matching locked Playwright");
if (!process.env.PLAYWRIGHT_BROWSERS_PATH?.startsWith("/"))
  throw Error("Both installs need the same absolute Playwright browser directory");

function run(cwd, command, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, stdio: "inherit" });
    child.once("error", reject);
    child.once("close", (status) => resolve(status ?? 1));
  });
}

async function prepareBrowser(cwd) {
  const pkg = {
    name: "ci-playwright",
    version: "1.0.0",
    private: true,
    devDependencies: { playwright: playwright.version },
  };
  writeFileSync(join(cwd, "package.json"), JSON.stringify(pkg));
  writeFileSync(
    join(cwd, "package-lock.json"),
    JSON.stringify({
      lockfileVersion: 3,
      packages: {
        "": pkg,
        "node_modules/playwright": playwright,
        "node_modules/playwright-core": core,
        "node_modules/fsevents": packages["node_modules/fsevents"],
      },
    }),
  );
  const install = await run(cwd, "npm", ["ci"]);
  if (install !== 0) return install;
  const download = await run(cwd, process.execPath, [
    "node_modules/playwright-core/cli.js",
    "install",
    "chromium",
  ]);
  if (download !== 0) return download;
  return run(cwd, process.execPath, [
    fileURLToPath(new URL("./ci-ensure-chromium.mjs", import.meta.url)),
  ]);
}

const executable = (cwd) =>
  createRequire(join(cwd, "package.json"))("playwright").chromium.executablePath();

async function setup(scratch) {
  // Resolve the probe while npm is still unpacking the workspace. Keep the
  // workspace lookup after both frozen installs and both byte comparisons.
  let probed;
  const results = await Promise.allSettled([
    run(process.cwd(), "npm", ["ci"]),
    prepareBrowser(scratch).then((status) => {
      if (status === 0) probed = executable(scratch);
      return status;
    }),
  ]);
  for (const result of results) {
    if (result.status === "rejected") throw result.reason;
    if (result.value !== 0) return result.value;
  }
  for (const name of ["playwright", "playwright-core"]) {
    const dir = join("node_modules", name);
    if ((await run(process.cwd(), "diff", ["-qr", dir, join(scratch, dir)])) !== 0)
      throw Error(`Installed ${name} differs from the browser probe`);
  }
  const installed = executable(process.cwd());
  if (installed !== probed) throw Error("Chromium executable changed after verification");
  process.send?.(installed);
  return 0;
}

const scratch = mkdtempSync(join(tmpdir(), "ci-playwright-"));
try {
  process.exitCode = await setup(scratch);
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
