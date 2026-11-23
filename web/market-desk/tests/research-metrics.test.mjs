import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {createResearchMetrics,templateRoute} from '../research/research-metrics.mjs';

const ROOT='/abc123token';
const line=(text,prefix)=>text.split('\n').find(l=>l.startsWith(prefix));
const value=(text,prefix)=>{const l=line(text,prefix);return l===undefined?undefined:Number(l.slice(l.lastIndexOf(' ')+1))};

test('routes are templated: no token, no ids, unknown paths collapse', ()=>{
  assert.equal(templateRoute(`${ROOT}/`,ROOT),'/','the page itself is its own route');
  assert.equal(templateRoute(`${ROOT}/ask`,ROOT),'/ask');
  assert.equal(templateRoute(`${ROOT}/runs/9f1c2b`,ROOT),'/runs/:id');
  assert.equal(templateRoute(`${ROOT}/comparison/abc/pdf`,ROOT),'/comparison/:id/pdf');
  assert.equal(templateRoute(`${ROOT}/comparison/abc`,ROOT),'/comparison/:id');
  assert.equal(templateRoute(`${ROOT}/launcher?q=nvda`,ROOT),'/launcher');
  assert.equal(templateRoute('/othertoken/ask',ROOT),'unmatched','a request without the workspace token is not labelled by its path');
  assert.equal(templateRoute(`${ROOT}/a/b/c`,ROOT),'other');
});

test('a run is counted once, leaves the queue when running, and keeps a bounded outcome', ()=>{
  let t=0;const m=createResearchMetrics({env:'test',root:ROOT,now:()=>t});
  const run=m.runStarted();
  assert.equal(value(m.render(),'research_queue_depth{env="test"}'),1);
  run.running();t=7000;
  assert.equal(value(m.render(),'research_queue_depth{env="test"}'),0);
  assert.equal(value(m.render(),'research_runs_active{env="test"}'),1);
  run.end('answered');run.end('error');
  const text=m.render();m.close();
  assert.equal(value(text,'research_runs_started_total{env="test"}'),1);
  assert.equal(value(text,'research_runs_active{env="test"}'),0);
  assert.equal(value(text,'research_run_duration_seconds_count{env="test",outcome="answered"}'),1,'first outcome wins');
  assert.equal(value(text,'research_run_duration_seconds_bucket{env="test",outcome="answered",le="5"}'),0);
  assert.equal(value(text,'research_run_duration_seconds_bucket{env="test",outcome="answered",le="15"}'),1);
  assert.equal(line(text,'research_run_duration_seconds_count{env="test",outcome="error"}'),undefined);
});

test('tool labels come from the registered tool names; failures are status="error"', ()=>{
  const m=createResearchMetrics({env:'test',toolNames:()=>['search_polymarket']});
  m.toolCall({name:'search_polymarket',duration_ms:40,ok:true});
  m.toolCall({name:'search_polymarket',duration_ms:900,ok:false});
  m.toolCall({name:'https://evil.example/?run=1',duration_ms:1});
  m.tokens({input_tokens:1200,output_tokens:300});
  const text=m.render();m.close();
  assert.equal(value(text,'research_tool_calls_total{env="test",tool="search_polymarket",status="ok"}'),1);
  assert.equal(value(text,'research_tool_calls_total{env="test",tool="search_polymarket",status="error"}'),1);
  assert.equal(value(text,'research_tool_calls_total{env="test",tool="other",status="ok"}'),1,'an unregistered name is never a label value');
  assert.equal(value(text,'research_tool_duration_seconds_bucket{env="test",tool="search_polymarket",le="0.05"}'),1);
  assert.equal(value(text,'research_tokens_total{env="test",kind="in"}'),1200);
  assert.equal(value(text,'research_tokens_total{env="test",kind="out"}'),300);
});

test('HTTP, upstream fetch and socket bytes are measured through the real stack', async()=>{
  const m=createResearchMetrics({env:'test',root:ROOT});
  const upstream=createServer((req,res)=>res.end('x'.repeat(5000)));await new Promise(r=>upstream.listen(0,'127.0.0.1',r));
  const app=createServer((req,res)=>{res.statusCode=req.url.endsWith('/boom')?500:200;res.end('ok')});m.instrument(app);await new Promise(r=>app.listen(0,'127.0.0.1',r));
  const metricsServer=await m.listen({port:0});
  try{
    const base=`http://127.0.0.1:${app.address().port}${ROOT}`;
    await (await fetch(`${base}/runs/123`)).text();await (await fetch(`${base}/boom`)).text();
    await (await fetch(`http://127.0.0.1:${upstream.address().port}/data`)).text();
    const text=await (await fetch(`http://127.0.0.1:${metricsServer.address().port}/metrics`)).text();
    assert.equal(value(text,'research_http_requests_total{env="test",route="/runs/:id",status="200"}'),1);
    assert.equal(value(text,'research_http_requests_total{env="test",route="/boom",status="500"}'),1);
    assert.equal(value(text,'research_upstream_requests_total{env="test",host="127.0.0.1"}')>=3,true,'every outbound fetch is counted by host');
    assert.equal(value(text,'research_upstream_connect_seconds_count{env="test",host="127.0.0.1"}')>=1,true);
    assert.equal(value(text,'research_net_bytes_total{env="test",direction="in"}')>5000,true,'upstream response bytes are counted');
    assert.equal(value(text,'research_net_bytes_total{env="test",direction="out"}')>0,true);
    assert.equal(value(text,'process_resident_memory_bytes{env="test"}')>0,true);
    assert.match(text,/# TYPE research_http_request_duration_seconds histogram/);
    assert.equal((await fetch(`http://127.0.0.1:${metricsServer.address().port}/other`)).status,404);
  }finally{m.close();await Promise.all([app,upstream,metricsServer].map(s=>new Promise(r=>{s.closeAllConnections?.();s.close(r)})));}
});
