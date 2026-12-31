import { Question, Request, RequestInbox, withTicks } from "@earendil-works/pi-roam/v1";

function eligible(row, target) {
  return (
    row.canAnswer &&
    !row.outcome &&
    row.conversation?.session === target.session &&
    row.conversation.key === target.conversation
  );
}

export async function requests(ctx, target, changed) {
  const inbox = await ctx.get(RequestInbox, {});
  const revision = await inbox.revision.watch(ctx);
  let current;
  async function read() {
    let after;
    do {
      const page = await inbox.actionablePage({ limit: 100, ...(after && { after }) }, ctx);
      current = page.rows.find((row) => eligible(row, target));
      after = page.next;
    } while (after && !current);
  }
  await read();
  revision.start(async () => {
    try {
      await read();
    } catch {
      current = undefined;
    }
    changed();
  });
  return {
    get id() {
      return current?.request ?? "";
    },
    details() {
      const row = current;
      const question = row.type === Question.name;
      const grant = row.type === "pi.things.elevation";
      const lines = [row.asker + " · " + row.place, row.description, row.why];
      if (question) lines.push(row.input.question, ...(row.input.choices ?? []));
      if (grant) lines.push("Workspace " + row.workspace);
      lines.push(
        question
          ? "Enter answer or Ctrl-N decline"
          : grant
            ? "Ctrl-Y grant Admin for 15 min or Ctrl-N decline"
            : "Open in Pi to approve or Ctrl-N decline",
      );
      return { question, grant, channel: row.request, lines: lines.filter(Boolean).map(String) };
    },
    async respond({ request, op, text }) {
      if (!current || request !== current.request) throw Error("Request changed");
      const row = current;
      const ref = await ctx.get(Request, { request });
      try {
        if (!withTicks(ref, "view", "respond")) throw Error("Denied");
        const live = await ref.read({}, ctx);
        if (!eligible(live, target) || row.type !== live.type || row.workspace !== live.workspace)
          throw Error("Expired");
        if (op === "decline") await ref.decline({}, ctx);
        else if (op === "answer" && live.type === Question.name && text.trim()) {
          await ref.answer({ answer: { text } }, ctx);
        } else if (op === "grant" && live.type === "pi.things.elevation") {
          await ref.answer(
            { answer: { workspace: live.workspace, until: Date.now() + 900000 } },
            ctx,
          );
        } else throw Error("Invalid response");
        if (current?.request === request) current = undefined;
      } finally {
        ref.release();
      }
    },
  };
}
