// One Chord connection per pane. The token never goes through Look.
import { createHost, webSocketLink } from "@earendil-works/chord";
import { withCancel } from "@earendil-works/chord/context";
import { AssistantEntry, BACKGROUND_CONTEXT, Me, withTicks } from "@earendil-works/pi-roam/v1";
import { INPUT_ENTRY, saidParts } from "@earendil-works/pi-roam/v1/harness";
import {
  AgentConversation,
  ChatEntry,
  SessionHere,
  SessionPresence,
} from "@earendil-works/pi-roam/v1/sessions";
import { WebSocket } from "ws";
import { createInterface } from "node:readline";
import { homedir } from "node:os";
import { conversations, attachFile } from "./conversations.mjs";
import { outbox } from "./outbox.mjs";
import { requests } from "./requests.mjs";
import { location, profile } from "./profiles.mjs";

function words(parts) {
  return parts
    .filter((p) => p.type === "text")
    .map((p) => p.text)
    .join("");
}

function message(entry) {
  if (entry.kind === ChatEntry.kind) return [entry.data.author.name, entry.data.said];
  if (entry.kind === INPUT_ENTRY && entry.data.author.kind === "person") {
    const input = entry.model?.find((m) => m.role === "user");
    if (Array.isArray(input?.content))
      return [entry.data.author.name, words(saidParts(input.content, entry))];
  }
  if (entry.kind === AssistantEntry.kind) {
    const answer = (entry.model ?? [])
      .filter((m) => m.role === "assistant")
      .map((m) => words(m.content))
      .join("");
    return ["Agent", answer];
  }
}

// Only public text from committed entries. No live model payloads, tool results,
// system messages, expanded mentions or queued inputs cross the process boundary.
export function project(view) {
  if (!Array.isArray(view?.entries)) throw Error("Unavailable conversation");
  const lines = [];
  let remaining = 16000;
  for (const entry of view.entries.toReversed()) {
    const [author, text] = message(entry) ?? [];
    if (!text) continue;
    const row = String(author).replace(/\s+/g, " ") + "  " + text;
    if (row.length > remaining) {
      lines.unshift("… Earlier text omitted", ...row.slice(-remaining).split(/\r?\n/));
      break;
    }
    lines.unshift(...row.split(/\r?\n/));
    remaining -= row.length;
    if (!remaining) break;
  }
  if (!lines.length) lines.push("No messages yet");
  return { state: view.docs?.["pi.live"]?.run ? "working" : "idle", lines };
}

export async function follow(target, output, signal, options = {}) {
  const { url, token } = target;
  let conversation = target.conversation,
    receipt = 0;
  const { context, cancel } = withCancel(BACKGROUND_CONTEXT);
  const stop = () => cancel();
  const socket = new WebSocket(url, {
    headers: { authorization: "Bearer " + token },
    handshakeTimeout: 10000,
  });
  socket.once("close", stop);
  socket.once("error", stop);
  signal.addEventListener("abort", stop, { once: true });
  const host = createHost({ onError: stop });
  try {
    host.connect(webSocketLink(socket), { principal: { kind: "server" } }, context);
    await host.load([], context);
    while (conversation) {
      const next = await host.root(
        (ctx) => room(ctx, { ...target, conversation }, output, options, stop, receipt),
        context,
      );
      conversation = next?.conversation;
      receipt = next?.receipt;
    }
  } finally {
    signal.removeEventListener("abort", stop);
    stop();
    socket.terminate();
    await host.close(BACKGROUND_CONTEXT);
  }
}

