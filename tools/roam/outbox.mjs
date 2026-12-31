import { createHash, randomUUID } from "node:crypto";
import { readFile, unlink, writeFile } from "node:fs/promises";

// Keep Pi's idempotency key across a lost reply. Only the user may retry.
export async function outbox(target, path) {
  const identity = createHash("sha256")
    .update(JSON.stringify([target.url.href, target.session, target.conversation, target.token]))
    .digest("hex");
  let pending;
  async function reload() {
    try {
      const record = JSON.parse(await readFile(path, "utf8"));
      if (record.identity !== identity) throw Error("Wrong identity");
      pending = record.message;
    } catch (e) {
      if (e.code !== "ENOENT") throw e;
      pending = undefined;
    }
  }
  if (path) await reload();
  async function clear() {
    if (path) await unlink(path);
    pending = undefined;
  }
  return {
    get preview() {
      return [
        "Unconfirmed to " + pending.to + " · " + pending.whenBusy,
        pending.parts
          .map((p) => (typeof p === "string" ? p : "@" + p.label))
          .join("")
          .slice(-1000),
      ];
    },
    get pending() {
      return Boolean(pending);
    },
    async send(action, submit, attachment) {
      const { op, text, to = "agent", whenBusy = "followUp" } = action;
      if (op === "submit") {
        if (
          pending ||
          !text.trim() ||
          !["agent", "people"].includes(to) ||
          !["steer", "followUp"].includes(whenBusy)
        )
          throw Error("Invalid message");
        const message = {
          parts: attachment ? [attachment, " " + text] : [text],
          to,
          whenBusy,
          requestId: randomUUID(),
        };
        if (path) {
          try {
            await writeFile(path, JSON.stringify({ identity, message }), {
              flag: "wx",
              mode: 0o600,
            });
          } catch (e) {
            if (e.code === "EEXIST") await reload();
            throw e;
          }
        }
        pending = message;
      } else {
        const id = pending?.requestId;
        if (path) await reload();
        if (!pending || pending.requestId !== id) throw Error("Pending message changed");
      }
      if (op !== "discard") await submit(pending);
      await clear();
    },
  };
}
