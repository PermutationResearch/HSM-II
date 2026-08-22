#!/usr/bin/env node
/**
 * company-os-attune — CLI entry point.
 *
 *   company-os-attune hosts
 *   company-os-attune list
 *   company-os-attune targets --port 9333
 *   company-os-attune doctor --host claude
 *   company-os-attune run --host claude --attunement company-os-kanban [--launch]
 */

import path from "node:path";
import { browserVersion, listTargets, waitForEndpoint } from "./cdp.js";
import { CompanyOsReadBridge } from "./bridge.js";
import { resolveBridgeConfig } from "./config.js";
import { HOSTS, findBinary, freeLoopbackPort, launchHost, resolveHost } from "./hosts.js";
import { listAttunements, loadAttunement, resolveAttunementDirectory } from "./manifest.js";
import { OverlayServer, launchOverlayHost } from "./overlay.js";
import { formatReport, listCompanyIds, preflight } from "./preflight.js";
import { AttuneSession } from "./session.js";

const DEFAULT_ROOT =
  process.env.HSM_ATTUNE_ROOT ?? path.resolve(import.meta.dirname, "..", "attunements");

interface Args {
  command: string;
  flags: Record<string, string | boolean>;
}

function parseArgs(argv: string[]): Args {
  const [command = "help", ...rest] = argv;
  const flags: Record<string, string | boolean> = {};
  for (let index = 0; index < rest.length; index += 1) {
    const token = rest[index];
    if (!token.startsWith("--")) continue;
    const key = token.slice(2);
    const next = rest[index + 1];
    if (next && !next.startsWith("--")) {
      flags[key] = next;
      index += 1;
    } else {
      flags[key] = true;
    }
  }
  return { command, flags };
}

function flagString(flags: Args["flags"], key: string): string | undefined {
  const value = flags[key];
  return typeof value === "string" ? value : undefined;
}

function resolvePort(flags: Args["flags"], hostKey?: string): number {
  const explicit = flagString(flags, "port");
  if (explicit) {
    const port = Number(explicit);
    if (!Number.isInteger(port) || port < 1 || port > 65_535) throw new Error(`invalid --port ${explicit}`);
    return port;
  }
  if (hostKey) return resolveHost(hostKey).defaultPort;
  throw new Error("--port is required when --host is not given");
}

const USAGE = `company-os-attune — inject managed Company OS CSS/JS into a local Electron renderer

Commands
  hosts                              list known hosts and whether their binary is present
  list                               list available attunements
  targets  --port <n>                list debuggable page targets on a CDP port
  doctor   [--host <key>] [--port n] check binary, CDP endpoint and Company OS reachability
  run      --attunement <name> [--host <key>] [--port <n>] [--launch] [--no-watch]
  overlay  --attunement <name> [--port <n>] [--no-window] [--no-watch]

Flags
  --host <key>          one of: ${Object.keys(HOSTS).join(", ")}
  --port <n>            CDP port (defaults to the host's port)
  --attunement <name>   attunement directory name under ${DEFAULT_ROOT} (or an explicit path)
  --launch              start the host with --remote-debugging-port (it must not be running)
  --no-watch            apply once and exit-on-signal without live reload
  --no-window           overlay only: serve the page without opening the native panel
  --skip-preflight      start even if the Company OS checks fail (you will get an error card)

--launch opens an unauthenticated DevTools endpoint on loopback. Loopback is not a trust
boundary between processes: any process running as this user can attach to it and read or
script the host's renderer, and it stays open until the host app is quit — detaching this
sidecar does not close it. Use --launch only on a machine you trust, and quit the host when
you are done. Attunements themselves are applied at runtime only: no bundle is modified.

\`run\` injects into an Electron host over CDP. \`overlay\` is the native-host adaptation for
apps without Chromium, rendering the same attunement in a floating always-on-top panel.`;

async function commandHosts(): Promise<void> {
  for (const host of Object.values(HOSTS)) {
    const binary = await findBinary(host);
    const status = binary ? binary : host.binaries.length === 0 ? "(launch it yourself)" : "not installed";
    console.log(`${host.key.padEnd(18)} port ${String(host.defaultPort).padEnd(6)} ${status}`);
  }
}

