// A Blood-owned local Pi uses Pi's public workspace and provider contracts.
// Device profiles remain on their original server and never use this entry point.
import { createHost, webSocketLink } from "@earendil-works/chord";
import { BACKGROUND_CONTEXT, Workspace } from "@earendil-works/pi-roam/v1";
import { SessionModels } from "@earendil-works/pi-roam/v1/providers";
import { SessionWorkspace } from "@earendil-works/pi-roam/v1/sessions";
import { WebSocket } from "ws";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { label, saved } from "./configure.mjs";
import { drive } from "./adapter.mjs";
import { provider } from "./provider.mjs";
import { server } from "./runtime.mjs";

async function makeSession(url, token, name, signal) {
  const socket = new WebSocket(url, {
    headers: { authorization: "Bearer " + token },
    handshakeTimeout: 10000,
  });
  const host = createHost({ onError: () => socket.terminate() });
  try {
    host.connect(webSocketLink(socket), { principal: { kind: "server" } }, BACKGROUND_CONTEXT);
    await host.load([], BACKGROUND_CONTEXT);
    return await host.root(async (ctx) => {
      const root = await ctx.get(Workspace, { workspace: "" }, { readyTimeout: 12000 });
      const { workspace } = (await root.info.watch(ctx)).value;
      const models = await ctx.get(
        SessionModels,
        { workspace, agents: "new" },
        { readyTimeout: 12000 },
      );
      const listed = await models.listed.watch(ctx);
      listed.start(() => {});
      for (let attempt = 0; attempt < 120; attempt++) {
        const row = listed.value.rows.find((item) => item.name === "blood");
        if (row) {
          const model = { provider: row.provider, model: "blood-agent", thinking: "off" };
          const made = await root.makeWorkspace(
            { kind: SessionWorkspace.name, name, input: { model, shared: false, location: null } },
            ctx,
          );
          return made.workspace;
        }
        await delay(100, undefined, { signal });
      }
      throw Error("Provider unavailable");
    }, BACKGROUND_CONTEXT);
  } finally {
    socket.terminate();
    await host.close(BACKGROUND_CONTEXT);
  }
}

export async function targetFor(root, link, name, signal) {
  const file = join(root, "session.json");
  const url = new URL("/chord", link);
  url.protocol = "ws:";
  try {
    const session = JSON.parse(await readFile(file, "utf8"));
    return { ...session, url, conversation: "1" };
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  const res = await fetch(link, {
    method: "POST",
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(10000)]),
    headers: {
      "content-type": "application/json",
      origin: link.origin,
      "user-agent": "Blood Terminal Roam",
    },
    body: JSON.stringify({ token: link.hash.slice(1) }),
  });
  if (!res.ok) throw Error("Local sign-in failed");
  const { token } = await res.json();
  const session = await makeSession(url, token, name, signal);
  await writeFile(file, JSON.stringify({ token, session }), { flag: "wx", mode: 0o600 });
  return { url, token, session, conversation: "1" };
}

async function main(name) {
  const controller = new AbortController();
  const { signal } = controller;
  const stop = () => controller.abort();
  process.once("SIGTERM", stop);
  process.once("SIGINT", stop);
  process.stdin.once("end", stop);
  const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
  let model = "",
    warning = "",
    last;
  const progress = (text) => send({ model, state: "working", lines: [text] });
  let error = "No saved conversation. Run blood-agent roam to create one.";
  let pi, agent;
  try {
    const config = await saved(name);
    model = label(config);
    const root = join(homedir(), ".local/state/blood-roam/agents", name);
    const work = join(root, "work");
    await mkdir(work, { recursive: true, mode: 0o700 });
    const render = (frame) => {
      last = frame;
      send({ ...frame, model, notice: frame.notice || warning });
    };
    error = "Could not start local Pi. Close any other copy of this conversation and reopen.";
    agent = await provider(config, work, (text) => {
      warning = text;
      if (last) render(last);
    });
    pi = await server(root, agent.models, signal, progress);
    error = "Could not open this local Pi session. Check the profile and try again.";
    const target = await targetFor(root, pi.link, name, signal);
    error = "The local Pi stopped. Reopen the conversation to continue.";
    await Promise.race([pi.exited, drive(target, render, controller, join(root, "outbox"))]);
  } catch {
    // Errors may include sign-in or provider data.
  } finally {
    if (!signal.aborted) send({ model, state: "failed", lines: [error] });
    stop();
    agent?.close();
    await pi?.close();
  }
}

if (import.meta.main) await main(process.argv[2]);
