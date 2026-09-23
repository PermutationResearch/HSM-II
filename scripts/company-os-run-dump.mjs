#!/usr/bin/env node
// Dump everything the ledger holds about one agent run as a single JSON
// document: the run row and lifecycle, execution events, traces with every
// recorded tool step, token and cost totals, spend, background jobs, tool-cycle
// checkpoint digests, plan-step evidence for its task, and governance receipts.
//
//   company-os run <run_id> [--company <company_id>] [--database-url <url>]
//
// The query runs in one READ ONLY transaction (default_transaction_read_only
// is forced on) under the run's tenant context, so the dump can never write.
// The database URL comes from --database-url, then the environment
// (HSM_COMPANY_OS_DATABASE_URL, DATABASE_URL), then the env files listed in
// config/env-files.txt, the same contract the launcher and hsm_console read.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const SCHEMA = "hsm.company_os.run_dump.v1";

function fail(message, code = 1) {
  process.stderr.write(`company-os run: ${message}\n`);
  process.exit(code);
}

function usage() {
  process.stdout.write(
    "Usage: company-os run <run_id> [--company <company_id>] [--database-url <url>]\n\n" +
      "Prints one JSON document with the run, its lifecycle and execution events,\n" +
      "traces and tool steps, tokens, spend, background jobs, checkpoint digests,\n" +
      "plan-step evidence and governance receipts. Read-only.\n",
  );
}

function parseArgs(argv) {
  const options = { runId: null, companyId: null, databaseUrl: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "-h" || arg === "--help") {
      usage();
      process.exit(0);
    } else if (arg === "--json") {
      // JSON is the only output format; accepted for the CLI --json convention.
    } else if (arg === "--company" || arg === "--database-url") {
      const value = argv[index + 1];
      if (!value) fail(`${arg} needs a value`, 2);
      if (arg === "--company") options.companyId = value;
      else options.databaseUrl = value;
      index += 1;
    } else if (arg.startsWith("-")) {
      fail(`unknown option ${arg}`, 2);
    } else if (!options.runId) {
      options.runId = arg;
    } else {
      fail(`unexpected argument ${arg}`, 2);
    }
  }
  if (!options.runId) {
    usage();
    process.exit(2);
  }
  if (!UUID.test(options.runId)) fail("run_id must be a UUID", 2);
  if (options.companyId && !UUID.test(options.companyId)) fail("--company must be a UUID", 2);
  return options;
}

