// The sealed link: `agent sessions share` and `/share` to a relay of one's own.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { webcrypto } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { BIN, lab } from "./chat-bench.mjs";

/** `agent relay` on a port of its own. */
async function relay(t, env) {
  const port = 20000 + (process.pid % 20000);
  const child = spawn(BIN, ["relay", "--bind", `127.0.0.1:${port}`], { env, stdio: "ignore" });
  t.after(() => child.kill());
  const url = `http://127.0.0.1:${port}`;
  for (let k = 0; k < 200; k++) {
    if (
      await fetch(`${url}/healthz`).then(
        (r) => r.ok,
        () => false,
      )
    )
      return url;
    await new Promise((r) => setTimeout(r, 25));
  }
  assert.fail("no relay");
}

/** What the page at a link shows: the same steps its script takes. */
async function opened(link) {
  const [address, key] = link.split("#");
  const page = await (await fetch(address)).text();
  const shown = [];
  const out = {
    set textContent(x) {
      shown.push(x);
    },
  };
  const script = page.slice(page.indexOf("<script>") + 8, page.indexOf("</script>"));
  const at = new URL(address);
  await new Function("document", "location", "fetch", "crypto", "atob", `return ${script}`)(
    { getElementById: () => out },
    { pathname: at.pathname, hash: `#${key}` },
    (path) => fetch(new URL(path, at)),
    webcrypto,
    atob,
  );
  return shown.at(-1);
}

test("/share seals the chat, hides secrets, and only the whole link opens it", async (t) => {
  const secret = `sk-ant-${"a1B2".repeat(12)}`;
  const l = await lab(t, [{ say: `kept ${secret} here` }]);
  const url = await relay(t, l.env);
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ share: { serverUrl: `${url}/s` } }),
  );
  const r = await l.pipe("remember MARKER-7\n/share\n");
  const link = (r.out + r.err).match(/http:\/\/127\.0\.0\.1:\d+\/s\/[0-9a-f]{24}#[\w-]{43}/)?.[0];
  assert.ok(link, r.out + r.err);
  const text = await opened(link);
  assert.match(text, /MARKER-7/);
  assert.ok(!text.includes(secret), text);
  const sealed = Buffer.from(await (await fetch(`${link.split("#")[0]}/raw`)).arrayBuffer());
  assert.ok(!sealed.includes("MARKER-7"));
  assert.match(await opened(link.slice(0, -4) + "AAAA"), /cannot be opened/);
  const bare = await fetch(`${url}/s`, { method: "POST", body: "x" });
  assert.equal(bare.status, 401);
});

test("share.store gist puts only the sealed bytes in the gist", async (t) => {
  const l = await lab(t, [{ say: "fine" }]);
  const gh = join(l.root, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh\ncat "$5" > ${l.root}/gist\necho https://gist.github.example/u/0123456789abcdef0123456789abcdef\n`,
    { mode: 0o755 },
  );
  mkdirSync(l.env.AGENT_CONFIG, { recursive: true });
  writeFileSync(
    join(l.env.AGENT_CONFIG, "config.json"),
    JSON.stringify({ share: { serverUrl: "https://my.example/s", store: "gist" } }),
  );
  l.env.GH_BIN = gh;
  const r = await l.pipe("remember MARKER-8\n/share\n");
  assert.match(
    r.out + r.err,
    /https:\/\/my\.example\/s\/0123456789abcdef0123456789abcdef#[\w-]{43}/,
  );
  const gist = Buffer.from(readFileSync(join(l.root, "gist"), "utf8").trim(), "base64");
  assert.ok(gist.length > 28 && !gist.includes("MARKER-8"));
});
