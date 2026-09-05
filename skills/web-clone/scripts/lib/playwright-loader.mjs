import { createRequire } from "node:module";
import path from "node:path";

const skillRequire = createRequire(import.meta.url);
const cwdRequire = createRequire(path.join(process.cwd(), "package.json"));

export function loadPlaywright() {
  const candidates = [
    "playwright",
    process.env.PLAYWRIGHT_MODULE_PATH,
    process.env.CODEX_PLAYWRIGHT_MODULE_PATH,
  ];
  for (const candidate of candidates) {
    if (!candidate) continue;
    try {
      return cwdRequire(candidate);
    } catch {
      try {
        return skillRequire(candidate);
      } catch {
        // Try next candidate.
      }
    }
  }
  throw new Error("Playwright not found. Run `npm install -D playwright` in the clone project, or set PLAYWRIGHT_MODULE_PATH to an installed Playwright package.");
}

export async function launchChromium(chromium) {
  try {
    return await chromium.launch({ headless: true });
  } catch (firstError) {
    try {
      return await chromium.launch({ headless: true, channel: "chrome" });
    } catch {
      throw firstError;
    }
  }
}
