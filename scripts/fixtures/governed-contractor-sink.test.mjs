import test from "node:test";
import assert from "node:assert/strict";
import { chmod, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawn } from "node:child_process";
import { once } from "node:events";

import { startGovernedContractorSink } from "./governed-contractor-sink.mjs";

const CONTROL_TOKEN = "fixture-control-token";

async function fixture(t) {
  const storageRoot = await mkdtemp(join(tmpdir(), "governed-contractor-sink-"));
  await chmod(storageRoot, 0o700);
  const sink = await startGovernedContractorSink({
    host: "127.0.0.1", port: 0, storageRoot, controlToken: CONTROL_TOKEN,
  });
  t.after(async () => {
    await sink.close();
    await rm(storageRoot, { recursive: true, force: true });
  });
  return { sink, storageRoot };
}

async function assign(baseUrl, body, control) {
  return fetch(`${baseUrl}/assignments`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...(control ? {
        "x-governed-sink-control-token": CONTROL_TOKEN,
        "x-governed-sink-control": control,
      } : {}),
    },
    body: JSON.stringify(body),
  });
}

const request = {
  operation_id: "operation-1",
  idempotency_key: "company-a:assignment-1",
  contractor_id: "synthetic-contractor",
  work_order: { title: "Inspect synthetic fixture", priority: "normal" },
};

test("identical retries count attempts but create exactly one external effect", async (t) => {
  const { sink } = await fixture(t);
  const first = await assign(sink.baseUrl, request);
  assert.equal(first.status, 201);
  const second = await assign(sink.baseUrl, request);
  assert.equal(second.status, 200);
  const replay = await second.json();
  assert.equal(replay.replayed, true);

  const state = await (await fetch(`${sink.baseUrl}/state`)).json();
  assert.deepEqual(state.totals, { attempts: 2, effects: 1 });
  assert.equal(state.assignments[0].operation_id, request.operation_id);
});

test("conflicting operation or idempotency-key reuse is refused", async (t) => {
  const { sink } = await fixture(t);
  assert.equal((await assign(sink.baseUrl, request)).status, 201);

  const changedBytes = { ...request, work_order: { ...request.work_order, priority: "urgent" } };
  const sameOperation = await assign(sink.baseUrl, changedBytes);
  assert.equal(sameOperation.status, 409);
  assert.equal((await sameOperation.json()).code, "idempotency_conflict");

  const sameKey = await assign(sink.baseUrl, { ...changedBytes, operation_id: "operation-2" });
  assert.equal(sameKey.status, 409);
  assert.equal((await sameKey.json()).code, "idempotency_conflict");

  const state = await (await fetch(`${sink.baseUrl}/state`)).json();
  assert.equal(state.totals.effects, 1);
  assert.equal(state.totals.attempts, 3);
});

test("accept-then-drop remains authoritatively queryable after restart", async (t) => {
  const { sink, storageRoot } = await fixture(t);
  await assert.rejects(assign(sink.baseUrl, request, "accept_then_drop"));
  await sink.close();

  const restarted = await startGovernedContractorSink({
    host: "127.0.0.1", port: 0, storageRoot, controlToken: CONTROL_TOKEN,
  });
  t.after(() => restarted.close());
  const lookup = await fetch(`${restarted.baseUrl}/assignments/${request.operation_id}`);
  assert.equal(lookup.status, 200);
  const assignment = await lookup.json();
  assert.equal(assignment.state, "accepted");
  assert.equal(assignment.effect_count, 1);
  const state = await (await fetch(`${restarted.baseUrl}/state`)).json();
  assert.deepEqual(state.totals, { attempts: 1, effects: 1 });
});

async function spawnSink(storageRoot) {
  const child = spawn(process.execPath, [
    new URL("./governed-contractor-sink.mjs", import.meta.url).pathname,
    "--host", "127.0.0.1", "--port", "0", "--storage-root", storageRoot,
  ], {
    stdio: ["ignore", "pipe", "pipe"],
    env: { PATH: process.env.PATH, HSM_GOVERNED_SINK_CONTROL_TOKEN: CONTROL_TOKEN },
  });
  let stderr = "";
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const [chunk] = await once(child.stdout, "data");
  const announcement = JSON.parse(chunk.toString().trim());
  return { child, baseUrl: announcement.base_url, stderr: () => stderr };
}

test("an accepted assignment survives an ungraceful sink process crash", async (t) => {
  const storageRoot = await mkdtemp(join(tmpdir(), "governed-contractor-crash-"));
  await chmod(storageRoot, 0o700);
  t.after(() => rm(storageRoot, { recursive: true, force: true }));
  const first = await spawnSink(storageRoot);
  await assert.rejects(assign(first.baseUrl, request, "accept_then_drop"));
  first.child.kill("SIGKILL");
  const [exitCode, signal] = await once(first.child, "exit");
  assert.equal(exitCode, null);
  assert.equal(signal, "SIGKILL");
  assert.equal(first.stderr(), "");

  const recovered = await spawnSink(storageRoot);
  t.after(() => recovered.child.kill("SIGKILL"));
  const lookup = await fetch(`${recovered.baseUrl}/assignments/${request.operation_id}`);
  assert.equal(lookup.status, 200);
  assert.equal((await lookup.json()).state, "accepted");
  const state = await (await fetch(`${recovered.baseUrl}/state`)).json();
  assert.deepEqual(state.totals, { attempts: 1, effects: 1 });
  recovered.child.kill("SIGTERM");
  const [recoveredExit] = await once(recovered.child, "exit");
  assert.equal(recoveredExit, 0, recovered.stderr());
});

test("drop before durable acceptance remains absent and never fabricates success", async (t) => {
  const { sink } = await fixture(t);
  await assert.rejects(assign(sink.baseUrl, request, "drop_before_acceptance"));
  const lookup = await fetch(`${sink.baseUrl}/assignments/${request.operation_id}`);
  assert.equal(lookup.status, 404);
  const state = await (await fetch(`${sink.baseUrl}/state`)).json();
  assert.deepEqual(state.totals, { attempts: 1, effects: 0 });
});

test("startup accepts only loopback binding and an explicit private storage root", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "governed-contractor-policy-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await chmod(root, 0o700);
  await assert.rejects(startGovernedContractorSink({
    host: "0.0.0.0", port: 0, storageRoot: root, controlToken: CONTROL_TOKEN,
  }), /loopback/);
  await assert.rejects(startGovernedContractorSink({
    host: "127.0.0.1", port: 0, controlToken: CONTROL_TOKEN,
  }), /storage root/);
  await chmod(root, 0o755);
  await assert.rejects(startGovernedContractorSink({
    host: "127.0.0.1", port: 0, storageRoot: root, controlToken: CONTROL_TOKEN,
  }), /private/);
});
