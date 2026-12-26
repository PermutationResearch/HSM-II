#!/usr/bin/env bash
# Real compiler/review/execution HTTP acceptance on owned PostgreSQL only.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
node --input-type=module <<'JS'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { join, resolve } from 'node:path';
import { migrationDelta, migrations } from './scripts/company-os-integrate.mjs';
import { readBaselineMigrations, verifyPostgres } from './scripts/company-os-integration-postgres.mjs';

const checkout = process.cwd();
const evidenceBase = resolve(process.env.HSM_GOVERNED_ANALYTICS_HTTP_EVIDENCE_DIR ?? '/private/tmp');
mkdirSync(evidenceBase, { recursive: true, mode: 0o700 });
const out = mkdtempSync(join(evidenceBase, 'governed-analytics-http-evidence-'));
const target = resolve(process.env.HSM_CARGO_TARGET_DIR ?? join(checkout, 'target'));
const rows = migrations(join(checkout, 'migrations'));
const base = execFileSync('git', ['rev-parse', '--verify', 'HEAD^{commit}'], { cwd: checkout, encoding: 'utf8' }).trim();
const baseline = execFileSync('git', ['ls-tree', '-r', '--name-only', base, '--', 'migrations'], { cwd: checkout, encoding: 'utf8' })
  .split('\n').filter(path => /^migrations\/\d+__[^/]+\.sql$/.test(path)).map(path => {
    const name = path.slice('migrations/'.length);
    return { name, version: BigInt(name.split('__')[0]).toString() };
  }).sort((a, b) => BigInt(a.version) < BigInt(b.version) ? -1 : 1);
for (const [i, bytes] of readBaselineMigrations(checkout, base, baseline).entries()) {
  baseline[i].checksum = createHash('sha384').update(bytes).digest('hex');
}
const added = migrationDelta(baseline, rows);
const originalMigrations = JSON.stringify(rows);
const gates = [];
const packageDir = join(out, 'test-package');
const packageManifest = join(packageDir, 'Cargo.toml');
const packageLock = join(packageDir, 'Cargo.lock');
const binaryDir = join(out, 'test-binary');
const driver = join(checkout, 'scripts/company-os-governed-analytics-http-driver.mjs');
const binaryEvidence = () => Object.fromEntries(['build', 'executable', 'fresh', 'upgrade']
  .filter(name => existsSync(join(binaryDir, `${name}.json`)))
  .map(name => [name, JSON.parse(readFileSync(join(binaryDir, `${name}.json`), 'utf8'))]));
const hashFile = path => createHash('sha256').update(readFileSync(path)).digest('hex');
const privateFixturePath = process.env.HSM_ENTICY_PROPERTY_FIXTURE
  ? resolve(process.env.HSM_ENTICY_PROPERTY_FIXTURE) : null;
const privateFixture = privateFixturePath
  ? { path: privateFixturePath, sha256: hashFile(privateFixturePath) } : null;
const propertyEnv = privateFixture
  ? [`HSM_ENTICY_PROPERTY_FIXTURE=${privateFixture.path}`, `HSM_ENTICY_PROPERTY_FIXTURE_SHA256=${privateFixture.sha256}`]
  : [];
const lockPackages = path => readFileSync(path, 'utf8').split(/^\[\[package\]\]\s*$/m).slice(1).map(block => {
  const fields = Object.fromEntries([...block.matchAll(/^(name|version|source|checksum) = "([^"\n]*)"$/gm)]
    .map(match => [match[1], match[2]]));
  if (!fields.name || !fields.version) throw new Error('Cargo.lock package identity could not be read');
  return fields;
});
let testPackage;
// verifyPostgres deliberately removes ambient build configuration along with
// credentials. Carry this bounded test profile explicitly in each check argv.
const buildEnv = [`HSM_CARGO_TARGET_DIR=${target}`,
  `HSM_GOVERNED_ANALYTICS_TEST_ARTIFACT_DIR=${join(out, 'tool-evidence')}`,
  'RUSTC_WRAPPER=', 'CARGO_BUILD_RUSTC_WRAPPER=',
  'RUSTC_WORKSPACE_WRAPPER=', 'CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER=',
  'CARGO_PROFILE_DEV_DEBUG=0', 'CARGO_PROFILE_TEST_DEBUG=0',
  'CARGO_PROFILE_TEST_CODEGEN_UNITS=256', 'CARGO_INCREMENTAL=0',
  'HSM_CARGO_ENGINE=cargo', 'HSM_BUILD_QUEUE_TIMEOUT_SECS=7200'];
