import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import { appendFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const adapter = "/Users/cno/.npm-global/lib/node_modules/pi-acp/dist/index.js";
const pkg = JSON.parse(await readFile(path.join(path.dirname(adapter), "../package.json"), "utf8"));
assert.equal(pkg.version, "0.0.33", "fixture inspected adapter version must match");
const hash = createHash("sha256").update(await readFile(adapter)).digest("hex");
const artifact = path.dirname(new URL(import.meta.url).pathname);
const fixture = await mkdtemp(path.join(os.tmpdir(), "zeron-pi-acp-paired-"));
const home = path.join(fixture, "private-user-home");
const workspace = path.join(fixture, "user-workspace");
const bin = path.join(fixture, "bin");
const processLog = path.join(fixture, "fake-processes.jsonl");
const requestLog = path.join(fixture, "rpc-requests.jsonl");
const sessionId = randomUUID();
const transcript = path.join(home, ".hsmii/company-os/runs/fixture/pi/launch-a/session.jsonl");
const mapPath = path.join(home, ".pi/pi-acp/session-map.json");
const marker = "ZERON_PI_PUBLIC_RESUME_SYNTHETIC_ONLY";
for (const dir of [home, workspace, bin, path.dirname(transcript)]) await mkdir(dir, { recursive: true, mode: 0o700 });
await writeFile(transcript, JSON.stringify({ type: "session", version: 3, id: sessionId, timestamp: new Date().toISOString(), cwd: workspace }) + "\n", { mode: 0o600 });
await writeFile(path.join(bin, "npm"), "#!/bin/bash\nexit 78\n", { mode: 0o700 });
await writeFile(path.join(bin, "pi"), `#!${process.execPath}
const fs = require('node:fs');
const readline = require('node:readline');
const argv = process.argv.slice(2);
if (argv.includes('--version')) { console.log('synthetic-fixture-no-network'); process.exit(0); }
let session;
for(let i=0;i<argv.length;i++) if(argv[i] === '--session') session = argv[++i];
if (!session) throw new Error('fixture requires explicit session');
const header = JSON.parse(fs.readFileSync(session,'utf8').split('\\n')[0]);
fs.appendFileSync(process.env.FIXTURE_PROCESS_LOG,JSON.stringify({event:'start',pid:process.pid,argv,session})+'\\n');
let stopped = false;
function stop() { if(stopped)return; stopped=true; fs.appendFileSync(process.env.FIXTURE_PROCESS_LOG,JSON.stringify({event:'stop',pid:process.pid})+'\\n'); process.exit(0); }
process.on('SIGTERM',stop); process.on('SIGINT',stop);
const model = {provider:'fixture',id:'synthetic',name:'Synthetic no-LLM',contextWindow:128000,maxTokens:1024,reasoning:false};
const rl = readline.createInterface({input:process.stdin});
rl.on('close',stop);
rl.on('line',line => {
 const request = JSON.parse(line);
 fs.appendFileSync(process.env.FIXTURE_REQUEST_LOG,JSON.stringify({pid:process.pid,type:request.type})+'\\n');
 let data;
 if(request.type === 'get_state') data={sessionId:header.id,sessionFile:session,model,thinkingLevel:'off',autoCompactionEnabled:true};
 else if(request.type === 'get_available_models') data={models:[model]};
 else if(request.type === 'get_messages') data={messages:fs.readFileSync(session,'utf8').trim().split('\\n').slice(1).map(JSON.parse).map(entry=>entry.message)};
 else if(request.type === 'get_commands') data={commands:[]};
 else throw new Error('unexpected RPC call: '+request.type);
 console.log(JSON.stringify({type:'response',id:request.id,command:request.type,success:true,data}));
});
`, { mode: 0o700 });

const children = new Map();
async function start(label, newSessionId) {
  const bridge = path.join(fixture, label);
  const agentDir = path.join(bridge, "agent");
  const isolatedHome = path.join(bridge, "home");
  const launchFile = label === "launch-a" ? transcript : path.join(home, `.hsmii/company-os/runs/fixture/pi/${label}/session.jsonl`);
  for (const dir of [agentDir, isolatedHome, path.dirname(launchFile)]) await mkdir(dir, { recursive: true, mode: 0o700 });
  if (launchFile !== transcript) await writeFile(launchFile, JSON.stringify({ type: "session", version: 3, id: newSessionId, timestamp: new Date().toISOString(), cwd: workspace }) + "\n", { mode: 0o600 });
  const wrapper = path.join(bridge, "pi-company-os");
  const q = value => "'" + value.replaceAll("'", "'\\''") + "'";
  await writeFile(wrapper, `#!/bin/bash\nset -euo pipefail\nexport HOME=${q(isolatedHome)}\nexport PI_CODING_AGENT_DIR=${q(agentDir)}\nexec ${q(path.join(bin, "pi"))} --session ${q(launchFile)} "$@"\n`, { mode: 0o700 });
  const env = {
    HOME: home, PATH: `${bin}:/usr/bin:/bin`, TMPDIR: fixture,
    PI_CODING_AGENT_DIR: agentDir, PI_ACP_PI_COMMAND: wrapper,
    FIXTURE_PROCESS_LOG: processLog, FIXTURE_REQUEST_LOG: requestLog,
  };
  const child = spawn(process.execPath, [adapter], { cwd: workspace, env, detached: true });
  const completion = once(child, "close");
  children.set(child, completion);
  let stderr = "";
  child.stderr.on("data", chunk => { stderr += chunk; });
  const notifications = [];
  const pending = new Map();
  const lines = createInterface({ input: child.stdout });
  lines.on("line", line => {
    const message = JSON.parse(line);
    if (message.id !== undefined && pending.has(message.id)) {
      pending.get(message.id)(message); pending.delete(message.id);
    } else if (message.method === "session/update") notifications.push(message.params);
    else if (message.id !== undefined) child.stdin.write(JSON.stringify({jsonrpc:"2.0",id:message.id,result:{}})+"\n");
  });
  let id = 0;
  async function call(method, params) {
    const requestId = ++id;
    let timer;
    const response = new Promise((resolve, reject) => {
      pending.set(requestId, resolve);
      timer = setTimeout(() => { pending.delete(requestId); reject(new Error(`${method} timed out: ${stderr}`)); }, 5000);
    });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: requestId, method, params }) + "\n");
    try { return await response; } finally { clearTimeout(timer); }
  }
  async function stop() {
    child.stdin.end();
    let timeout;
    try { await Promise.race([completion, new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error("adapter exit timeout")), 3000); })]); }
    finally { clearTimeout(timeout); if(child.exitCode === null) { process.kill(-child.pid,"SIGTERM"); await completion; } children.delete(child); lines.close(); }
    await rm(bridge, { recursive: true, force: true });
  }
  const initialized = await call("initialize", { protocolVersion: 1, clientCapabilities: {}, clientInfo: { name: "isolated-qa", version: "1" } });
  assert.equal(initialized.result?.agentCapabilities?.loadSession, true, JSON.stringify(initialized));
  return { call, stop, notifications, launchFile };
}

