#!/usr/bin/env node
// Synthetic analytics experiment. Never reads Company OS credentials or data.
import { spawnSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const args = process.argv.slice(2);
const command = args.shift() ?? 'help';
const options = { rows: 100000, samples: 5, context: null };

function fail(message) { throw new Error(message); }
function integer(value, min, max, name) {
  if (!/^\d+$/.test(value ?? '') || Number(value) < min || Number(value) > max) {
    fail(`${name} must be an integer from ${min} to ${max}`);
  }
  return Number(value);
}

function docker(argv, input, inherit = false) {
  const result = spawnSync('docker', [
    ...(options.context ? ['--context', options.context] : []), ...argv,
  ], {
    cwd: root, input, encoding: 'utf8', maxBuffer: 128 * 1024 * 1024,
    timeout: inherit ? 600000 : 180000,
    stdio: inherit ? 'inherit' : 'pipe',
  });
  if (result.error || result.status !== 0) {
    fail(`docker ${argv.slice(0, 2).join(' ')} failed: ${result.error?.message ?? result.stderr ?? result.status}`);
  }
  return result.stdout?.trim() ?? '';
}

function compose(argv, input, inherit = false) {
  return docker(['compose', '--env-file', '/dev/null', '-p', 'hsm-pgrust-pilot',
    '-f', join(root, 'docker-compose.pgrust-pilot.yml'), ...argv], input, inherit);
}

function sql(service, body) {
  return compose(['exec', '-T', service, 'psql', '-X', '-q', '-A', '-t',
    '-v', 'ON_ERROR_STOP=1', '-U', 'pilot', '-d', 'hsm_pgrust_pilot'],
  `SET statement_timeout = '90s'; SET timezone = 'UTC';\n${body}\n`);
}

function fixture(rows) {
  const workflows = ['invoice_review', 'maintenance_dispatch', 'board_minutes', 'research'];
  const lines = [];
  for (let i = 1; i <= rows; i++) {
    const day = new Date(Date.UTC(2026, 0, 1 + i % 180)).toISOString().slice(0, 10);
    lines.push([i, 1 + i % 17, workflows[i % 4], i % 11 === 0 ? 'failure' : 'success',
      day, 1000 + i % 100000, i % 3 === 0 ? 100 + i % 900000 : 0].join('\t'));
  }
  return `${lines.join('\n')}\n`;
}

const queries = readFileSync(join(root, 'scripts/pgrust-pilot/queries.sql'), 'utf8')
  .split('-- name: ').slice(1).map(block => {
    const newline = block.indexOf('\n');
    return { name: block.slice(0, newline).trim(), sql: block.slice(newline).trim() };
  });
const digest = value => createHash('sha256').update(value).digest('hex');
const median = values => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};

