import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

// Local operator report. One row per bound execution; observations describe the
// whole episode. Settlement alone can never stand in for a measured effect.
export function query(company, sql) {
  if (
    !/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(company) ||
    !process.env.PGHOST ||
    !process.env.PGDATABASE
  )
    throw Error("Set PGHOST and PGDATABASE and supply the company UUID");
  const input = `BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
 SET LOCAL statement_timeout = '10s';
 SET LOCAL app.current_company_id = :'company';
 ${sql}
 COMMIT;`;
  return JSON.parse(
    execFileSync("psql", ["-XqAtw", "-v", "ON_ERROR_STOP=1", "-v", "company=" + company], {
      input,
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      timeout: 15000,
    }),
  );
}
export function outcomes(company) {
  return query(
    company,
    `
 SELECT coalesce(json_agg(report ORDER BY episode_id,execution_binding_id),'[]') FROM (
 SELECT e.id episode_id,b.id execution_binding_id,b.source_digest,b.source_status,
 s.disposition settlement,s.evidence_digest,
 o.event_hash observation_hash,o.body->>'status' observation_status,
 o.body->'measures' episode_measures,
 CASE WHEN o.body->>'status'='censored' THEN 'censored'
 WHEN o.body->>'status'='mature' AND EXISTS (
 SELECT FROM jsonb_array_elements(o.body->'measures') m
 WHERE m#>>'{value,state}'='known' AND m#>>'{value,provenance}'='observed'
 AND nullif(btrim(m#>>'{value,canonical_value}'),'') IS NOT NULL) THEN 'measured'
 WHEN e.outcome_horizon_at<=now() THEN 'overdue' ELSE 'pending' END feedback
 FROM public.company_decision_episodes e
 JOIN public.company_decision_execution_bindings b ON b.company_id=e.company_id AND b.episode_id=e.id
 LEFT JOIN LATERAL (SELECT disposition,evidence_digest FROM public.company_decision_settlement_bindings
 WHERE company_id=b.company_id AND episode_id=b.episode_id AND execution_binding_id=b.id
 ORDER BY source_version DESC LIMIT 1) s ON true
 LEFT JOIN LATERAL (SELECT event_hash,event_document->'body' body FROM public.company_decision_episode_events
 WHERE company_id=e.company_id AND episode_id=e.id AND event_kind='outcome_observed'
 ORDER BY sequence DESC LIMIT 1) o ON true
 WHERE e.company_id=:'company'::uuid) report;`,
  );
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  console.log(JSON.stringify(outcomes(process.argv[2]), null, 2));