async function commandList(): Promise<void> {
  const names = await listAttunements(DEFAULT_ROOT);
  if (names.length === 0) {
    console.log(`no attunements found in ${DEFAULT_ROOT}`);
    return;
  }
  for (const name of names) {
    const loaded = await loadAttunement(path.join(DEFAULT_ROOT, name));
    console.log(`${name.padEnd(24)} ${loaded.manifest.description ?? ""}`);
  }
}

async function commandTargets(flags: Args["flags"]): Promise<void> {
  const port = resolvePort(flags, flagString(flags, "host"));
  const targets = await listTargets(port);
  if (targets.length === 0) {
    console.log(`no targets on 127.0.0.1:${port}`);
    return;
  }
  for (const target of targets) {
    console.log(`${target.type.padEnd(10)} ${target.title || "(untitled)"}\n           ${target.url}`);
  }
}

async function commandDoctor(flags: Args["flags"]): Promise<void> {
  const hostKey = flagString(flags, "host");
  if (hostKey) {
    const host = resolveHost(hostKey);
    const binary = await findBinary(host);
    console.log(`host      ${host.label}: ${binary ?? host.hint ?? "binary not found"}`);
  }
  // Only probe CDP when the operator named a host or port. `doctor` with no arguments is the
  // first thing anyone runs, and it should answer "can this machine reach Company OS at all?"
  // rather than refuse because no debug port was supplied — overlay mode never needs one.
  if (hostKey || flagString(flags, "port")) {
    const port = resolvePort(flags, hostKey);
    try {
      const version = await browserVersion(port);
      console.log(`cdp       127.0.0.1:${port} — ${version.Browser ?? "connected"}`);
      const pages = (await listTargets(port)).filter((target) => target.type === "page");
      console.log(`targets   ${pages.length} page target(s)`);
    } catch (error) {
      console.log(`cdp       127.0.0.1:${port} — unreachable (${(error as Error).message})`);
      console.log(`          start the host with --launch, or pass --port for a host already in debug mode`);
    }
  }

  const config = resolveBridgeConfig();
  const bridge = new CompanyOsReadBridge(config);
  console.log(`api       ${config.apiBase}`);
  console.log(`token     ${config.bearerToken ? "bearer present" : "no bearer (fine if the API allows local reads)"}`);
  const report = await preflight(bridge, config);
  console.log(formatReport(report));
  // The single most common first-run question is "which company id do I use?", so answer it
  // here rather than making the operator go find one.
  if (!config.defaultCompanyId) {
    const companies = await listCompanyIds(bridge);
    if (companies.length > 0) {
      console.log("\nCompanies this API can serve (export one as HSM_COMPANY_ID):");
      for (const company of companies) console.log(`  ${company.id}  ${company.name}`);
    }
  }
  if (!report.ok) process.exitCode = 1;
}

/**
 * Refuse to open a window we already know will render an error card.
 *
 * A panel showing "Company OS read failed" looks identical whether the attunement is broken or
 * something upstream is down, and the operator cannot tell which from inside it. Failing here
 * instead, with the remedy attached, is the difference between a five-minute fix and an evening.
 */
async function assertReady(
  bridge: CompanyOsReadBridge,
  config: ReturnType<typeof resolveBridgeConfig>,
  flags: Args["flags"],
): Promise<void> {
  const report = await preflight(bridge, config);
  if (report.ok) {
    console.log(`[preflight] ok — ${config.apiBase}, company ${config.defaultCompanyId}`);
    return;
  }
  const rendered = `preflight failed:\n${formatReport(report)}`;
  if (flags["skip-preflight"]) {
    console.warn(`${rendered}\n\ncontinuing anyway because --skip-preflight was passed.`);
    return;
  }
  throw new Error(`${rendered}\n\nRe-run with --skip-preflight to start regardless.`);
}

