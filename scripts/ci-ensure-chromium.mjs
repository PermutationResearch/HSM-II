// Resolve the exact release installed by this suite's frozen package manager.
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { spawnSync } from "node:child_process";
const require = createRequire(resolve("package.json"));
const { chromium } = require("playwright");

async function probe() {
  // The full browser and headless shell use independent temporary profiles.
  // Join both before repairing an installation that either process may be using.
  const results = await Promise.allSettled(
    [{ executablePath: chromium.executablePath() }, {}].map(async (options) => {
      const browser = await chromium.launch({ ...options, headless: true, timeout: 12000 });
      await browser.close();
    }),
  );
  return results.filter((result) => result.status === "rejected").map((result) => result.reason);
}

function install(...args) {
  const child = spawnSync("npx", ["--no-install", "playwright", ...args, "chromium"], {
    stdio: "inherit",
  });
  if (child.error) throw child.error;
  if (child.status !== 0) process.exit(child.status ?? 1);
}

// Install only the missing component. Re-probe after each repair and never retry
// the same installer or treat a launch failure as evidence of a usable cache.
const installed = new Set();
for (;;) {
  const errors = await probe();
  if (!errors.length) break;
  const missing = new Set();
  for (const error of errors) {
    let component;
    if (/executable doesn't exist|Failed to launch.*ENOENT/i.test(error.message))
      component = "install";
    else if (
      process.platform === "linux" &&
      /missing dependencies|error while loading shared libraries/i.test(error.message)
    )
      component = "install-deps";
    if (!component || installed.has(component)) throw error;
    missing.add(component);
  }
  for (const component of missing) {
    installed.add(component);
    install(component);
  }
}
