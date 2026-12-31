import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { location } from "./profiles.mjs";

async function listen(t, handler) {
  const server = createServer(handler).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return "http://127.0.0.1:" + server.address().port;
}

test(
  "bundled pairing sends only the device link exchange and rejects redirects",
  {
    skip: !process.env.BLOOD_ROAM_APP_TEST || !process.env.BTERM,
  },
  async (t) => {
    const home = await mkdtemp(join(tmpdir(), "roam-network-"));
    t.after(() => rm(home, { recursive: true, force: true }));
    let unexpected = 0;
    const sink = await listen(t, (req, res) => {
      unexpected++;
      res.end("{}");
    });
    const requests = [];
    const origin = await listen(t, async (req, res) => {
      const body = (await req.setEncoding("utf8").toArray()).join("");
      requests.push([req.method, req.url, req.headers.authorization, body]);
      if (requests.length === 1) return res.writeHead(307, { location: sink }).end();
      res.end(JSON.stringify({ token: "fixture-token" }));
    });
    const path = "/_pi-roam/sign-in/link/";
    async function pair() {
      const child = spawn(
        join(dirname(process.env.BTERM), "look"),
        ["roam-pair", "demo", "session", "1"],
        {
          cwd: home,
          env: {
            HOME: home,
            PATH: "/usr/bin:/bin",
            AGENT_API_KEY: "unrelated",
            OTEL_SDK_DISABLED: "false",
            OTEL_EXPORTER_OTLP_ENDPOINT: sink,
          },
          stdio: ["pipe", "ignore", "ignore"],
        },
      );
      child.stdin.end(origin + path + "#synthetic\n");
      return (await once(child, "close"))[0];
    }
    assert.equal(await pair(), 1);
    const file = location("demo", home);
    await assert.rejects(stat(file), { code: "ENOENT" });
    assert.equal(await pair(), 0);
    assert.equal((await stat(file)).mode & 0o777, 0o600);
    const exchange = ["POST", path, undefined, JSON.stringify({ token: "synthetic" })];
    assert.deepEqual(requests, [exchange, exchange]);
    assert.equal(unexpected, 0);
  },
);
