import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync, existsSync } from 'node:fs';
import { createServer as netServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { services, ensureRadarConfig, connectToken, up, down, status } from '../desk-services.mjs';

const freePort = () => new Promise(resolve => { const s = netServer(); s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)); }); });
const home = mkdtempSync(join(tmpdir(), 'desk-stack-'));
const lines = [];
const print = l => lines.push(String(l));

try {
  // The table: one gateway /mcp for agents; data lands in MARKET_DESK_DATA; an explicit radar binary is used.
  {
    const fakeBin = join(home, 'fake-radar');
    writeFileSync(fakeBin, '');
    const t = services({ home, env: { MARKET_DESK_DATA: join(home, 'd'), MARKET_DESK_RADAR_BIN: fakeBin } });
    assert.equal(t.radar.cmd, fakeBin);
    assert.equal(t.radar.mcp, 'http://127.0.0.1:8787/mcp');
    assert.equal(t.trenches.env.CAPTURE_DB_PATH, join(home, 'd', 'trenches', 'capture.sqlite'), 'the large capture never lands in the repo by default');
    assert.ok(t.radar.args.includes(join(home, 'radar.toml')));
  }

  // The radar config puts the gateway in front of the data service, once; an edited file is never overwritten.
  {
    const path = ensureRadarConfig(home, 'http://127.0.0.1:8123');
    assert.match(readFileSync(path, 'utf8'), /\[gateway\]\ntrenches_url = "http:\/\/127\.0\.0\.1:8123"/);
    writeFileSync(path, '# mine\n');
    ensureRadarConfig(home, 'http://127.0.0.1:9999');
    assert.equal(readFileSync(path, 'utf8'), '# mine\n');
  }

  // The Connect token is private and stable until a fresh launch.
  {
    const a = connectToken(home, { fresh: true });
    assert.equal(connectToken(home), a);
    assert.equal(statSync(join(home, 'run', 'connect.token')).mode & 0o777, 0o600);
    assert.notEqual(connectToken(home, { fresh: true }), a);
  }

  // A data-writing service will not start on a nearly full volume.
  {
    lines.length = 0;
    const started = await up({ home, env: { ...process.env, MARKET_DESK_DATA: join(home, 'd'), MARKET_DESK_TRENCHES_PORT: String(await freePort()), MARKET_DESK_MIN_FREE_BYTES: String(10 ** 18) }, names: ['trenches'], print });
    assert.deepEqual(started, []);
    assert.match(lines.join('\n'), /not started, under .* GiB free/);
  }

  // up / status / down against the real data service, offline (fixture mode), on a spare port.
  {
    const port = await freePort();
    // This case is about the process lifecycle, not disk space (covered above), so the space floor is lowered.
    const env = { ...process.env, MARKET_DESK_DATA: join(home, 'd'), MARKET_DESK_TRENCHES_PORT: String(port), RPC_DISABLED: '1', LOG_STREAM: '0',
      MARKET_DESK_MIN_FREE_BYTES: '1' };
    lines.length = 0;
    assert.deepEqual(await up({ home, env, names: ['trenches'], print }), ['trenches']);
    let s;
    for (let i = 0; i < 100; i++) { s = await status({ home, env }); if (s.trenches.healthy) break; await new Promise(r => setTimeout(r, 200)); }
    assert.equal(s.trenches.healthy, true, readFileSync(s.trenches.log, 'utf8').slice(-800));
    assert.ok(s.trenches.pid);
    const mcp = await fetch(`http://127.0.0.1:${port}/mcp`, { method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} }) }).then(r => r.json());
    assert.ok(mcp.result.tools.length >= 20, 'the data service answers MCP tools/list');
    lines.length = 0;
    assert.deepEqual(await up({ home, env, names: ['trenches'], print }), [], 'no second copy');
    assert.match(lines[0], /already running \(pid/);
    await down({ home, env, names: ['trenches'], print });
    s = await status({ home, env });
    assert.equal(s.trenches.healthy, false);
    assert.equal(s.trenches.pid, null);
    assert.equal(existsSync(join(home, 'run', 'trenches.pid')), false);
  }
} finally {
  await down({ home, names: null, print: () => {} }).catch(() => {});
  rmSync(home, { recursive: true, force: true });
}
console.log('desk services tests passed');
