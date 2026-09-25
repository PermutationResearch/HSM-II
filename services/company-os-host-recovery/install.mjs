#!/usr/bin/env node

import { randomBytes } from "node:crypto";
import { chmod, mkdir, readFile, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const moduleDir = dirname(fileURLToPath(import.meta.url));
const repositoryRoot = resolve(moduleDir, "../..");
const label = "com.companyos.host-recovery";
const recoveryPort = process.env.HSM_COMPANY_OS_RECOVERY_PORT ?? "3070";
const authHome = process.env.HSM_COMPANY_OS_AUTH_HOME?.trim() || join(homedir(), ".hsmii");
const tokenFile = process.env.HSM_COMPANY_OS_RECOVERY_TOKEN_FILE?.trim() || join(authHome, "company-os-recovery.bearer");
const launchAgents = join(homedir(), "Library", "LaunchAgents");
const plistPath = join(launchAgents, `${label}.plist`);
const logPath = process.env.HSM_COMPANY_OS_RECOVERY_LOG?.trim() || join(authHome, "company-os-host-recovery.log");
const unpublishedMigrations = process.env.HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS?.trim() || "";

if (unpublishedMigrations && !/^\d{14}(,\d{14})*$/.test(unpublishedMigrations)) {
  throw new Error(
    "HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS must be an exact comma-separated list of 14-digit migration versions",
  );
}

function xml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");
}

function plist() {
  const node = process.execPath;
  const server = join(moduleDir, "server.mjs");
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>${xml(label)}</string>
  <key>ProgramArguments</key><array>
    <string>${xml(node)}</string>
    <string>${xml(server)}</string>
  </array>
  <key>WorkingDirectory</key><string>${xml(repositoryRoot)}</string>
  <key>EnvironmentVariables</key><dict>
    <key>HSM_COMPANY_OS_RECOVERY_REPO</key><string>${xml(repositoryRoot)}</string>
    <key>HSM_COMPANY_OS_RECOVERY_PORT</key><string>${xml(recoveryPort)}</string>
    <key>HSM_COMPANY_OS_RECOVERY_TOKEN_FILE</key><string>${xml(tokenFile)}</string>
    <key>HSM_COMPANY_OS_RECOVERY_LOG</key><string>${xml(logPath)}</string>
    <key>HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS</key><string>${xml(unpublishedMigrations)}</string>
    <key>PATH</key><string>/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Background</string>
  <key>ThrottleInterval</key><integer>5</integer>
  <key>StandardOutPath</key><string>${xml(logPath)}</string>
  <key>StandardErrorPath</key><string>${xml(logPath)}</string>
</dict></plist>
`;
}

async function ensureToken() {
  await mkdir(dirname(tokenFile), { recursive: true, mode: 0o700 });
  try {
    const existing = (await readFile(tokenFile, "utf8")).trim();
    if (!existing) throw new Error("empty token");
  } catch {
    await writeFile(tokenFile, `${randomBytes(32).toString("base64url")}\n`, { mode: 0o600 });
  }
  await chmod(tokenFile, 0o600);
}

function launchctl(args, allowFailure = false) {
  try {
    execFileSync("/bin/launchctl", args, { stdio: allowFailure ? "ignore" : "inherit" });
  } catch (error) {
    if (!allowFailure) throw error;
  }
}

function delay(milliseconds) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, milliseconds));
}

async function bootstrapLaunchAgent(domain) {
  let lastError;
  for (const waitMs of [0, 500, 1_500, 3_000]) {
    if (waitMs) await delay(waitMs);
    try {
      launchctl(["bootstrap", domain, plistPath]);
      return;
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}

function configureServe() {
  execFileSync(
    "tailscale",
    ["serve", "--yes", "--bg", `--https=${recoveryPort}`, `http://127.0.0.1:${recoveryPort}`],
    { stdio: "inherit", timeout: 10_000, killSignal: "SIGTERM" },
  );
}

async function main() {
  const configureTailnetServe = process.argv.includes("--configure-serve");
  await ensureToken();
  await mkdir(launchAgents, { recursive: true, mode: 0o700 });
  await mkdir(dirname(logPath), { recursive: true, mode: 0o700 });
  await writeFile(plistPath, plist(), { mode: 0o600 });

  const uid = typeof process.getuid === "function" ? process.getuid() : undefined;
  if (!uid) throw new Error("host recovery installation requires a macOS user session");
  const domain = `gui/${uid}`;
  launchctl(["bootout", `${domain}/${label}`], true);
  await bootstrapLaunchAgent(domain);
  launchctl(["kickstart", "-k", `${domain}/${label}`]);

  let serveConfigured = false;
  if (configureTailnetServe) {
    try {
      configureServe();
      serveConfigured = true;
    } catch (error) {
      process.stderr.write(
        `LaunchAgent installed, but Tailscale Serve was not updated: ${String(error)}\n` +
        "Enable Serve for this tailnet, then run the printed command once.\n",
      );
    }
  }

  process.stdout.write([
    "Company OS host recovery installed.",
    `Recovery URL: https://arnauds-macbook-air.tailef449a.ts.net:${recoveryPort}`,
    `Token file: ${tokenFile}`,
    `LaunchAgent: ${plistPath}`,
    serveConfigured
      ? "Tailscale Serve: configured for the recovery port; verify with `tailscale serve status`."
      : `Tailscale Serve: run once with ` +
        `tailscale serve --yes --bg --https=${recoveryPort} http://127.0.0.1:${recoveryPort}`,
    unpublishedMigrations
      ? `Private migration allowlist persisted: ${unpublishedMigrations}`
      : "Private migration allowlist: not configured",
    "Add the token file contents to Muse's dedicated recovery credential store; never put it in chat.",
  ].join("\n") + "\n");
}

main().catch((error) => {
  process.stderr.write(`company-os-host-recovery install failed: ${String(error)}\n`);
  process.exitCode = 1;
});
