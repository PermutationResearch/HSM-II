// Prometheus metrics for the research workspace, matching the metric contract that
// research-telemetry.dashboard.json reads (research_* names, env label, bounded labels).
// Node built-ins only. The host opens a separate internal listener (RESEARCH_METRICS_PORT); the token-gated workspace
// server is never opened to Prometheus.
import {createServer} from 'node:http';
import diagnostics from 'node:diagnostics_channel';

const FAST=[0.005,0.01,0.025,0.05,0.1,0.25,0.5,1,2.5,5,10,30], RUN=[1,5,15,30,60,120,300,600];
const OUTCOMES=new Set(['answered','error','aborted','gate_clarify','gate_decline','gate_escalate']);
const MAX_HOSTS=50;

const esc=v=>String(v).replace(/\\/g,'\\\\').replace(/\n/g,'\\n').replace(/"/g,'\\"');
const labelText=(names,values)=>names.length?`{${names.map((n,i)=>`${n}="${esc(values[i])}"`).join(',')}}`:'';
const num=v=>Number.isFinite(v)?String(v):v===Infinity?'+Inf':'NaN';

function family(type,name,help,labels,buckets){
  const series=new Map();
  const key=values=>JSON.stringify(values);
  const get=values=>{const k=key(values);let s=series.get(k);if(!s){s=type==='histogram'?{values,counts:buckets.map(()=>0),sum:0,count:0}:{values,value:0};series.set(k,s)}return s};
  return {
    inc(values,by=1){if(by>0)get(values).value+=by},
    set(values,v){get(values).value=v},
    observe(values,v){if(!Number.isFinite(v)||v<0)return;const s=get(values);for(let i=0;i<buckets.length;i++)if(v<=buckets[i])s.counts[i]+=1;s.sum+=v;s.count+=1},
    render(){
      const out=[`# HELP ${name} ${help}`,`# TYPE ${name} ${type}`];
      for(const s of series.values()){
        if(type!=='histogram'){out.push(`${name}${labelText(labels,s.values)} ${num(s.value)}`);continue}
        buckets.forEach((le,i)=>out.push(`${name}_bucket${labelText([...labels,'le'],[...s.values,le])} ${s.counts[i]}`));
        out.push(`${name}_bucket${labelText([...labels,'le'],[...s.values,'+Inf'])} ${s.count}`);
        out.push(`${name}_sum${labelText(labels,s.values)} ${num(s.sum)}`,`${name}_count${labelText(labels,s.values)} ${s.count}`);
      }
      return out.join('\n');
    },
  };
}

// Templated route for a request path: the workspace token is dropped, ids become :id, unknown paths are "other".
export function templateRoute(url,root){
  const path=String(url||'').split('?')[0];
  if(!root||!path.startsWith(root+'/'))return 'unmatched';
  const rest=path.slice(root.length)||'/';
  const idRoutes=[['/comparison/',':id/pdf'],['/comparison/',':id'],['/runs/',':id'],['/threshold-experiment/',':id'],['/lookback-experiment/',':id'],['/label-experiment/',':id'],['/forest-experiment/',':id']];
  for(const [prefix,suffix] of idRoutes){if(!rest.startsWith(prefix)||rest.length===prefix.length)continue;const tail=rest.slice(prefix.length);if(suffix.endsWith('/pdf')){if(tail.endsWith('/pdf'))return prefix+suffix;continue}return prefix+suffix}
  if(rest==='/')return '/';
  return /^\/[a-z0-9][a-z0-9.\-]{0,60}$/.test(rest)?rest:'other';
}

export function createResearchMetrics({env=process.env.RESEARCH_METRICS_ENV||'local',root='',toolNames=()=>[],now=()=>performance.now()}={}){
  const E=[String(env).slice(0,40)];
  const f={
    runsStarted:family('counter','research_runs_started_total','Research runs started',['env']),
    runsActive:family('gauge','research_runs_active','Research runs in flight',['env']),
    queue:family('gauge','research_queue_depth','Accepted runs waiting for conversation memory to settle before the agent loop starts',['env']),
    workers:family('gauge','research_workers','Processes serving research runs (this process counts as one)',['env']),
    runDuration:family('histogram','research_run_duration_seconds','Research run duration, end to end',['env','outcome'],RUN),
    http:family('counter','research_http_requests_total','HTTP requests served by the research workspace',['env','route','status']),
    httpDuration:family('histogram','research_http_request_duration_seconds','HTTP request duration',['env','route'],FAST),
    tools:family('counter','research_tool_calls_total','Tool calls made by research runs',['env','tool','status']),
    toolDuration:family('histogram','research_tool_duration_seconds','Tool call duration',['env','tool'],FAST),
    tokens:family('counter','research_tokens_total','Model tokens reported by the turn provider',['env','kind']),
    net:family('counter','research_net_bytes_total','Socket bytes on the workspace server and upstream connections',['env','direction']),
    upstream:family('counter','research_upstream_requests_total','Outbound fetch requests',['env','host']),
    connect:family('histogram','research_upstream_connect_seconds','Outbound connection setup time (DNS, TCP, TLS)',['env','host'],FAST),
    cpu:family('counter','process_cpu_seconds_total','User and system CPU time spent by this process',['env']),
    rss:family('gauge','process_resident_memory_bytes','Resident memory of this process',['env']),
  };
  // Known series start at 0 so rate() sees the first increase and the error-ratio panels read 0%, not "no data".
  f.workers.set(E,1);f.runsActive.set(E,0);f.queue.set(E,0);f.runsStarted.set(E,0);
  for(const k of ['in','out']){f.tokens.set([...E,k],0);f.net.set([...E,k],0)}
  const seenTools=new Set(),seenRoutes=new Set();
  let active=0,queued=0;const hosts=new Set();
  const toolLabel=name=>{const n=String(name||'');return toolNames().includes(n)?n:'other'};
  const hostLabel=host=>{const h=String(host||'').toLowerCase().replace(/:\d+$/,'');if(!h)return 'unknown';if(hosts.has(h))return h;if(hosts.size<MAX_HOSTS){hosts.add(h);return h}return 'other'};

  // Socket byte deltas: counted at scrape time and when the socket closes, so long-lived sockets are not invisible.
  const sockets=new Map();
  const track=socket=>{if(!socket||sockets.has(socket))return;sockets.set(socket,{read:0,written:0});socket.once('close',()=>{settle(socket);sockets.delete(socket)})};
  const settle=socket=>{const seen=sockets.get(socket);if(!seen)return;const read=socket.bytesRead||0,written=socket.bytesWritten||0;f.net.inc([...E,'in'],read-seen.read);f.net.inc([...E,'out'],written-seen.written);seen.read=read;seen.written=written};

  // Outbound fetch (undici) through diagnostics channels: request counts per host, connect time, socket bytes.
  // undici passes a fresh connectParams object to each channel, so pending connects are matched per origin, oldest first.
  const connecting=new Map(),originKey=p=>`${p?.protocol}//${p?.host}:${p?.port}`;
  const takeStart=p=>{const k=originKey(p),q=connecting.get(k);const t=q?.shift();if(q&&!q.length)connecting.delete(k);return t};
  const onCreate=({request})=>{try{f.upstream.inc([...E,hostLabel(new URL(request.origin).host)])}catch{f.upstream.inc([...E,'unknown'])}};
  const onBefore=({connectParams})=>{if(!connectParams)return;const k=originKey(connectParams);if(!connecting.has(k))connecting.set(k,[]);connecting.get(k).push(now())};
  const onConnected=({connectParams,socket})=>{const t=takeStart(connectParams);if(t!==undefined)f.connect.observe([...E,hostLabel(connectParams.host)],(now()-t)/1000);track(socket)};
  const onConnectError=({connectParams})=>{takeStart(connectParams)};
  const CHANNELS=[['undici:request:create',onCreate],['undici:client:beforeConnect',onBefore],['undici:client:connected',onConnected],['undici:client:connectError',onConnectError]];
  for(const [name,fn] of CHANNELS)diagnostics.subscribe(name,fn);

  let cpuSeen=0;
  return {
    // Attach to the workspace server: every request is timed and labelled by templated route and status.
    instrument(server){
      server.on('connection',track);
      server.prependListener('request',(req,res)=>{const t=now(),route=templateRoute(req.url,root);let done=false;const end=()=>{if(done)return;done=true;if(!seenRoutes.has(route)){seenRoutes.add(route);f.http.set([...E,route,'500'],0)}f.http.inc([...E,route,String(res.statusCode||0)]);f.httpDuration.observe([...E,route],(now()-t)/1000);if(req.socket)settle(req.socket)};res.once('finish',end);res.once('close',end)});
    },
    // One research turn. end() is idempotent; the first outcome wins.
    runStarted(){
      const t=now();let ended=false,waiting=true;f.runsStarted.inc(E);active+=1;queued+=1;f.runsActive.set(E,active);f.queue.set(E,queued);
      const leaveQueue=()=>{if(!waiting)return;waiting=false;queued-=1;f.queue.set(E,queued)};
      return {
        running:leaveQueue,
        end(outcome='error'){if(ended)return;ended=true;leaveQueue();active-=1;f.runsActive.set(E,active);f.runDuration.observe([...E,OUTCOMES.has(outcome)?outcome:'error'],(now()-t)/1000)},
      };
    },
    toolCall({name,duration_ms,ok}={}){const tool=toolLabel(name);if(!seenTools.has(tool)){seenTools.add(tool);f.tools.set([...E,tool,'ok'],0);f.tools.set([...E,tool,'error'],0)}f.tools.inc([...E,tool,ok===false?'error':'ok']);if(Number.isFinite(duration_ms))f.toolDuration.observe([...E,tool],duration_ms/1000)},
    tokens(usage={}){if(Number.isFinite(usage.input_tokens))f.tokens.inc([...E,'in'],usage.input_tokens);if(Number.isFinite(usage.output_tokens))f.tokens.inc([...E,'out'],usage.output_tokens)},
    render(){
      for(const socket of sockets.keys())settle(socket);
      const {user,system}=process.cpuUsage(),cpu=(user+system)/1e6;f.cpu.inc(E,cpu-cpuSeen);cpuSeen=cpu;f.rss.set(E,process.memoryUsage.rss());
      return Object.values(f).map(x=>x.render()).join('\n')+'\n';
    },
    // Internal listener: GET /metrics only, loopback unless a host is given.
    listen({port,host='127.0.0.1'}={}){
      const server=createServer((req,res)=>{if(req.method==='GET'&&req.url==='/metrics'){res.writeHead(200,{'Content-Type':'text/plain; version=0.0.4; charset=utf-8'}).end(this.render());return}res.writeHead(404).end()});
      return new Promise((resolve,reject)=>{server.once('error',reject);server.listen(port,host,()=>resolve(server))});
    },
    close(){for(const [name,fn] of CHANNELS)diagnostics.unsubscribe(name,fn)},
  };
}