function run() {
  const id = `pilot_${randomUUID().replaceAll('-', '')}`;
  const reportDir = resolve(root, 'runs/pgrust-pilot', id);
  const report = {
    schema_version: 1, status: 'running', started_at: new Date().toISOString(),
    synthetic_only: true, rows: options.rows, samples: options.samples,
    context: options.context ?? 'current',
    methodology: 'Sequential EXPLAIN ANALYZE execution time; one warmup per query. Synthetic single-client compatibility pilot, not a production or Graviton4 benchmark.',
    engines: {}, results: [],
  };
  mkdirSync(reportDir, { recursive: true });
  try {
    for (const service of ['postgres', 'pgrust']) {
      const version = sql(service, 'SELECT version();');
      const database = sql(service, 'SELECT current_database();');
      if (database !== 'hsm_pgrust_pilot') fail(`Wrong database on ${service}`);
      if (service === 'pgrust' ? !/pgrust/i.test(version) : !/^PostgreSQL 18\.3\b/.test(version)) {
        fail(`Unexpected ${service} identity: ${version}`);
      }
      const container = compose(['ps', '-q', service]);
      const imageId = docker(['inspect', '--format', '{{.Image}}', container]);
      report.engines[service] = {
        version, image_id: imageId,
        architecture: docker(['image', 'inspect', '--format', '{{.Architecture}}', imageId]),
        repo_digests: docker(['image', 'inspect', '--format', '{{json .RepoDigests}}', imageId]),
        settings: sql(service, `SELECT name, setting FROM pg_settings WHERE name IN
          ('fsync', 'synchronous_commit', 'shared_buffers', 'work_mem', 'max_parallel_workers_per_gather') ORDER BY name;`),
      };
    }
    const data = fixture(options.rows);
    report.fixture_sha256 = digest(data);
    report.queries_sha256 = digest(JSON.stringify(queries));
    const targets = [
      { service: 'postgres', layout: 'heap', schema: `${id}_heap` },
      { service: 'pgrust', layout: 'heap', schema: `${id}_heap` },
      { service: 'pgrust', layout: 'columnar', schema: `${id}_columnar` },
    ];
    for (const target of targets) {
      const { service, layout, schema } = target;
      if (layout === 'columnar') {
        const method = sql(service, "SELECT amname FROM pg_am WHERE amname = 'cbstore';");
        if (!method) sql(service, 'CREATE ACCESS METHOD cbstore TYPE TABLE HANDLER heap_tableam_handler;');
      }
      console.log(`Loading ${options.rows} synthetic events: ${service}/${layout}`);
      sql(service, `BEGIN; CREATE SCHEMA ${schema};
        CREATE TABLE ${schema}.events (
          event_id bigint NOT NULL, company_id integer NOT NULL, workflow text NOT NULL,
          outcome text NOT NULL, occurred_on date NOT NULL, cost_microusd bigint NOT NULL,
          approval_ms bigint NOT NULL
        ) ${layout === 'columnar' ? "USING cbstore WITH (codec = 'lz4')" : 'USING heap'};
        COPY ${schema}.events FROM STDIN;
${data}\\.
COMMIT;
ANALYZE ${schema}.events;`);
      const count = sql(service, `SELECT count(*) FROM ${schema}.events;`);
      if (count !== String(options.rows)) fail(`Row count mismatch on ${service}/${layout}: ${count}`);
    }
    for (const query of queries) {
      let expected;
      for (const target of targets) {
        const { service, layout, schema } = target;
        const prefix = `SET search_path = ${schema}, pg_catalog;\n`;
        const result = sql(service, `${prefix}${query.sql}`);
        if (expected === undefined) expected = result;
        if (result !== expected) fail(`Result mismatch: ${query.name} on ${service}/${layout}`);
        const times = [];
        for (let sample = 0; sample <= options.samples; sample++) {
          const explained = sql(service, `${prefix}EXPLAIN (ANALYZE, FORMAT JSON) ${query.sql}`);
          const plan = JSON.parse(explained);
          const elapsed = plan[0]?.['Execution Time'];
          if (!Number.isFinite(elapsed) || elapsed < 0) fail(`Missing execution time: ${service}/${layout}`);
          if (sample > 0) times.push(elapsed);
          if (sample === 0) writeFileSync(join(reportDir, `${service}-${layout}-${query.name}-plan.json`), explained);
        }
        const entry = { engine: service, layout, query: query.name, results_match: true,
          result_sha256: digest(result), execution_ms: times, median_ms: median(times) };
        report.results.push(entry);
        console.log(`${service}/${layout} ${query.name}: ${entry.median_ms.toFixed(3)} ms median; results match`);
      }
    }
    report.status = 'passed';
  } catch (error) {
    report.status = 'failed';
    report.error = error.message;
    throw error;
  } finally {
    report.finished_at = new Date().toISOString();
    writeFileSync(join(reportDir, 'report.json'), `${JSON.stringify(report, null, 2)}\n`);
    console.log(`Evidence: ${join(reportDir, 'report.json')}`);
  }
}

try {
  while (args.length) {
    const flag = args.shift();
    const value = args.shift();
    if (flag === '--rows') options.rows = integer(value, 1, 1000000, flag);
    else if (flag === '--samples') options.samples = integer(value, 1, 20, flag);
    else if (flag === '--context' && /^[a-zA-Z0-9_.-]+$/.test(value ?? '')) options.context = value;
    else fail(`Unknown or invalid argument: ${flag}`);
  }
  if (command === 'help' || command === '--help') {
    console.log('Usage: node scripts/company-os-pgrust-pilot.mjs <up|run|status|stop> [--context NAME] [--rows 100000] [--samples 5]\nup: start isolated databases; run: load synthetic data, compare results and timings; stop: retain volumes.');
  } else if (command === 'up') compose(['up', '-d', '--wait', '--wait-timeout', '180'], undefined, true);
  else if (command === 'status') compose(['ps'], undefined, true);
  else if (command === 'stop') compose(['stop'], undefined, true);
  else if (command === 'run') run();
  else fail(`Unknown command: ${command}`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
