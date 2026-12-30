import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { get } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { origin } from "./sdk-origin.mjs";

test("SDK origin serves only local traffic with a verified TLS name", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "sdk-tls-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const crt = join(dir, "origin.crt");
  const key = join(dir, "origin.key");
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=allowed.test",
      "-addext",
      "subjectAltName=DNS:allowed.test,IP:127.0.0.1",
      "-keyout",
      key,
      "-out",
      crt,
    ],
    { stdio: "ignore" },
  );
  const cert = readFileSync(crt);
  const fixture = await origin("127.0.0.1", { key: readFileSync(key), cert }, 0);
  t.after(fixture.close);
  const read = (servername) =>
    new Promise((resolve, reject) => {
      get(
        {
          hostname: "127.0.0.1",
          servername,
          port: fixture.https,
          path: "/headers",
          ca: cert,
          headers: { "x-token": "made-up" },
        },
        (res) => {
          let text = "";
          res.on("data", (d) => (text += d));
          res.on("end", () => resolve(text));
        },
      ).on("error", reject);
    });
  assert.equal(await fetch(`http://127.0.0.1:${fixture.http}`).then((r) => r.text()), "ok");
  assert.equal(JSON.parse(await read("allowed.test")).headers["x-token"], "made-up");
  await assert.rejects(read("wrong.test"), { code: "ERR_TLS_CERT_ALTNAME_INVALID" });
});