async function commandRun(flags: Args["flags"]): Promise<void> {
  const attunementName = flagString(flags, "attunement");
  if (!attunementName) throw new Error("--attunement is required");
  const hostKey = flagString(flags, "host");
  // When we launch the host ourselves nothing else needs to predict the port, so take an
  // ephemeral one rather than this tool's guessable per-host default. An explicit --port still
  // wins: attaching to an already-running host requires naming the port it was started with.
  const port =
    flags.launch && !flagString(flags, "port") ? await freeLoopbackPort() : resolvePort(flags, hostKey);

  const directory = await resolveAttunementDirectory(attunementName, DEFAULT_ROOT);
  const attunement = await loadAttunement(directory);
  const config = resolveBridgeConfig();
  const bridge = new CompanyOsReadBridge(config);
  // Before --launch, not after: quitting and relaunching the operator's app only to discover
  // Company OS is unreachable is a far worse trade than checking first.
  if (attunement.manifest.requiresCompanyOs !== false) await assertReady(bridge, config, flags);

  if (flags.launch) {
    if (!hostKey) throw new Error("--launch requires --host");
    const host = resolveHost(hostKey);
    const launched = await launchHost(host, port);
    console.log(`launched ${host.label} (pid ${launched.pid}) with CDP on 127.0.0.1:${port}`);
    await waitForEndpoint(port);
  }

  const session = new AttuneSession({
    port,
    attunementDirectory: directory,
    bridge,
    watchFiles: !flags["no-watch"],
    logger: (message) => console.log(`[attune] ${message}`),
  });

  const shutdown = async () => {
    console.log("\n[attune] detaching and removing injected UI");
    await session.stop();
    process.exit(0);
  };
  process.on("SIGINT", () => void shutdown());
  process.on("SIGTERM", () => void shutdown());

  await session.start();
  console.log("[attune] attached. Ctrl-C to detach and remove the injected UI.");
  await new Promise(() => {});
}

async function commandOverlay(flags: Args["flags"]): Promise<void> {
  const attunementName = flagString(flags, "attunement");
  if (!attunementName) throw new Error("--attunement is required");
  const directory = await resolveAttunementDirectory(attunementName, DEFAULT_ROOT);
  const attunement = await loadAttunement(directory);
  const config = resolveBridgeConfig();
  const bridge = new CompanyOsReadBridge(config);
  if (attunement.manifest.requiresCompanyOs !== false) await assertReady(bridge, config, flags);

  const explicitPort = flagString(flags, "port");
  const server = new OverlayServer({
    attunementDirectory: directory,
    bridge,
    port: explicitPort ? Number(explicitPort) : 0,
    watchFiles: !flags["no-watch"],
    logger: (message) => console.log(`[overlay] ${message}`),
  });
  await server.start();

  const panel = flags["no-window"]
    ? undefined
    : await launchOverlayHost(
        server.url,
        `Company OS — ${attunement.manifest.name}`,
        (message) => console.log(`[overlay] ${message}`),
      );
  if (panel) console.log(`[overlay] floating panel opened (pid ${panel.pid}) — ◧ in the menu bar toggles it`);

  const shutdown = async () => {
    console.log("\n[overlay] closing panel and server");
    panel?.kill("SIGTERM");
    await server.stop();
    process.exit(0);
  };
  process.on("SIGINT", () => void shutdown());
  process.on("SIGTERM", () => void shutdown());
  panel?.on("exit", () => {
    console.log("[overlay] panel closed — shutting down");
    void server.stop().then(() => process.exit(0));
  });

  console.log("[overlay] running. Ctrl-C to close the panel and stop serving.");
  await new Promise(() => {});
}

async function main(): Promise<void> {
  const { command, flags } = parseArgs(process.argv.slice(2));
  switch (command) {
    case "hosts":
      return commandHosts();
    case "list":
      return commandList();
    case "targets":
      return commandTargets(flags);
    case "doctor":
      return commandDoctor(flags);
    case "run":
      return commandRun(flags);
    case "overlay":
      return commandOverlay(flags);
    case "help":
    case "--help":
    case "-h":
      console.log(USAGE);
      return;
    default:
      console.error(`unknown command "${command}"\n`);
      console.log(USAGE);
      process.exitCode = 1;
  }
}

main().catch((error: unknown) => {
  console.error(`company-os-attune: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
});