const checks = [
  { name: 'Governed analytics readonly column capabilities', kind: 'build',
    argv: ['psql', '-Xq', '-v', 'ON_ERROR_STOP=1', '-f',
      join(checkout, 'tests/fixtures/governed_analytics_readonly_capabilities.sql')] },
  // The queue/disk-gated build runs only on fresh. Both runtime gates use
  // the same retained Cargo artifact without another fingerprint or build.
  { name: 'Governed analytics production HTTP executable builds once', kind: 'build',
    timeout_ms: 7260000,
    argv: ['env', ...buildEnv, 'node', driver, 'build', checkout, packageManifest, binaryDir] },
  { name: 'Governed analytics frozen HTTP executable passes all 51 cases', kind: 'runtime',
    timeout_ms: 660000,
    argv: ['env', `HSM_GOVERNED_ANALYTICS_TEST_ARTIFACT_DIR=${join(out, 'tool-evidence')}`,
      'RUST_MIN_STACK=8388608', ...propertyEnv, 'node', driver, 'run', binaryDir] },
];
try {
  const host = execFileSync('rustc', ['-vV'], { cwd: checkout, encoding: 'utf8' })
    .match(/^host: ([a-zA-Z0-9_.-]+)$/m)?.[1];
  if (!host) throw new Error('rustc did not report the host platform for offline test resolution');
  // Select only this test package. Root binaries are not build targets when
  // the actual production library is a dependency of a standalone workspace.
  // Match root dependency features and test profiles to reuse the warm cache.
  mkdirSync(packageDir, { mode: 0o700 });
  writeFileSync(packageManifest, `[package]
name = "company-governed-analytics-http-acceptance"
version = "0.1.0"
edition = "2021"
rust-version = "1.84"
publish = false
autobins = false
autotests = false

[workspace]
resolver = "2"

[[test]]
name = "governed_analytics_http"
path = ${JSON.stringify(join(checkout, 'tests/governed_analytics_http.rs'))}

[dependencies]
hyper-stigmergy = { path = ${JSON.stringify(checkout)}, default-features = false, features = ["radars", "self-improvement", "decision-calibration"] }
hsm-agent-transport = { path = ${JSON.stringify(join(checkout, 'crates/hsm-agent-transport'))} }
axum = { version = "0.7", features = ["ws", "multipart"] }
base64 = "0.21"
chrono = { version = "0.4", features = ["serde"] }
serde_json = "1.0"
sqlx = { version = "0.8.6", features = ["runtime-tokio-native-tls", "postgres", "migrate", "uuid", "chrono", "json", "bigdecimal"] }
tokio = { version = "1.36", features = ["full", "rt-multi-thread"] }
tower = { version = "0.4", features = ["limit"] }
url = "2"
uuid = { version = "1.6", features = ["v4", "serde"] }

[dev-dependencies]
axum = { version = "0.7", features = ["json"] }
tokio-test = "0.4"
tower = { version = "0.4", features = ["util"] }
wat = "1"

[profile.dev]
debug = "line-tables-only"
split-debuginfo = "packed"

[profile.test]
debug = "line-tables-only"
split-debuginfo = "packed"

[profile.test.package.hyper-stigmergy]
debug = 0
`, { mode: 0o600 });
  copyFileSync(join(checkout, 'Cargo.lock'), packageLock);
  const originalPackages = new Map(lockPackages(packageLock)
    .map(({ name, version, source, checksum }) => [JSON.stringify([name, version, source ?? null]), checksum ?? null]));
  testPackage = {
    manifest: packageManifest, manifest_sha256: hashFile(packageManifest),
    root_manifest_sha256: hashFile(join(checkout, 'Cargo.toml')),
    root_lock_sha256: hashFile(packageLock), lock: packageLock,
    test_source: join(checkout, 'tests/governed_analytics_http.rs'),
    test_source_sha256: hashFile(join(checkout, 'tests/governed_analytics_http.rs')),
    test_sources: [
      'tests/governed_analytics_http.rs',
      'tests/governed_analytics_http/fixture.rs',
      'tests/governed_analytics_http/certifications.rs',
      'tests/governed_analytics_http/registry.rs',
      'tests/governed_analytics_http/property.rs',
      'tests/governed_analytics_http/graphql.rs',
      'tests/governed_analytics_http/retained.rs',
      'tests/governed_analytics_http/curation.rs',
      'tests/governed_analytics_http/retained_fixture.rs',
      'tests/governed_analytics_http/property_fixture.rs',
      'tests/fixtures/governed_analytics_readonly_capabilities.sql',
      'scripts/company-os-governed-analytics-http-test.sh',
      'scripts/company-os-governed-analytics-http-driver.mjs',
    ].map(path => ({ path, sha256: hashFile(join(checkout, path)) })),
    production_library: checkout, default_features: false, enabled_features: ["radars", "self-improvement", "decision-calibration"], host_platform: host,
    private_property_fixture: privateFixture,
  };
  // Resolution only: no compilation, queue entry, or database connection.
  execFileSync('env', [...buildEnv, 'cargo', 'metadata', '--offline', '--format-version', '1',
    '--filter-platform', host, '--manifest-path', packageManifest],
  { cwd: checkout, stdio: ['ignore', 'ignore', 'pipe'] });
  testPackage.lock_sha256 = hashFile(packageLock);
  for (const { name, version, source, checksum } of lockPackages(packageLock)) {
    if (name === 'company-governed-analytics-http-acceptance' && version === '0.1.0' && !source) continue;
    const key = JSON.stringify([name, version, source ?? null]);
    if (!originalPackages.has(key) || originalPackages.get(key) !== (checksum ?? null))
      throw new Error(`standalone test dependency drift: ${name} ${version}; preserve the root lock versions and checksums`);
  }
  testPackage.root_dependency_versions_and_checksums_preserved = true;
  writeFileSync(join(packageDir, 'provenance.json'), JSON.stringify(testPackage, null, 2) + '\n', { mode: 0o600 });
  // Reuse the role/bootstrap/migration/private-environment implementation.
  // Fresh replay and a schema upgrade from the exact committed baseline.
  // This does not copy operating data or mutate an existing installation.
  await verifyPostgres({ checkout, out,
    manifest: { base, migrations: rows, baseline }, checks,
    gate: result => gates.push(result),
    assertUnchanged() {
      if (JSON.stringify(migrations(join(checkout, 'migrations'))) !== originalMigrations)
        throw new Error('migration bytes changed during governed analytics acceptance');
      if (privateFixture && hashFile(privateFixture.path) !== privateFixture.sha256)
        throw new Error('private property fixture bytes changed during acceptance');
      if (testPackage) {
        const inputs = [
          ...testPackage.test_sources,
          { path: 'Cargo.toml', sha256: testPackage.root_manifest_sha256 },
          { path: 'Cargo.lock', sha256: testPackage.root_lock_sha256 },
        ];
        for (const input of inputs) {
          if (hashFile(join(checkout, input.path)) !== input.sha256)
            throw new Error(`source bytes changed during governed analytics acceptance: ${input.path}`);
        }
      }
    },
  });
  writeFileSync(join(out, 'verification.json'), JSON.stringify({
    schema: 'hsm.governed_analytics.http_acceptance.v1', status: 'passed',
    migrations: rows.map(row => ({ name: row.name, checksum: row.checksum })), gates,
    baseline_commit: base, added_migrations: added.map(row => row.name),
    test_package: testPackage, test_binary: binaryEvidence(),
    schema_upgrade_tested: true, production_data_rehearsed: false,
  }, null, 2) + '\n', { mode: 0o600 });
  console.log(`Governed analytics HTTP acceptance passed. Evidence: ${out}`);
} catch (error) {
  writeFileSync(join(out, 'verification.json'), JSON.stringify({
    schema: 'hsm.governed_analytics.http_acceptance.v1', status: 'failed', gates,
    test_package: testPackage, test_binary: binaryEvidence(),
    error: error.message,
  }, null, 2) + '\n', { mode: 0o600 });
  console.error(`Governed analytics HTTP acceptance failed. Evidence: ${out}\n${error.message}`);
  process.exitCode = 1;
}
JS
