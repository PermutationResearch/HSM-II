import test from "node:test";
import assert from "node:assert/strict";
import { chmod, mkdtemp, rm, writeFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { AssistantEntry } from "@earendil-works/pi-roam/v1";
import { INPUT_ENTRY } from "@earendil-works/pi-roam/v1/harness";
import { ChatEntry } from "@earendil-works/pi-roam/v1/sessions";
import { project } from "./adapter.mjs";
import { pair, profile } from "./profiles.mjs";

const text = (text) => ({ type: "text", text });

test("projects only committed participant and assistant text", () => {
  const author = { kind: "person", name: "Ann" };
  const view = {
    docs: { "pi.live": { run: { thought: "private" } } },
    entries: [
      { kind: "system", model: [{ role: "system", content: "private" }] },
      { kind: ChatEntry.kind, data: { author, said: "Lunch?" } },
      {
        kind: INPUT_ENTRY,
        data: { author, chat: { messages: 1 }, mentions: [{ blocks: 1 }] },
        model: [
          {
            role: "user",
            content: [text("sender"), text("digest"), text("Check"), text("expanded")],
          },
        ],
      },
      {
        kind: AssistantEntry.kind,
        model: [
          { role: "assistant", content: [text("Done"), { type: "thinking", thinking: "private" }] },
          { role: "toolResult", content: [text("private")] },
        ],
      },
    ],
  };
  assert.deepEqual(project(view), {
    state: "working",
    lines: ["Ann  Lunch?", "Ann  Check", "Agent  Done"],
  });
  assert.throws(() => project(null));
});

test("bounds long updates while keeping the newest message", () => {
  const entries = ["x".repeat(90000), "newest"].map((said) => ({
    kind: ChatEntry.kind,
    data: { author: { name: "Lee" }, said },
  }));
  const { lines } = project({ entries });
  assert.equal(lines.at(-1), "Lee  newest");
  assert.ok(lines.join("").length < 16100);
});

test("rejects invalid origins, unsafe IDs, shareable profiles and overwrites", async (t) => {
  const home = await mkdtemp(join(tmpdir(), "profiles-"));
  t.after(() => rm(home, { recursive: true, force: true }));
  const dir = join(home, ".config/blood-roam");
  await mkdir(dir, { recursive: true });
  const file = join(dir, "review.json");
  const save = (origin) =>
    writeFile(file, JSON.stringify({ origin, session: "s", conversation: "1", token: "test" }), {
      mode: 0o600,
    });
  for (const origin of [
    "http://example.com",
    "https://example.com/path",
    "https://user@example.com",
  ]) {
    await save(origin);
    await assert.rejects(profile("review", home), /Invalid origin/);
  }
  await save("https://example.com");
  assert.equal((await profile("review", home)).url.href, "wss://example.com/chord");
  await assert.rejects(profile("../review", home), /Invalid profile/);
  await assert.rejects(
    pair("review", "s", "1", "https://example.com/_pi-roam/sign-in/link/#test", home),
    { code: "EEXIST" },
  );
  await chmod(file, 0o644);
  await assert.rejects(profile("review", home), /Private file/);
});
