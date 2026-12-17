import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtempSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawn, execFileSync } from "node:child_process";

test("experience cycle checks company approval, complete disjoint exports and pinned inputs before any model load", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "experience-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const fixture = JSON.parse(
    execFileSync(
      "python3",
      [
        "-B",
        "-c",
        `from test_company_os_local_lora import DatasetFixture
from pathlib import Path
import json,sys
f=DatasetFixture(Path(sys.argv[1]))
print(json.dumps(dict(manifest=f.manifest,shards=f.shards,manifest_digest=f.manifest_digest)))`,
        root,
      ],
      { cwd: "scripts/meta-harness", encoding: "utf8" },
    ),
  );
  const company = fixture.manifest.company_id;
  const preview = { ...fixture, dataset_id: company, reviewed_by: "owner", decision: "reject" };
  const server = createServer((req, res) => {
    const rootPath = "/api/company/companies/" + company + "/model-training/datasets/" + company;
    const routes = {
      [rootPath]: preview,
      [rootPath + "/shards/train"]: fixture.shards.train,
      [rootPath + "/shards/held_out"]: fixture.shards.held_out,
    };
    const data = routes[req.url];
    res.writeHead(
      req.method === "GET" && data && req.headers.authorization === "Bearer fixture" ? 200 : 403,
    );
    res.end(JSON.stringify(data));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  const out = join(root, "candidate");
  function run() {
    return new Promise((resolve, reject) => {
      const child = spawn(
        "python3",
        [
          "-I",
          "-B",
          "scripts/meta-harness/company_os_local_lora.py",
          "cycle",
          "--company",
          company,
          "--dataset",
          company,
          "--manifest-digest",
          fixture.manifest_digest,
          "--base",
          join(root, "absent-base"),
          "--base-digest",
          "sha256:" + "a".repeat(64),
          "--output",
          out,
        ],
        {
          env: {
            PATH: process.env.PATH,
            HSM_COMPANY_API_BASE: "http://127.0.0.1:" + server.address().port,
            HSM_TRAINING_READ_TOKEN: "fixture",
          },
          timeout: 10000,
        },
      );
      let message = "";
      child.stderr.on("data", (b) => (message += b));
      child.on("error", reject);
      child.on("close", (code) => resolve({ code, message }));
    });
  }
  let failure = await run();
  assert.equal(failure.code, 1);
  assert.match(failure.message, /dataset approval required/);
  preview.decision = "approve";
  assert.match((await run()).message, /absent-base/);
  fixture.shards.held_out.content.examples[0].completion = "unauthorized";
  assert.match((await run()).message, /trusted split digest/);
  assert.equal(existsSync(out), false);
});
