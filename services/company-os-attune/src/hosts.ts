/**
 * Known Electron hosts Attune can attach to, and how to start them with a loopback
 * DevTools endpoint.
 *
 * Launching only ever adds `--remote-debugging-port` to the app's own signed binary. Nothing
 * here unpacks, patches or repacks an application bundle — customisation is applied at
 * runtime and disappears when the app exits.
 */

import { spawn } from "node:child_process";
import { access } from "node:fs/promises";
import { constants } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";

/**
 * A free loopback port for a launched host's DevTools endpoint.
 *
 * The per-host defaults (9333-9336) are guessable, and the endpoint they open is unauthenticated
 * and outlives the sidecar, so a fixed port is a standing invitation for any same-uid process
 * that knows this tool's conventions. Ask the kernel for an ephemeral port instead. There is a
 * benign race between closing the probe socket and the host binding it; a collision surfaces as
 * the usual "no CDP page target appeared" timeout rather than as anything silent.
 */
export function freeLoopbackPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      if (typeof address === "object" && address) {
        const { port } = address;
        probe.close(() => resolve(port));
      } else {
        probe.close(() => reject(new Error("could not obtain a loopback port")));
      }
    });
  });
}

export interface HostDefinition {
  key: string;
  label: string;
  /** Executable candidates, first existing one wins. */
  binaries: string[];
  defaultPort: number;
  /** Hint shown when no binary is found. */
  hint?: string;
}

export const HOSTS: Record<string, HostDefinition> = {
  claude: {
    key: "claude",
    label: "Claude Desktop",
    binaries: [
      "/Applications/Claude.app/Contents/MacOS/Claude",
      `${process.env.HOME ?? ""}/Applications/Claude.app/Contents/MacOS/Claude`,
    ],
    defaultPort: 9333,
  },
  codex: {
    key: "codex",
    label: "Codex Desktop",
    binaries: [
      "/Applications/Codex.app/Contents/MacOS/Codex",
      "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT",
      `${process.env.HOME ?? ""}/Applications/Codex.app/Contents/MacOS/Codex`,
      `${process.env.HOME ?? ""}/Applications/ChatGPT.app/Contents/MacOS/ChatGPT`,
    ],
    defaultPort: 9334,
    hint:
      "Codex Desktop was not found as Codex.app or ChatGPT.app in /Applications or ~/Applications.",
  },
  cursor: {
    key: "cursor",
    label: "Cursor",
    binaries: ["/Applications/Cursor.app/Contents/MacOS/Cursor"],
    defaultPort: 9335,
  },
  "company-console": {
    key: "company-console",
    label: "HSM Company Console (this repo's Electron app)",
    binaries: [],
    defaultPort: 9336,
    hint:
      "Start it yourself with a debug port, e.g. " +
      "ELECTRON_EXTRA_ARGS=--remote-debugging-port=9336 web/company-console-desktop/scripts/run-dev.sh, " +
      "then run attune with --attach.",
  },
};

export async function findBinary(host: HostDefinition): Promise<string | undefined> {
  for (const candidate of host.binaries) {
    if (!candidate) continue;
    try {
      await access(candidate, constants.X_OK);
      return candidate;
    } catch {
      /* try next */
    }
  }
  return undefined;
}

export function resolveHost(key: string): HostDefinition {
  const host = HOSTS[key];
  if (!host) {
    throw new Error(`unknown host "${key}". Known hosts: ${Object.keys(HOSTS).join(", ")}`);
  }
  return host;
}

export interface LaunchResult {
  pid: number;
  binary: string;
  port: number;
}

/**
 * Pid of a running main process for this host's binary, if any. Uses `ps` rather than
 * `pgrep -f`: on macOS the argv of some hardened apps (Claude Desktop among them) is not
 * readable through pgrep's sysctl path, so pgrep misses the main process while `ps` sees it.
 * Matching "binary" or "binary <args>" excludes helper processes, which live under
 * Frameworks/ and never share the main binary path.
 */
export async function findRunningInstance(binary: string): Promise<number | undefined> {
  return new Promise((resolve) => {
    const probe = spawn("ps", ["-axo", "pid=,command="], { stdio: ["ignore", "pipe", "ignore"] });
    let output = "";
    probe.stdout.on("data", (chunk: Buffer) => {
      output += chunk.toString();
    });
    probe.on("error", () => resolve(undefined));
    probe.on("exit", () => {
      for (const line of output.split("\n")) {
        const match = line.match(/^\s*(\d+)\s+(.*)$/);
        if (!match) continue;
        const command = match[2];
        if (command === binary || command.startsWith(`${binary} `)) {
          resolve(Number(match[1]));
          return;
        }
      }
      resolve(undefined);
    });
  });
}

/**
 * Start the host with a loopback DevTools endpoint.
 *
 * An already-running instance will NOT pick up the flag — Electron reads it at startup — so
 * the caller must quit the app first. Launching while it runs would hand the new process off
 * to the existing instance (single-instance lock) and time out 20s later with a misleading
 * "no CDP page target" error, so refuse up front instead. We detach the child so the app
 * outlives the sidecar.
 */
export async function launchHost(host: HostDefinition, port: number): Promise<LaunchResult> {
  const binary = await findBinary(host);
  if (!binary) {
    throw new Error(
      `no executable found for ${host.label}.` + (host.hint ? ` ${host.hint}` : ""),
    );
  }
  const running = await findRunningInstance(binary);
  if (running !== undefined) {
    throw new Error(
      `${host.label} is already running (pid ${running}). A running instance cannot pick up ` +
        `--remote-debugging-port — quit it fully, then run this again. ` +
        `(Check with: ps -axo pid,command | grep -F "${binary}")`,
    );
  }
  // The endpoint this opens is unauthenticated and stays open for the host app's entire
  // remaining life — detaching the sidecar does not close it, because Electron read the flag at
  // startup and we deliberately do not kill the operator's app on Ctrl-C. Say so plainly.
  console.warn(
    `warning: ${host.label} will expose an unauthenticated DevTools endpoint on 127.0.0.1:${port}.\n` +
      `         Any process running as this user can attach to it and read or script that\n` +
      `         renderer — including conversations and session material — until the app is quit.\n` +
      `         Detaching this sidecar does NOT close it. Quit ${host.label} when you are done.`,
  );
  const child = spawn(
    binary,
    [`--remote-debugging-port=${port}`, "--remote-debugging-address=127.0.0.1"],
    { detached: true, stdio: "ignore" },
  );
  child.unref();
  if (typeof child.pid !== "number") {
    throw new Error(`failed to launch ${path.basename(binary)}`);
  }
  return { pid: child.pid, binary, port };
}
