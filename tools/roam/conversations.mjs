import { openAsBlob } from "node:fs";
import { stat } from "node:fs/promises";
import { basename, isAbsolute } from "node:path";
import { ThingsList, withTicks } from "@earendil-works/pi-roam/v1";
import { AgentKind } from "@earendil-works/pi-roam/v1/sessions";
import { Files, FILES_UPLOAD_MAX } from "@earendil-works/pi-roam/v1/files";

export async function conversations(ctx, workspace) {
  const agents = await ctx.get(ThingsList, { workspace, kind: AgentKind.name, from: "here" });
  const list = await agents.list.watch(ctx);
  const own = list.value.rows.find((row) => row.from === null);
  if (!own) throw Error("Agent unavailable");
  const agent = await ctx.get(AgentKind.contract, { workspace, thing: own.thing });
  if (!withTicks(agent, "read")) throw Error("Denied");
  const items = await agent.conversations.watch(ctx);
  const main = await agent.main.watch(ctx);
  return {
    get rows() {
      return items.value.rows;
    },
    get main() {
      return main.value;
    },
    start(render) {
      for (const watch of [items, main, list]) watch.start(async () => render());
    },
  };
}

// The user explicitly picks an absolute path. Like Pi's composer, upload to
// the conversation machine and send a file mention, never a client pathname.
export async function attachFile(ctx, target, machine, local) {
  if (!machine || !isAbsolute(local) || /[\x00-\x1f]/.test(local))
    throw Error("Expected absolute file path");
  const info = await stat(local);
  if (!info.isFile() || info.size > FILES_UPLOAD_MAX) throw Error("Invalid attachment");
  const name = basename(local);
  const files = await ctx.get(Files, { workspace: target.session, machine });
  try {
    const { url, path } = await files.attach({ name }, ctx);
    const base = new URL(target.url);
    base.protocol = base.protocol === "wss:" ? "https:" : "http:";
    const endpoint = new URL(url, base);
    if (endpoint.origin !== base.origin) throw Error("Invalid destination");
    const reply = await fetch(endpoint, {
      method: "PUT",
      body: await openAsBlob(local),
      redirect: "error",
      signal: ctx.abortSignal,
    });
    if (reply.status !== 200) throw Error("Upload failed");
    return { kind: "mention", type: "pi.files.file", label: name, subject: { machine, path } };
  } finally {
    files.release();
  }
}