function envFileValue(name) {
  const listPath = join(ROOT, "config", "env-files.txt");
  if (!existsSync(listPath)) return undefined;
  let value;
  for (const line of readFileSync(listPath, "utf8").split("\n")) {
    const relative = line.trim();
    if (!relative || relative.startsWith("#")) continue;
    const file = join(ROOT, relative);
    if (!existsSync(file)) continue;
    for (const raw of readFileSync(file, "utf8").split("\n")) {
      const match = raw.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)\s*$/);
      if (!match || match[1] !== name) continue;
      // Later files win, as in the launcher and hsm_console.
      value = match[2].replace(/^(['"])(.*)\1$/, "$2");
    }
  }
  return value || undefined;
}

function databaseUrl(explicit) {
  const url =
    explicit ||
    process.env.HSM_COMPANY_OS_DATABASE_URL ||
    process.env.DATABASE_URL ||
    envFileValue("HSM_COMPANY_OS_DATABASE_URL") ||
    envFileValue("DATABASE_URL");
  if (!url) {
    fail(
      "no database URL: pass --database-url or set HSM_COMPANY_OS_DATABASE_URL (the launcher's env files are read too)",
    );
  }
  return url;
}

function psqlBinary() {
  if (process.env.HSM_PSQL) return process.env.HSM_PSQL;
  for (const candidate of [
    "/opt/homebrew/opt/postgresql@16/bin/psql",
    "/usr/local/opt/postgresql@16/bin/psql",
  ]) {
    if (existsSync(candidate)) return candidate;
  }
  return "psql";
}

function runPsql(url, sql, variables) {
  const args = ["-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1"];
  for (const [name, value] of Object.entries(variables)) args.push("-v", `${name}=${value}`);
  args.push("-d", url, "-f", "-");
  const readOnly = "-c default_transaction_read_only=on";
  const result = spawnSync(psqlBinary(), args, {
    input: sql,
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024,
    env: {
      ...process.env,
      PGOPTIONS: [process.env.PGOPTIONS, readOnly].filter(Boolean).join(" "),
    },
  });
  if (result.error) fail(`could not run psql: ${result.error.message}`);
  if (result.status !== 0) fail(`query failed: ${(result.stderr || "").trim() || `exit ${result.status}`}`);
  return result.stdout.trim();
}

const COMPANY_SQL = `SELECT company_id FROM agent_runs WHERE id = :'run'::uuid;\n`;

// One READ ONLY transaction under the run's tenant context. Every section is
// scoped by both company and run; the plan evidence is scoped to the run's task.
const DUMP_SQL = `
BEGIN READ ONLY;
SELECT 1 FROM (SELECT company_set_tenant_context(:'company'::uuid)) AS tenant WHERE false;
WITH r AS (
  SELECT * FROM agent_runs WHERE id = :'run'::uuid AND company_id = :'company'::uuid
)
SELECT jsonb_build_object(
  'schema', '${SCHEMA}',
  'run', (SELECT to_jsonb(r) FROM r),
  'lifecycle', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'version', e.aggregate_version, 'event_type', e.event_type, 'actor', e.actor,
      'reason', e.reason, 'created_at', e.created_at) ORDER BY e.aggregate_version)
    FROM company_run_lifecycle_events e
    WHERE e.company_id = :'company'::uuid AND e.run_id = :'run'::uuid), '[]'::jsonb),
  'execution_events', COALESCE((
    SELECT jsonb_agg(to_jsonb(e) ORDER BY e.event_seq, e.ts)
    FROM run_execution_events e
    WHERE e.company_id = :'company'::uuid AND e.run_id = :'run'::uuid), '[]'::jsonb),
  'traces', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'trace_id', t.id, 'prompt_hash', t.prompt_hash, 'outcome', t.outcome,
      'failure_class', t.failure_class, 'total_turns', t.total_turns,
      'total_tool_calls', t.total_tool_calls, 'total_tokens', t.total_tokens,
      'trace_complete', t.trace_complete, 'created_at', t.created_at,
      'steps', COALESCE((
        SELECT jsonb_agg(jsonb_build_object(
          'turn', s.turn, 'step_kind', s.step_kind, 'tool_name', s.tool_name,
          'input', s.input, 'output', s.output,
          'stored_output_sha256', CASE WHEN s.output IS NULL THEN NULL
            ELSE encode(sha256(convert_to(s.output::text, 'UTF8')), 'hex') END,
          'latency_ms', s.latency_ms, 'created_at', s.created_at)
          ORDER BY s.turn, s.created_at, s.id)
        FROM agent_run_trace_steps s WHERE s.trace_id = t.id), '[]'::jsonb))
      ORDER BY t.created_at)
    FROM agent_run_traces t
    WHERE t.company_id = :'company'::uuid AND t.run_id = :'run'::uuid), '[]'::jsonb),
  -- Two recorded sources, reported side by side and never added together:
  -- gateway rows for calls routed through the Company LLM gateway, and the
  -- token fields the run's own execution events carry.
  'tokens', jsonb_build_object(
    'llm_gateway_events', (
      SELECT jsonb_build_object(
        'calls', count(*),
        'prompt_tokens', COALESCE(sum(g.prompt_tokens), 0),
        'completion_tokens', COALESCE(sum(g.completion_tokens), 0),
        'total_tokens', COALESCE(sum(g.total_tokens), 0),
        'cost_usd', COALESCE(sum(g.cost_usd), 0),
        'models', COALESCE(jsonb_agg(DISTINCT g.model) FILTER (WHERE g.model IS NOT NULL), '[]'::jsonb))
      FROM llm_gateway_events g
      WHERE g.company_id = :'company'::uuid AND g.run_id = :'run'::uuid),
    'run_execution_events', (
      SELECT jsonb_build_object(
        'events_with_tokens', count(*) FILTER (WHERE e.total_tokens IS NOT NULL),
        'prompt_tokens', COALESCE(sum(e.prompt_tokens), 0),
        'completion_tokens', COALESCE(sum(e.completion_tokens), 0),
        'total_tokens', COALESCE(sum(e.total_tokens), 0),
        'cost_usd', COALESCE(sum(e.cost_usd), 0))
      FROM run_execution_events e
      WHERE e.company_id = :'company'::uuid AND e.run_id = :'run'::uuid)),
  'spend', COALESCE((
    SELECT jsonb_agg(to_jsonb(s) ORDER BY s.created_at)
    FROM spend_events s
    WHERE s.company_id = :'company'::uuid AND s.run_id = :'run'::uuid), '[]'::jsonb),
  'background_jobs', COALESCE((
    SELECT jsonb_agg(to_jsonb(j) ORDER BY j.created_at)
    FROM company_os_background_jobs j
    WHERE j.company_id = :'company'::uuid AND j.run_id = :'run'::uuid), '[]'::jsonb),
  'tool_cycle_checkpoints', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'cycle_session_id', c.cycle_session_id, 'cycle_turn', c.cycle_turn,
      'sequence', c.sequence, 'record_kind', c.record_kind,
      'record_digest', c.record_digest, 'public_metadata', c.public_metadata,
      'created_at', c.created_at) ORDER BY c.cycle_turn, c.sequence)
    FROM company_tool_cycle_checkpoints c
    WHERE c.company_id = :'company'::uuid AND c.run_id = :'run'::uuid), '[]'::jsonb),
  'plan_evidence', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'seq', te.seq, 'event_type', te.event_type, 'actor', te.actor,
      'payload', te.payload, 'created_at', te.created_at) ORDER BY te.seq)
    FROM task_events te, r
    WHERE te.company_id = :'company'::uuid AND te.task_id = r.task_id
      AND te.event_type IN ('executable_plan_step_result', 'executable_plan_step_evidence')),
    '[]'::jsonb),
  'receipts', COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
      'id', g.id, 'actor', g.actor, 'action', g.action, 'subject_type', g.subject_type,
      'severity', g.severity, 'created_at', g.created_at) ORDER BY g.created_at, g.id)
    FROM governance_events g
    WHERE g.company_id = :'company'::uuid AND g.subject_id = :'run'), '[]'::jsonb)
)::text;
COMMIT;
`;

function main() {
  const options = parseArgs(process.argv.slice(2));
  const url = databaseUrl(options.databaseUrl);
  const companyId =
    options.companyId || runPsql(url, COMPANY_SQL, { run: options.runId }).split("\n")[0].trim();
  if (!companyId) {
    fail(`run ${options.runId} not found (or not visible without --company)`);
  }
  if (!UUID.test(companyId)) fail(`unexpected company id for run: ${companyId}`);
  const output = runPsql(url, DUMP_SQL, { run: options.runId, company: companyId });
  let dump;
  try {
    dump = JSON.parse(output);
  } catch (error) {
    fail(`could not parse the dump: ${error.message}`);
  }
  if (!dump.run) fail(`run ${options.runId} not found for company ${companyId}`);
  process.stdout.write(`${JSON.stringify(dump, null, 2)}\n`);
}

main();
