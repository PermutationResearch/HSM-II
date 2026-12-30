// Match the agent's browser choices while keeping all test profiles disposable.
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

function program(name) {
  const result = spawnSync("which", [name], { encoding: "utf8" });
  return result.status === 0 ? result.stdout.trim() : undefined;
}

const app = (name) => `/Applications/${name}.app/Contents/MacOS/${name}`;
// Branded Chrome ignores --load-extension. Use Chromium for the relay.
export const chromium =
  process.env.CHROMIUM_BIN ||
  program("chromium") ||
  program("chromium-browser") ||
  (existsSync(app("Chromium")) && app("Chromium"));

export function chrome() {
  const path =
    process.env.CHROME_BIN ||
    chromium ||
    program("google-chrome") ||
    program("google-chrome-stable") ||
    (existsSync(app("Google Chrome")) && app("Google Chrome"));
  if (!path) throw new Error("Install Chrome or Chromium, or set CHROME_BIN");
  return path;
}

export async function launch(t, executable, args, env = process.env) {
  const child = spawn(executable, args, { stdio: "ignore", env });
  await once(child, "spawn");
  // A missing program or an early exit must never hang the test's cleanup.
  t.after(async () => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    const closed = once(child, "exit");
    child.kill();
    await closed;
  });
  return child;
}

export async function debugPort(child, profile) {
  const file = join(profile, "DevToolsActivePort");
  for (let i = 0; i < 100; i++) {
    if (child.exitCode !== null || child.signalCode !== null)
      throw new Error(
        `Browser exited before opening a port (${child.exitCode ?? child.signalCode})`,
      );
    if (existsSync(file)) {
      const port = readFileSync(file, "utf8").split("\n")[0];
      if (/^\d+$/.test(port)) return port;
    }
    await wait(100);
  }
  throw new Error(`Browser did not publish a debugging port in ${file}`);
}

/** A second browser stands in for the one the person already has open. */
export async function attachedPort(t, url = "about:blank", title) {
  const profile = realpathSync(mkdtempSync(join(homedir(), ".theirs-")));
  try {
    const child = await launch(t, chrome(), [
      "--headless=new",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "--use-mock-keychain",
      "--no-first-run",
      url,
    ]);
    const port = await debugPort(child, profile);
    if (!title) return port;
    // Chrome announces its port before the first page has finished navigating.
    for (let i = 0; i < 100; i++) {
      const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      if (pages.some((page) => page.type === "page" && page.title === title)) return port;
      await wait(100);
    }
    throw new Error(`Browser did not load ${title} at ${url}`);
  } finally {
    // Node runs after hooks in registration order. Stop Chrome before removing its profile.
    t.after(() => rmSync(profile, { recursive: true, force: true, maxRetries: 5 }));
  }
}

export const x11 = { skip: process.platform === "darwin" && "requires an X11 browser and Xvfb" };
