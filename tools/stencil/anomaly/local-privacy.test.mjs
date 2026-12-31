import test from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { mkdirSync, writeFileSync, symlinkSync, linkSync, existsSync } from "node:fs";
import { lab } from "../../agent/chat-bench.mjs";

const options = { skip: !process.env.TEST_MANAGED_BLOOD, timeout: 60000 };

test("named folder shares visible child names only", options, async (t) => {
  const l = await lab(t, [{ say: "ok" }]);
  const docs = join(l.src, "docs");
  mkdirSync(docs);
  mkdirSync(join(l.src, ".agent"));
  writeFileSync(
    join(l.src, ".agent/config.json"),
    JSON.stringify({ closed: ["docs/excluded.txt"] }),
  );
  for (const name of ["ordinary.md", "excluded.txt", ".env.stage", ".hidden"]) {
    writeFileSync(join(docs, name), "never show text contents");
  }
  const outside = join(l.root, "outside");
  writeFileSync(outside, "forbidden fixture");
  linkSync(outside, join(docs, "private-hardlink"));
  symlinkSync(outside, join(docs, "private-link"));
  mkdirSync(join(docs, "chapter"));
  const x = await l.pipe("list @docs\n");
  assert.equal(x.code, 0, x.err);
  const shown = l.asked[0].body.messages.at(-1).content;
  assert.match(shown, /ordinary.md/);
  assert.match(shown, /chapter/);
  assert.doesNotMatch(shown, /private-|hidden|excluded|env.stage|never show|forbidden/);
});

test("site blocks a linked preview folder and never overwrites its target", options, async (t) => {
  const l = await lab(t, [{ say: "reply" }]);
  await l.pipe("agent test\n");
  const folder = join(l.env.AGENT_STATE, l.state()[0], "site");
  const outside = join(l.root, "outside");
  mkdirSync(outside);
  symlinkSync(outside, folder);
  const r = await l.pipe("/site last\n/site clear\n", "--resume", "last");
  assert.match(r.out, /Invalid preview folder/);
  assert.equal(existsSync(join(outside, "index.html")), false);
  assert.equal(l.asked.length, 1);
});
