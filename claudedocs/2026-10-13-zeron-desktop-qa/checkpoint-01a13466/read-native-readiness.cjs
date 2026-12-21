// Read-only local RPC inventory; authentication stays in the request header.
const fs = require('node:fs');
const WebSocket = require('/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop/edge/node_modules/ws');
const token = fs.readFileSync('/Users/cno/.company-os-desktop/rpc-token', 'utf8').trim();
const method = process.argv[2];
if (!['ListHarnesses', 'ListModels', 'WatchSessions', 'WatchDocMessages', 'EngineInfo'].includes(method)) throw new Error('read-only method required');
const params = method === 'ListModels' ? { harness: process.argv[3], force: true }
  : method === 'WatchDocMessages' ? {chatId:'2fe00f0e-1f25-4195-ad8e-3d97c4a932b5'} : {};
const ws = new WebSocket('ws://127.0.0.1:27654', { headers: { 'x-company-os-rpc-token': token } });
const timer = setTimeout(() => { console.error('RPC deadline exceeded'); ws.terminate(); process.exitCode = 1; }, method === 'ListModels' ? 190000 : 20000);
ws.on('open', () => ws.send(JSON.stringify({ id: 7, method, params })));
ws.on('error', () => { clearTimeout(timer); console.error('Local RPC connection failed'); process.exitCode = 1; });
ws.on('message', data => {
  const frame = JSON.parse(data.toString());
  if (frame.id !== 7) return;
  if (frame.err) { console.error('RPC returned an error'); process.exitCode = 1; }
  else {
    const value = frame.ok ?? frame.item;
    const fields = method === 'ListHarnesses' ? ['id','name','installed','enabled','steeringMode']
      : method === 'ListModels' ? ['id','name','readiness','contextWindow','reasoningLevels']
      : method === 'EngineInfo' ? ['version','deviceId','pid']
      : ['chatId','status','state','harness','model','runId'];
    const pick = row => Object.fromEntries(fields.filter(k => row && Object.hasOwn(row,k)).map(k=>[k,row[k]]));
    const report = { observedAt: new Date().toISOString(), method,
      shape: Array.isArray(value) ? 'array' : typeof value,
      rows: Array.isArray(value) ? value.map(pick) : pick(value) };
    if (method === 'WatchDocMessages') {
      report.frameKeys = Object.keys(value);
      const entries = Array.isArray(value) ? value : value.reset ?? value.entries ?? value.messages ?? [];
      report.rows = entries.map(row=>({keys:Object.keys(row), id:row.id,role:row.role,status:row.status,
        boundedQaEntry:JSON.stringify(row).replace(/(bearer\s+)[A-Za-z0-9._~+/-]{20,}/ig,'$1[REDACTED]').slice(0,1500)}));
    }
    if (method === 'ListModels' && process.argv.includes('--summary')) {
      const harness = process.argv[3];
      if (!/^[a-z-]+$/.test(harness)) throw new Error('invalid harness');
      const output = `/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/checkpoint-01a13466/models-${harness}.json`;
      fs.writeFileSync(output, JSON.stringify(report,null,2)+'\n', {flag:'wx',mode:0o600});
      console.log(JSON.stringify({harness,count:report.rows.length,firstRows:report.rows.slice(0,5),receipt:output}));
    } else console.log(JSON.stringify(report));
  }
  if (['WatchSessions','WatchDocMessages'].includes(method)) ws.send(JSON.stringify({id:7,cancel:true}));
  clearTimeout(timer); ws.close();
});
