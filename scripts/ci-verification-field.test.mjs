import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { company, ledger } from "./ci-verification-postgres.mjs";

test("agent independently checks exact evidence, current task state, application and the terminal chain", async (t) => {
  const { sql, env } = ledger(t);
  const bytes = "independent field inspection";
  const digest = createHash("sha256").update(bytes).digest("hex");
  const migration = (name) => readFileSync("migrations/" + name + ".sql", "utf8");
  const hash = migration("20260728010000__company_ledger_roles_and_terminal_receipts").match(
    /CREATE OR REPLACE FUNCTION company_terminal_receipt_hash\([\s\S]*?'hex'\);/,
  )[0];
  const verify = migration("20260728070000__flywheel_exploration_outcome_lineage").match(
    /CREATE OR REPLACE FUNCTION company_flywheel_verify_terminal_receipt_prefix\([\s\S]*?END \$\$;/,
  )[0];
  sql(`CREATE ROLE hsm_company_migration_owner;
 ALTER TABLE tasks ADD state text, ADD terminal_generation bigint, ADD terminal_run_id uuid;
 CREATE TABLE customer_requests(company_id uuid,id uuid,task_id uuid,status text);
 CREATE TABLE governance_events(company_id uuid,subject_id uuid,id uuid,origin text,subject_type text,action text,payload jsonb);
 CREATE TABLE company_task_state_events(company_id uuid,task_id uuid,aggregate_version bigint);
 CREATE TABLE company_terminal_receipts(id uuid,company_id uuid,task_id uuid,run_id uuid,sequence bigint,terminal_generation bigint,terminal_state text,receipt_kind text,previous_hash text,payload jsonb,receipt_hash text);
 ${hash}
 ${verify}
 INSERT INTO tasks VALUES ('${company}','${company}','done',1,null);
 INSERT INTO customer_requests SELECT company_id,id,id,'linked' FROM tasks;
 INSERT INTO company_task_state_events SELECT company_id,id,2 FROM tasks;
 INSERT INTO company_terminal_receipts SELECT id,company_id,id,null,1,1,'done','terminal_settled',repeat('0',64),'{}',
 company_terminal_receipt_hash(id,company_id,1,id,null,1,'done','terminal_settled',repeat('0',64),'{}') FROM tasks;
 INSERT INTO governance_events SELECT company_id,id,id,'system','customer_request','customer_request_field_outcome_attested',
 jsonb_build_object('task_id',task_id,'terminal_receipt_id',id,'terminal_receipt_hash',receipt_hash,'evidence_sha256','${digest}','task_state_version',2,'reviewer_membership_id',id)
 FROM company_terminal_receipts;`);
  let healthy = true;
  const server = createServer((req, res) => {
    res.writeHead(req.method === "GET" && req.url === "/api/company/health" ? 200 : 403);
    res.end(JSON.stringify({ service: "company-os", probe_ok: healthy, postgres_ok: true }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));
  function probe(input = bytes) {
    return new Promise((resolve, reject) => {
      const child = spawn(process.execPath, ["scripts/ci-verification-field.mjs", company], {
        env: {
          ...env,
          HSM_COMPANY_API_BASE: "http://127.0.0.1:" + server.address().port,
          HSM_COMPANY_ID: company,
        },
        timeout: 10000,
      });
      let output = "",
        error = "";
      child.stdout.on("data", (b) => (output += b));
      child.stderr.on("data", (b) => (error += b));
      child.on("error", reject);
      child.on("close", (code) =>
        code === 0 ? resolve(JSON.parse(output)) : reject(Error(error)),
      );
      child.stdin.end(input);
    });
  }
  assert.equal((await probe()).evidence_sha256, digest);
  await assert.rejects(probe(bytes + " altered"), /No unique/);
  healthy = false;
  await assert.rejects(probe(), /health failed/);
  healthy = true;
  sql("UPDATE company_terminal_receipts SET payload='{\"altered\":true}'");
  await assert.rejects(probe(), /No unique/);
  sql(
    "UPDATE company_terminal_receipts SET payload='{}'; INSERT INTO company_task_state_events SELECT company_id,id,3 FROM tasks;",
  );
  await assert.rejects(probe(), /No unique/);
});
