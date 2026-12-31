// The live Blood chat owns every turn. Pi receives only the completed text.
// No model, tool, guest input or approval can be dispatched from this process.
import { mkdir } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { follow } from "./adapter.mjs";
import { targetFor } from "./bridge.mjs";
import { profile } from "./profiles.mjs";
import { loopbackProvider } from "./provider.mjs";
import { server } from "./runtime.mjs";

// Use the same framed JSON protocol as Blood's other child processes.
async function* requests(input) {
  let bytes = Buffer.alloc(0);
  for await (const chunk of input) {
    bytes = Buffer.concat([bytes, chunk]);
    while (bytes.length) {
      const end = bytes.indexOf("\r\n\r\n");
      if (end < 0 && bytes.length <= 100) break;
      const header = /^Content-Length: (\d+)$/.exec(bytes.toString("ascii", 0, end));
      if (!header || Number(header[1]) > 4_000_000) throw Error("Invalid frame");
      const size = end + 4 + Number(header[1]);
      if (bytes.length < size) break;
      const message = JSON.parse(bytes.toString("utf8", end + 4, size));
      bytes = bytes.subarray(size);
      yield message;
    }
  }
}

function reply(text, status = "ok") {
  const data = JSON.stringify({ status, text });
  process.stdout.write("Content-Length: " + Buffer.byteLength(data) + "\r\n\r\n" + data);
}

async function main(chat, paired, marker) {
  if (!/^chat-[0-9-]+$/.test(chat)) throw Error("Bad chat");
  const root = join(homedir(), ".local/state/blood-roam/native", chat);
  const controller = new AbortController();
  const { signal } = controller;
  const stop = () => controller.abort();
  process.once("SIGTERM", stop);
  process.once("SIGINT", stop);
  process.stdin.once("end", stop);
  let pi, provider, pending, dispatch, frame;
  const waitFor = async (condition) => {
    for (let n = 0; n < 400; n++) {
      signal.throwIfAborted();
      if (condition()) return;
      await delay(40, undefined, { signal });
    }
    throw Error("Pi did not confirm");
  };

  // The local Pi worker may only request a result the user has already
  // received in this Agent. It has neither credentials nor a model fallback.
  async function open() {
    let target;
    if (paired) {
      target = await profile(paired);
    } else {
      await mkdir(root, { recursive: true, mode: 0o700 });
      provider = await loopbackProvider(
        (messages) => {
          // Pi prepends sender metadata and any intervening people chat.
          // Only the final person-authored text identifies the submitted turn.
          const last = messages.at(-1);
          const part = Array.isArray(last?.content) ? last.content.at(-1) : undefined;
          const text = part?.type === "text" ? part.text : last?.content;
          if (!pending || pending.served || last?.role !== "user" || text !== pending.text)
            throw Error("No matching turn");
          pending.served = true;
          return pending.answer;
        },
        (warning) => {
          if (warning) stop();
        },
      );
      pi = await server(root, provider.models, signal, () => {}, marker);
      pi.exited.then(stop);
      target = await targetFor(root, pi.link, chat, signal);
    }
    follow(
      target,
      (next) => {
        frame = next;
      },
      signal,
      {
        controls(send) {
          dispatch = send;
          return () => {
            dispatch = undefined;
          };
        },
      },
    ).then(stop, stop);
    await waitFor(() => dispatch && frame);
  }
  function status() {
    return paired
      ? "Pi Roam paired · " + paired + " · " + frame.here + " here · Blood turns stay private"
      : "Pi Roam on · local · " + chat;
  }
  async function handle({ op, text, answer }) {
    if (op === "open" && !frame) {
      await open();
      return (
        status() +
        (paired
          ? "\n" + frame.lines.join("\n")
          : "\nNew text turns sync locally. Your model, tools and approvals stay in Blood.")
      );
    }
    signal.throwIfAborted();
    if (op === "status") return status();
    if (op === "history") return frame.lines.join("\n");
    if (!frame.send) return "Pi Roam is read-only.";
    if (op === "say") {
      if (!(await dispatch({ op: "submit", to: "people", text }))) throw Error("Not sent");
      return "Sent to Pi people.";
    }
    if (op !== "turn" || paired || !text || !answer) throw Error("Invalid turn");
    pending = { text, answer, served: false };
    if (!(await dispatch({ op: "submit", to: "agent", text }))) throw Error("Not sent");
    const suffix = answer.replace(/\r\n/g, "\n").slice(-8000);
    await waitFor(
      () => pending.served && frame.state === "idle" && frame.lines.join("\n").endsWith(suffix),
    );
    pending = undefined;
    return "Saved";
  }
  let closing = false;
  try {
    for await (const request of requests(process.stdin)) {
      if (request.op === "close") {
        closing = true;
        break;
      }
      reply(await handle(request));
    }
  } finally {
    stop();
    provider?.close();
    await pi?.close();
    if (closing) reply("Closed");
  }
}

if (import.meta.main) {
  try {
    await main(...process.argv.slice(2));
  } catch {
    reply("Disconnected", "error");
    process.exitCode = 1;
  }
}
