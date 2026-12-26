// What the tests of the tools share.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { lab } from "./chat-bench.mjs";

export const answers = (l) =>
  l.asked
    .at(-1)
    .body.messages.filter((m) => m.role === "tool")
    .map((m) => m.content);
export const config = (l, value) => {
  mkdirSync(join(l.root, "config"), { recursive: true });
  writeFileSync(join(l.root, "config", "config.json"), JSON.stringify(value));
};
export const offered = (l) => l.asked[0].body.tools.map((t) => t.function);
export const file = (l, name) => readFileSync(join(l.src, name), "utf8");
export const put = (l, name, text) => writeFileSync(join(l.src, name), text);

/** Makes the calls one after the other and gives their answers. */
export async function run(t, calls, settings, prepare) {
  const l = await lab(t, [...calls.map((c) => ({ calls: [c] })), { say: "done" }]);
  if (settings) config(l, settings);
  prepare?.(l);
  await l.pipe("go\n");
  return { l, said: answers(l) };
}
