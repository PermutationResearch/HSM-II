/**
 * An attached attunement session: one page target, one attunement, live-reloaded on save
 * and re-applied after the renderer navigates or reloads.
 */

import { watch, type FSWatcher } from "node:fs";
import { CdpSession, listTargets, type CdpTarget } from "./cdp.js";
import { BRIDGE_BINDING_NAME, CompanyOsReadBridge, type BridgeRequest } from "./bridge.js";
import { buildBootstrap, wrapAttunementSource } from "./bootstrap.js";
import { loadAttunement, matchesTarget, type LoadedAttunement } from "./manifest.js";

export interface SessionOptions {
  port: number;
  host?: string;
  attunementDirectory: string;
  bridge: CompanyOsReadBridge;
  watchFiles?: boolean;
  logger?: (message: string) => void;
}

export async function pickTarget(
  port: number,
  host: string,
  attunement: LoadedAttunement,
): Promise<CdpTarget> {
  const targets = await listTargets(port, host);
  const pages = targets.filter((target) => target.type === "page" && target.webSocketDebuggerUrl);
  if (pages.length === 0) {
    throw new Error(`no debuggable page target on ${host}:${port}`);
  }
  const matched = pages.filter((target) => matchesTarget(attunement.manifest, target));
  if (matched.length === 0) {
    const seen = pages.map((target) => `${target.title || "(untitled)"} <${target.url}>`).join(", ");
    throw new Error(
      `no page target matched attunement "${attunement.manifest.name}". Visible targets: ${seen}`,
    );
  }
  return matched[0];
}

export class AttuneSession {
  private cdp?: CdpSession;
  private watchers: FSWatcher[] = [];
  private attunement?: LoadedAttunement;
  private reapplyTimer?: NodeJS.Timeout;
  private stopped = false;

  constructor(private readonly options: SessionOptions) {}

  private log(message: string): void {
    (this.options.logger ?? ((line: string) => console.log(line)))(message);
  }

  async start(): Promise<void> {
    const host = this.options.host ?? "127.0.0.1";
    this.attunement = await loadAttunement(this.options.attunementDirectory);
    const target = await pickTarget(this.options.port, host, this.attunement);
    this.log(`attaching to "${target.title || target.url}"`);

    const cdp = await CdpSession.connect(target.webSocketDebuggerUrl!);
    this.cdp = cdp;
    cdp.onClose(() => {
      if (!this.stopped) this.log("renderer disconnected — the target window was closed or reloaded away");
    });

    await cdp.send("Runtime.enable");
    await cdp.send("Page.enable");
    if (this.attunement.manifest.bypassCsp) {
      await cdp.send("Page.setBypassCSP", { enabled: true });
    }
    await cdp.send("Runtime.addBinding", { name: BRIDGE_BINDING_NAME });

    cdp.on("Runtime.bindingCalled", (event) => {
      if (event.params.name !== BRIDGE_BINDING_NAME) return;
      void this.serveBridgeCall(String(event.params.payload ?? ""));
    });

    // Electron renderers reload on navigation and on dev-server HMR; re-apply when they do.
    cdp.on("Page.loadEventFired", () => this.scheduleReapply("page reload"));

    await this.apply();
    if (this.options.watchFiles !== false) this.startWatching();
  }

  async apply(): Promise<void> {
    const cdp = this.cdp;
    if (!cdp || cdp.isClosed) return;
    const attunement = this.attunement;
    if (!attunement) return;
    const { name } = attunement.manifest;

    await this.evaluate(buildBootstrap(BRIDGE_BINDING_NAME), "runtime bootstrap");
    if (attunement.css.trim()) {
      await this.evaluate(
        `window.__attune.setStyle(${JSON.stringify(name)}, ${JSON.stringify(attunement.css)})`,
        "stylesheet",
      );
    } else {
      await this.evaluate(`window.__attune.clearStyle(${JSON.stringify(name)})`, "stylesheet reset");
    }
    if (attunement.js.trim()) {
      await this.evaluate(wrapAttunementSource(name, attunement.js), "attunement script");
    }
    this.log(`applied "${name}"`);
  }

  /** Reload the attunement from disk and re-apply. Safe to call repeatedly. */
  async reload(reason: string): Promise<void> {
    try {
      this.attunement = await loadAttunement(this.options.attunementDirectory);
      await this.apply();
      this.log(`reloaded (${reason})`);
    } catch (error) {
      this.log(`reload failed (${reason}): ${(error as Error).message}`);
    }
  }

  async stop(): Promise<void> {
    this.stopped = true;
    if (this.reapplyTimer) clearTimeout(this.reapplyTimer);
    for (const watcher of this.watchers) watcher.close();
    this.watchers = [];
    const name = this.attunement?.manifest.name;
    if (this.cdp && !this.cdp.isClosed && name) {
      try {
        await this.evaluate(
          `window.__attune && (window.__attune.dispose(${JSON.stringify(name)}), window.__attune.clearStyle(${JSON.stringify(name)}))`,
          "teardown",
        );
      } catch {
        /* the renderer may already be gone */
      }
    }
    this.cdp?.close();
  }

  private scheduleReapply(reason: string): void {
    if (this.reapplyTimer) clearTimeout(this.reapplyTimer);
    this.reapplyTimer = setTimeout(() => void this.reload(reason), 150);
  }

  private startWatching(): void {
    const files = this.attunement?.files ?? [];
    for (const file of files) {
      try {
        const watcher = watch(file, () => this.scheduleReapply(`changed ${file}`));
        this.watchers.push(watcher);
      } catch {
        this.log(`could not watch ${file}`);
      }
    }
    this.log(`watching ${files.length} file(s) — save to re-apply`);
  }

  private async serveBridgeCall(payload: string): Promise<void> {
    let request: BridgeRequest | undefined;
    try {
      request = JSON.parse(payload) as BridgeRequest;
    } catch {
      return;
    }
    if (!request?.callId || typeof request.query !== "string") return;
    const response = await this.options.bridge.handle(request);
    const settleArgs = response.ok
      ? `${JSON.stringify(response.callId)}, true, ${JSON.stringify(response.data ?? null)}`
      : `${JSON.stringify(response.callId)}, false, ${JSON.stringify(response.error)}`;
    try {
      await this.evaluate(`window.__attune.bridge.settle(${settleArgs})`, "bridge response");
    } catch (error) {
      this.log(`failed to deliver bridge response: ${(error as Error).message}`);
    }
  }

  private async evaluate(expression: string, label: string): Promise<unknown> {
    const cdp = this.cdp;
    if (!cdp) throw new Error("not attached");
    const result = (await cdp.send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: false,
      userGesture: true,
    })) as {
      result?: { value?: unknown };
      exceptionDetails?: { text?: string; exception?: { description?: string } };
    };
    if (result.exceptionDetails) {
      const detail =
        result.exceptionDetails.exception?.description ?? result.exceptionDetails.text ?? "unknown error";
      throw new Error(`${label} threw in the renderer: ${detail}`);
    }
    return result.result?.value;
  }
}