let receipt;
try {
  const first = await start("launch-a", sessionId);
  const created = await first.call("session/new", { cwd: workspace, mcpServers: [] });
  assert.equal(created.result?.sessionId, sessionId, JSON.stringify(created));
  const map = JSON.parse(await readFile(mapPath, "utf8"));
  assert.equal(map.sessions[sessionId].sessionFile, transcript);
  await appendFile(transcript, JSON.stringify({ type: "message", message: { role: "assistant", content: [{ type: "text", text: marker }] } }) + "\n");
  const preserved = await readFile(transcript, "utf8");
  await first.stop();

  const second = await start("launch-b", randomUUID());
  const resumed = await second.call("session/load", { sessionId, cwd: workspace, mcpServers: [] });
  assert.ok(resumed.result, JSON.stringify(resumed));
  assert.ok(second.notifications.some(item => item.update?.sessionUpdate === "agent_message_chunk" && item.update?.content?.text === marker), "actual ACP adapter must replay prior assistant text");
  assert.equal(await readFile(transcript, "utf8"), preserved, "loading must preserve the prior transcript");
  await second.stop();

  await rm(mapPath);
  const third = await start("launch-c", randomUUID());
  const missingMap = await third.call("session/load", { sessionId, cwd: workspace, mcpServers: [] });
  assert.equal(missingMap.error?.code, -32602, JSON.stringify(missingMap));
  assert.match(JSON.stringify(missingMap.error), /Unknown sessionId/);
  assert.equal(await readFile(transcript, "utf8"), preserved, "lookup failure must not delete durable transcript");
  await third.stop();

  await delay(50);
  const processes = (await readFile(processLog, "utf8")).trim().split("\n").map(JSON.parse);
  const starts = processes.filter(item => item.event === "start");
  const stops = new Set(processes.filter(item => item.event === "stop").map(item => item.pid));
  assert.equal(starts.length, 2, "missing-map lookup must fail before spawning Pi");
  assert.ok(starts.every(item => stops.has(item.pid)), "all fake Pi children must stop before fixture cleanup");
  for (const item of starts) assert.throws(() => process.kill(item.pid, 0), { code: "ESRCH" });
  assert.equal(starts[1].session, transcript, "later --session from adapter must select old transcript");
  const rpcRequests = (await readFile(requestLog, "utf8")).trim().split("\n").map(JSON.parse);
  assert.ok(rpcRequests.every(item => ["get_state", "get_available_models", "get_messages", "get_commands"].includes(item.type)), "no prompts, model requests or tool calls are permitted");
  receipt = { adapter, package: pkg.name, version: pkg.version, sourceSha256: hash, protocol: "ACP public initialize/session/new/session/load", defaultMapReopen: "passed", priorAssistantReplay: "passed", missingMapBoundary: { error: missingMap.error, transcriptPreserved: true, fakePiSpawned: false }, processesJoined: { adapters: 3, fakePi: starts.length }, realProviderCalls: 0, productionStateTouched: false, rpcRequestTypes: [...new Set(rpcRequests.map(item => item.type))] };
  await writeFile(path.join(artifact, "receipt.json"), JSON.stringify(receipt, null, 2) + "\n");
  console.log(JSON.stringify(receipt, null, 2));
} finally {
  for (const [child, completion] of children) {
    try { process.kill(-child.pid, "SIGTERM"); } catch {}
    await completion.catch(() => {});
  }
  await rm(fixture, { recursive: true, force: true });
}
