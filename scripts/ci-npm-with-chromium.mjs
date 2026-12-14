// Market Desk spends most of the setup window extracting its wallet dependencies.
// Start Playwright from the same frozen standalone core package while npm ci runs.
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const core = JSON.parse(readFileSync("package-lock.json", "utf8")).packages[
  "node_modules/playwright-core"
];
if (
  !/^\d+\.\d+\.\d+$/.test(core?.version) ||
  !/^sha512-[A-Za-z0-9+/]{86}==$/.test(core.integrity) ||
  core.dependencies
)
  throw Error("Missing standalone locked Playwright core");

function run(cwd, command, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, stdio: "inherit" });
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
    return await run(cwd, process.execPath, [
      "node_modules/playwright-core/cli.js",
      "install",
      "chromium",
    ]);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

const results = await Promise.allSettled([run(process.cwd(), "npm", ["ci"]), prefetch()]);
for (const result of results) {
  if (result.status === "rejected") throw result.reason;
  if (result.value !== 0) {
    process.exitCode = result.value;
    break;
  }
}