async function room(ctx, target, output, options, stop, receipt) {
  const { session, conversation } = target;
  const ref = await ctx.get(AgentConversation, { session, conversation }, { readyTimeout: 30000 });
  const feed = withTicks(ref, "read");
  if (!feed) throw Error("Read denied");
  const access = await ref.state.watch(ctx);
  const view = await feed.view.watch(ctx);
  if (access.value.kind !== "live") throw Error("Not live");
  const me = await (await ctx.get(Me, {})).me.watch(ctx);
  // Holding SessionPresence announces this person. SessionHere only reads the list.
  await ctx.get(SessionPresence, { session });
  const presence = await (await ctx.get(SessionHere, { session })).list.watch(ctx);
  const returned = withTicks(ref, "send") && (await ref.returned.watch(ctx));
  const box = await outbox(target, options.journal && options.journal + "." + conversation);
  const switchTo = Promise.withResolvers();
  let choices, attachment;
  function selected() {
    return choices?.rows.find((row) => row.conversation === conversation);
  }
  let mode = "chat",
    reviewing = "",
    terminals,
    closed = false;
  let history, before;
  let accepted = false,
    notice = "",
    draft = "";
  const inbox = await requests(ctx, target, render);
  function frame() {
    const snapshot = project(view.value);
    const send = Boolean(withTicks(ref, "send"));
    const request = inbox.id;
    if (reviewing && reviewing !== request) {
      mode = "chat";
      reviewing = "";
    }
    if (request && snapshot.state === "idle") snapshot.state = "blocked";
    const item = (send && returned?.value.at(-1)?.item) || 0;
    const queued =
      (send &&
        view.value.docs?.["pi.inbox"]?.items?.findLast(
          (row) => row.entry?.data?.author?.person === me.value.person,
        )?.id) ||
      0;
    const extra =
      mode === "request"
        ? inbox.details()
        : mode === "people"
          ? { lines: presence.value.rows.map((p) => p.name) }
          : mode === "conversations"
            ? {
                lines: choices.rows.map(
                  (row) =>
                    row.conversation +
                    "  " +
                    (row.conversation === choices.main ? "Main" : row.name) +
                    " · " +
                    row.run.kind,
                ),
              }
            : mode === "attach"
              ? {
                  lines: [
                    "Upload a local file to this Pi session",
                    "Enter its absolute path. Pi keeps the upload.",
                  ],
                }
              : mode === "history"
                ? { lines: history }
                : mode === "terminals"
                  ? terminals.frame()
                  : {};
    if (mode === "chat" && box.pending) snapshot.lines.push(...box.preview);
    if (mode === "chat" && attachment && !box.pending)
      snapshot.lines.push("Attached @" + attachment.label + " · Ctrl-X remove");
    return {
      ...snapshot,
      mode,
      conversation,
      send,
      stop: Boolean(withTicks(ref, "stop")),
      here: presence.value.rows.length,
      request,
      pending: box.pending,
      item,
      queued,
      receipt,
      accepted,
      draft,
      notice,
      ...extra,
    };
  }
  function render() {
    if (closed || ref.state.value.kind !== "live" || !withTicks(ref, "read")) return;
    output(frame());
  }
  async function act(action) {
    const { op, item, request } = action;
    if (closed || ref.state.value.kind !== "live" || !withTicks(ref, "read"))
      throw Error("Access ended");
    const now = frame();
    if (op === "back") {
      terminals?.detach();
      reviewing = "";
      mode = "chat";
    } else if (mode === "chat" && op === "remove") {
      attachment = undefined;
    } else if (mode === "chat" && (op === "conversations" || op === "attach")) {
      if (box.pending || (op === "attach" && !now.send) || attachment)
        throw Error("Finish current draft");
      if (!choices) {
        choices = await conversations(ctx, session);
        choices.start(render);
      }
      mode = op;
    } else if (mode === "conversations" && op === "choose") {
      if (!choices.rows.some((row) => row.conversation === action.text))
        throw Error("Unknown conversation");
      switchTo.resolve({ conversation: action.text, receipt: receipt + 1 });
    } else if (mode === "attach" && op === "upload" && now.send) {
      attachment = await attachFile(ctx, target, selected()?.location?.machine, action.text);
      mode = "chat";
    } else if (op === "people" && mode === "chat") {
      mode = "people";
    } else if (op === "history" && (mode === "chat" || mode === "history")) {
      if (mode === "history" && !before) throw Error("No earlier history");
      const query = mode === "chat" ? {} : { maxEntry: before };
      const page = await ref.entries({ limit: 20, ...query }, ctx);
      before = page.more && page.items[0]?.id - 1;
      history = [
        before ? "Earlier messages available" : "Beginning of conversation",
        ...project({ entries: page.items }).lines,
      ];
      mode = "history";
    } else if (mode === "request") {
      await inbox.respond(action);
      reviewing = "";
      mode = "chat";
    } else if (mode === "terminals") {
      await terminals.act(action);
    } else if (mode !== "chat") {
      throw Error("Return to chat");
    } else if (op === "terminals") {
      const { openTerminals } = await import("./terminals.mjs");
      terminals ??= await openTerminals(ctx, target, render);
      mode = "terminals";
    } else if (op === "inspect" && request && request === inbox.id) {
      reviewing = request;
      mode = "request";
    } else if (op === "stop" && now.stop && now.state === "working") {
      await ref.abort(ctx);
    } else if (now.send && ["submit", "retry", "discard"].includes(op)) {
      await box.send(action, (message) => ref.submit(message, ctx), attachment);
      attachment = undefined;
    } else if (now.send && op === "take" && item && item === now.item) {
      const row = returned.value.at(-1);
      if (
        row.mentions?.length ||
        Buffer.byteLength(row.said) > 16000 ||
        !(await ref.take({ item }, ctx))
      )
        throw Error("Use Pi to recover");
      draft = row.said;
    } else if (now.send && op === "withdraw" && item && item === now.queued) {
      if ((await ref.withdraw({ item }, ctx)) !== "withdrawn") throw Error("Gone");
    } else throw Error("Denied");
  }
  async function dispatch(action) {
    draft = notice = "";
    accepted = false;
    try {
      await act(action);
      accepted = true;
    } catch {
      notice = box.pending ? "Delivery unconfirmed" : "Action unavailable or permission denied";
    }
    receipt++;
    if (accepted && action.op === "choose") return true;
    render();
    return accepted;
  }
  const release = options.controls?.(dispatch);
  try {
    for (const watch of [access, view, presence, me, returned].filter(Boolean)) {
      watch.start(async (change) => {
        if (
          change.kind !== "value" ||
          change.retired ||
          ref.state.value.kind !== "live" ||
          !withTicks(ref, "read")
        )
          return stop();
        render();
      });
    }
    render();
    return await Promise.race([access.closed, view.closed, switchTo.promise]);
  } finally {
    closed = true;
    terminals?.detach();
    release?.();
  }
}

export async function drive(target, send, controller, journal) {
  await follow(target, send, controller.signal, {
    journal,
    controls(dispatch) {
      const reader = createInterface({ input: process.stdin });
      let chain = Promise.resolve();
      reader.on("line", (line) => {
        chain = chain.then(() => dispatch(JSON.parse(line))).catch(() => controller.abort());
      });
      const abort = () => controller.abort();
      reader.on("close", abort);
      return () => {
        reader.off("close", abort);
        reader.close();
        process.stdin.pause();
      };
    },
  });
}

if (import.meta.main) {
  const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
  const controller = new AbortController();
  process.once("SIGTERM", () => controller.abort());
  process.once("SIGINT", () => controller.abort());
  let error = "Check the Pi Roam profile and its file permissions (0600).";
  try {
    const target = await profile(process.argv[2]);
    error = "Pi Roam unavailable or access ended. Check sign-in and reopen the link.";
    await drive(target, send, controller, location(process.argv[2], homedir()) + ".pending");
  } catch {
    // Errors from third-party code may contain request details. Never echo them.
  }
  send({ state: "failed", lines: [error] });
  process.exitCode = 1;
}
