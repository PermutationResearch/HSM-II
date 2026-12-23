import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";
import { query } from "./ci-verification-outcomes.mjs";

// A positive observation never calls the mutation route. Supply the independently
// retrieved field evidence on stdin. Neither the bytes nor the reviewer leave this process.
export async function verifyField(company, request, stream, base) {
  if (!/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(request))
    throw Error("Expected request UUID");
  const url = new URL("/api/company/health", base);
  if (
    !["127.0.0.1", "[::1]"].includes(url.hostname) ||
    !["http:", "https:"].includes(url.protocol) ||
    url.username ||
    url.password
  )
    throw Error("Expected loopback Company OS");
  const response = await fetch(url, { redirect: "error", signal: AbortSignal.timeout(5000) });
  const health = await response.json();
  if (
    !response.ok ||
    health.service !== "company-os" ||
    health.probe_ok !== true ||
    health.postgres_ok !== true
  )
    throw Error("Company OS health failed");
  const hash = createHash("sha256");
  let size = 0;
  for await (const chunk of stream) {
    size += chunk.length;
    hash.update(chunk);
  }
  if (!size) throw Error("Missing independent field evidence");
  const digest = hash.digest("hex");
  const result = query(
    company,
    `SELECT coalesce(json_agg(proof),'[]') FROM (
 SELECT r.id request_id,t.id task_id,c.id terminal_receipt_id,c.receipt_hash,g.id attestation_id
 FROM public.customer_requests r
 JOIN public.tasks t ON t.company_id=r.company_id AND t.id=r.task_id
 JOIN public.company_terminal_receipts c ON c.company_id=t.company_id AND c.task_id=t.id
 AND c.terminal_generation=t.terminal_generation AND c.terminal_state=t.state
 AND c.run_id IS NOT DISTINCT FROM t.terminal_run_id AND c.receipt_kind='terminal_settled'
 JOIN public.governance_events g ON g.company_id=t.company_id AND g.subject_id=r.id
 AND g.subject_type='customer_request' AND g.origin='system' AND g.action='customer_request_field_outcome_attested'
 WHERE r.company_id=:'company'::uuid AND r.id='${request}'::uuid AND r.status='linked' AND t.state='done'
 AND g.payload->>'task_id'=t.id::text
 AND g.payload->>'terminal_receipt_id'=c.id::text AND g.payload->>'terminal_receipt_hash'=c.receipt_hash
 AND g.payload->>'evidence_sha256'='${digest}' AND nullif(g.payload->>'reviewer_membership_id','') IS NOT NULL
 AND g.payload->>'task_state_version'=(SELECT max(aggregate_version)::text FROM public.company_task_state_events v WHERE v.company_id=t.company_id AND v.task_id=t.id)
 AND public.company_flywheel_verify_terminal_receipt_prefix(t.company_id,c.sequence)
 LIMIT 2) proof;`,
  );
  if (result.length !== 1) throw Error("No unique current attestation matches this evidence");
  return { company, health: "ready", ...result[0], evidence_sha256: digest };
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  console.log(
    JSON.stringify(
      await verifyField(
        process.env.HSM_COMPANY_ID,
        process.argv[2],
        process.stdin,
        process.env.HSM_COMPANY_API_BASE,
      ),
    ),
  );
