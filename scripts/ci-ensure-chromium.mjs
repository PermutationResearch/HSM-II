// Resolve the exact release installed by this suite's frozen package manager.
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { spawnSync } from "node:child_process";
const require = createRequire(resolve("package.json"));
const { chromium } = require("playwright");

async function probe() {
  // Await both cleanups before attempting an install or publishing the path.
  const results = await Promise.allSettled(
    [{ executablePath: chromium.executablePath() }, {}].map(async (options) => {
      const browser = await chromium.launch({ ...options, headless: true, timeout: 12000 });
      await browser.close();
    }),
  );
  for (const result of results) if (result.status === "rejected") throw result.reason;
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
  try {
    await probe();
    break;
  } catch (error) {
    let component;
    if (/executable doesn't exist|Failed to launch.*ENOENT/i.test(error.message))
      component = "install";
    else if (
      process.platform === "linux" &&
      /missing dependencies|error while loading shared libraries/i.test(error.message)
    )
      component = "install-deps";
    if (!component || installed.has(component)) throw error;
    installed.add(component);
    install(component);
  }
}
