import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
import { writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { lab } from "../agent/chat-bench.mjs";

test(
  "Blood owns and reopens a local session through Look without Pi",
  {
    skip: !process.env.AGENT_BIN || !process.env.BTERM,
  },
  async (t) => {
    const l = await lab(t, [{ say: "first answer" }, { say: "second answer" }]);
    const shim = join(l.root, "engine");
    await writeFile(shim, '#!/bin/sh\nexec "$AGENT_BIN" "$@" --model m --url "$TEST_URL"\n', {
      mode: 0o700,
    });
    const env = {
      ...l.env,
      HOME: l.root,
      CODE_AGENT_BIN: shim,
      TEST_URL: l.url,
      PATH: "/usr/bin:/bin",
    };
    let exports = 0;
    const sink = createServer((req, res) => {
      exports++;
      res.end("{}");
    }).listen(0, "127.0.0.1");
    await once(sink, "listening");
    t.after(() => sink.close());
    env.OTEL_EXPORTER_OTLP_ENDPOINT = `http://127.0.0.1:${sink.address().port}`;
    env.OTEL_SDK_DISABLED = "false";
    async function ask(line) {
      const child = spawn(
        join(dirname(process.env.BTERM), "look"),
        ["chat-link", "bterm://chat/roam-local/example"],
        { cwd: l.src, env },
      );
      let log = "";
      for (const stream of [child.stdout, child.stderr])
        stream.on("data", (chunk) => {
          log += chunk;
        });
      child.stdin.end(line + "\n");
      const [status] = await once(child, "close");
      assert.equal(status, 0, log);
      return log;
    }
    assert.match(await ask("remember this"), /first answer/);
    assert.match(await ask("continue"), /second answer/);
    assert.equal(exports, 0);
    assert.deepEqual(l.requests, [
      ["POST", "/v1/chat/completions"],
      ["POST", "/v1/chat/completions"],
    ]);
    assert.match(JSON.stringify(l.asked.at(-1).body.messages), /remember this/);
  },
);
