// Playwright for the market-desk browser tests, wherever they run (2026-11-08). This folder has no playwright of its
// own, and the Playwright browser download is often absent, so: load playwright from PLAYWRIGHT_PACKAGE_PATH, this
// folder, or the console app's install (where the research browser tests already find it); launch Playwright's
// Chromium when it is installed, else system Chrome. PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, PLAYWRIGHT_CHROME_PATH and
// CHROME_BIN still choose the browser explicitly.
import { createRequire } from 'node:module';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const CANDIDATES = [process.env.PLAYWRIGHT_PACKAGE_PATH, 'playwright', fileURLToPath(new URL('../../company-console/node_modules/playwright/index.js', import.meta.url))].filter(Boolean);
const SYSTEM = ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/Applications/Chromium.app/Contents/MacOS/Chromium', '/usr/bin/google-chrome', '/usr/bin/chromium'];

function load() {
  const errors = [];
  for (const spec of CANDIDATES) { try { return require(spec); } catch (e) { errors.push(`${spec}: ${e.code ?? e.message}`); } }
  throw new Error(`playwright not found (${errors.join('; ')}); install it or set PLAYWRIGHT_PACKAGE_PATH`);
}
const playwright = load();
export const { chromium } = playwright;

/** Launch options with a browser that exists: an explicit path, Playwright's own Chromium, or system Chrome. */
export function launchOptions(options = {}) {
  if (options.executablePath) return options;
  const explicit = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.PLAYWRIGHT_CHROME_PATH || process.env.CHROME_BIN;
  let bundled = null;
  try { bundled = chromium.executablePath(); } catch { bundled = null; }
  const executablePath = explicit || (bundled && existsSync(bundled) ? null : SYSTEM.find(p => existsSync(p)) ?? null);
  return { ...options, ...(executablePath ? { executablePath } : {}) };
}
