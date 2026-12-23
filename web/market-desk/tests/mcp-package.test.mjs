// The download people install from (scripts/research/build-mcp-package.mjs): one archive of the committed source,
// without tests, that runs with nothing installed. The builder itself starts the server from the unpacked archive with
// a bare environment and refuses to produce an archive that does not answer, so a passing build is the proof.
import assert from 'node:assert/strict';
import test from 'node:test';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { buildPackage, serverRuns } from '../scripts/research/build-mcp-package.mjs';

test('the archive is the committed source without tests, and the server runs from it with nothing installed', () => {
  const out = mkdtempSync(join(tmpdir(), 'mcp-package-out-'));
  try {
    const built = buildPackage({ out });
    assert.match(built.name, /^research-desk-mcp-[0-9a-f]{9}$/); assert.match(built.sha256, /^[0-9a-f]{64}$/);
    assert.deepEqual(built.tools, ['find_sources', 'read_source', 'read_result']); assert.ok(built.sources > 50, `${built.sources} sources`);
    assert.ok(built.bytes < 8 * 1024 * 1024, `the download stays small: ${built.bytes} bytes`);
    const listed = execFileSync('tar', ['-tzf', built.file], { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 }).trim().split('\n');
    assert.ok(listed.includes(`${built.name}/install.sh`) && listed.includes(`${built.name}/PACKAGE.json`) && listed.includes(`${built.name}/web/market-desk/research/source-mcp-server.mjs`));
    assert.deepEqual(listed.filter(path => /\/tests\/|\.test\.mjs$|node_modules|research-reference/.test(path)), [], 'no tests, installed packages or reference captures are shipped');
  } finally { rmSync(out, { recursive: true, force: true }); }
});

test('a folder that does not hold a working server is refused', () => {
  const empty = mkdtempSync(join(tmpdir(), 'mcp-package-empty-'));
  try { assert.throws(() => serverRuns(empty), /packaged server exited/); } finally { rmSync(empty, { recursive: true, force: true }); }
});
