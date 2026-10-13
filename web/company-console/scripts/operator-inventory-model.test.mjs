import assert from "node:assert/strict";
import test from "node:test";
import { parseExtensionList, parseExtensionInspection, parseExtensionManifest, parseExtensionBlob,
  parseRecoveryExecutions, parseRustSpaceReport, readInventoryResponse } from "../app/lib/operator-inventory-model.ts";

const extension = { id:"row", extensionId:"com.example.tool", version:"1.0.0", status:"staged", generationEpoch:3,
  requestedCapabilities:["company:read"], grantedCapabilities:[] };
const recovery = { id:"execution", proposal_task_id:"proposal", failed_task_id:"failed", action:"retry", status:"pending", attempt_count:2 };
const storage = { schema:"hsm.company_os.rust_space.v1", available:false, generated_at:"2026-10-07T00:00:00Z", entries:[], cleanup:{available:false,reason:"No workspace"} };

test("extension inventory preserves identity, grants and generation; malformed grants fail closed", () => {
  const [row] = parseExtensionList({ extensions:[extension] });
  assert.equal(row.extensionId, extension.extensionId);
  assert.equal(row.generationEpoch, 3);
  assert.deepEqual(row.requestedCapabilities, ["company:read"]);
  assert.throws(() => parseExtensionList({extensions:[{...extension, grantedCapabilities:[12]}]}), /must contain strings/);
  assert.throws(() => parseExtensionList({extensions:[{...extension, generationEpoch:-1}]}), /nonnegative integer/);
  assert.throws(() => parseExtensionList({extensions:"unexpected"}), /extensions list/);
});
test("extension manifest, inspection and upload boundaries validate their real contracts", () => {
  assert.deepEqual(parseExtensionManifest('{"spec":{"id":"tool"}}'), {spec:{id:"tool"}});
  assert.throws(() => parseExtensionManifest("[]"), /JSON object/);
  assert.deepEqual(parseExtensionBlob({artifact_id:"artifact",content_digest:"digest"}), {artifactId:"artifact",contentDigest:"digest"});
  assert.throws(() => parseExtensionBlob({artifact_id:17,content_digest:"digest"}), /artifact_id/);
  assert.deepEqual(parseExtensionInspection({contract:{spec:{}},permissions:{granted:[]},dependencies:{available:true},artifacts:[]}).artifacts, []);
  assert.throws(() => parseExtensionInspection({contract:{},permissions:[],dependencies:{},artifacts:[]}), /permissions/);
});
test("recovery parsing maps wire identifiers and timestamps without inventing successful actions", () => {
  const [row] = parseRecoveryExecutions({ executions:[{...recovery,last_error:"failure",next_attempt_at:"2026-10-08T00:00:00Z"}] });
  assert.equal(row.failedTaskId, "failed");
  assert.equal(row.attemptCount, 2);
  assert.equal(row.lastError, "failure");
  assert.equal(row.appliedAt, null);
  assert.throws(() => parseRecoveryExecutions({executions:[{...recovery,attempt_count:"2"}]}), /attempt_count/);
  assert.throws(() => parseRecoveryExecutions({}), /executions list/);
});
test("Rust inventory validates version and the cleanup command contract", () => {
  assert.equal(parseRustSpaceReport(storage).available, false);
  const report = parseRustSpaceReport({...storage,available:true,
    workspace:{label:"Company OS",path_hint:".",target_directory:"./target"},
    entries:[{id:"workspace-target",label:"Build artifacts",kind:"rebuildable",path_hint:"./target",exists:true,
      bytes:4096,files:2,directories:1,visited_entries:3,unreadable_entries:0,complete:true,available_bytes:8192}],
    cleanup:{available:true,command:"cargo clean",estimated_bytes:4096,target_directory:"./target"}});
  assert.equal(report.entries[0].bytes, 4096);
  assert.equal(report.cleanup.command, "cargo clean");
  assert.throws(() => parseRustSpaceReport({...storage,schema:"future"}), /Unsupported/);
  assert.throws(() => parseRustSpaceReport({...storage,cleanup:{available:true}}), /cleanup.command/);
  assert.throws(() => parseRustSpaceReport({...storage,available:true}), /workspace/);
});
test("Rust inventory carries a capped scan's lower-bound cleanup estimate and drops unknown labels", () => {
  const cleanup = {available:false,reason:"busy",estimated_bytes:4096};
  assert.equal(parseRustSpaceReport({...storage,cleanup:{...cleanup,estimate:"lower_bound"}}).cleanup.estimate, "lower_bound");
  assert.equal(parseRustSpaceReport({...storage,cleanup:{...cleanup,estimate:"exact"}}).cleanup.estimate, "exact");
  assert.equal(parseRustSpaceReport({...storage,cleanup:{...cleanup,estimate:"guess"}}).cleanup.estimate, undefined);
});
test("HTTP decoding rejects malformed success and preserves server error messages", async () => {
  assert.deepEqual(await readInventoryResponse(new Response('{"executions":[]}')), {executions:[]});
  await assert.rejects(readInventoryResponse(new Response("[]")), /JSON object/);
  await assert.rejects(readInventoryResponse(new Response('{"error":"company denied"}', {status:403})), /company denied/);
});
