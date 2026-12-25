// The flags of `models`, `usage` and `dry-balance`, against a stand-in server.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { BIN, lab } from "./chat-bench.mjs";

// Not the blocking kind: the stand-in model server lives in this process.
const run = promisify(execFile);

/** A lab with a provider `p` of the stand-in, with a key and two accounts. */
async function stand(t, steps = []) {
  const l = await lab(t, steps);
  const env = { ...l.env, AGENT_KEYCHAIN: join(import.meta.dirname, "keychain-bench.pl") };
  delete env.AGENT_API_KEY;
  env.HELD = "k-env-1";
  mkdirSync(env.AGENT_CONFIG, { recursive: true });
  const provider = { url: l.url, key_env: "HELD", accounts: ["a", "b"] };
  writeFileSync(
    join(env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ providers: { p: provider } }),
  );
  const host = new URL(l.url).host;
  writeFileSync(
    join(env.AGENT_CONFIG, "bench-keychain"),
    `agent-chat/${host}#a\tk-a\nagent-chat/${host}#b\tk-b\nagent-chat/near.test\tk-near\n`,
  );
  const agent = async (...more) => (await run(BIN, more, { env, cwd: l.src })).stdout;
  return { ...l, env, agent };
}

test("models ls, find, refresh, a provider, --kind, --config and an extension's", async (t) => {
  const g = await stand(t);
  for (const words of [["ls"], ["refresh"], ["p"], ["ls", "--kind", "all"]])
    assert.match(await g.agent("models", ...words), /^p\/m-large$/mu, words.join(" "));
  const found = JSON.parse(await g.agent("models", "find", "large", "--json"));
  assert.ok(found.every((m) => m.id === "m-large"));
  await assert.rejects(g.agent("models", "--kind", "image"), /chat or all/u);
  const overlay = join(g.root, "over.json");
  writeFileSync(overlay, JSON.stringify({ disabledProviders: ["p"] }));
  const without = await g.agent("models", "--config", overlay).catch((e) => e.stdout);
  assert.doesNotMatch(without, /^p\//mu);
  const extension = join(g.root, "near.ts");
  writeFileSync(
    extension,
    `export default (pi) => pi.registerProvider("near", { baseUrl: ${JSON.stringify(g.url)}, apiKey: "given-key" });\n`,
  );
  assert.match(await g.agent("models", "near", "-e", extension), /^near\/m$/mu);
  assert.match(
    await g.agent("models", "near", "--no-extensions", `--extension=${extension}`),
    /^near\/m$/mu,
  );
});

test("usage takes -e and --no-extensions", async (t) => {
  const g = await stand(t);
  const extension = join(g.root, "near.ts");
  writeFileSync(
    extension,
    `export default (pi) => pi.registerProvider("near", { baseUrl: "https://near.test/v1", apiKey: "k" });\n`,
  );
  const rows = JSON.parse(await g.agent("usage", "accounts", "--json", "-e", extension));
  assert.ok(JSON.stringify(rows).includes("near"), JSON.stringify(rows));
  await g.agent("usage", "accounts", "--no-extensions");
  // What this computer used, by who asked, over so many days.
  const clients = JSON.parse(await g.agent("usage", "clients", "-d", "3"));
  assert.ok(typeof clients === "object", JSON.stringify(clients));
});

test("dry-balance --bench asks once on each key, a few at a time", async (t) => {
  const g = await stand(t, Array(6).fill({ say: "OK" }));
  const said = JSON.parse(
    await g.agent("dry-balance", "p/m", "--count", "30", "--bench", "--concurrency", "2", "--json"),
  );
  assert.equal(said.accounts.length, 3);
  assert.ok(
    said.accounts.every((a) => a.bench.ok),
    JSON.stringify(said),
  );
  assert.deepEqual(g.asked.map((a) => a.auth).sort(), [
    "Bearer k-a",
    "Bearer k-b",
    "Bearer k-env-1",
  ]);
  assert.match(await g.agent("dry-balance", "p/m", "--bench"), /answered in/u);
});
