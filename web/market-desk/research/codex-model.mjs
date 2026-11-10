import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {stopChild} from '../../research/core/stop-child.mjs';

// The Codex CLI provider the host uses for chat-memory summaries (moved from web/research/core on 2026-11-10: no core module uses it).
const schema=fileURLToPath(new URL('../../research/core/codex-response.schema.json',import.meta.url));
// The CLI uses the user's own Codex login; research tools remain in our validated MCP dispatcher.
export async function codexModelCall({messages,tools}, {command=process.env.RESEARCH_CODEX_BIN||'codex',signal}={}) {
  signal?.throwIfAborted();
  const prompt=`You are choosing the next step in a research conversation. Respond only using the required JSON schema. For a tool call, set name to one provided tool and arguments_json to a JSON object string. Otherwise use content for your answer and an empty tool_calls array. Never invent tool results.\n\n${JSON.stringify({messages,tools})}`;
  const args=['exec','--ignore-user-config','--skip-git-repo-check','--ephemeral','--sandbox','read-only','--disable','shell_tool','--disable','unified_exec','--disable','plugins','--disable','apps','--disable','browser_use','--disable','computer_use','--disable','multi_agent','-c','web_search="disabled"','--output-schema',schema,'-'];
  const env={...process.env};delete env.OPENAI_API_KEY;
  return await new Promise((resolve,reject)=>{
    const child=spawn(command,args,{cwd:'/private/tmp',env,stdio:['pipe','pipe','pipe']});let out='',err='',settled=false;
    const timer=setTimeout(()=>{stopChild(child);finish(new Error('Codex timed out'));},120000);
    function finish(error,value){if(settled)return;settled=true;clearTimeout(timer);signal?.removeEventListener('abort',abort);error?reject(error):resolve(value);}
    function abort(){stopChild(child);finish(signal.reason||new Error('Codex request aborted'));}
    signal?.addEventListener('abort',abort,{once:true});
    child.on('error',()=>finish(new Error('Codex could not start. Install and sign in to Codex CLI.')));
    child.stdout.on('data',chunk=>{out+=chunk;if(out.length>100000){stopChild(child);finish(new Error('Codex response was too large'));}});
    child.stderr.on('data',chunk=>{err=(err+chunk).slice(-8000);});
    child.on('close',code=>{if(code!==0)return finish(new Error(`Codex request failed${/log in|login|unauthorized/i.test(err)?'; check codex login status':''}`));try{const parsed=JSON.parse(out.trim());if(typeof parsed.content!=='string'||!Array.isArray(parsed.tool_calls)||parsed.tool_calls.length>32)throw Error();const calls=parsed.tool_calls.map(c=>{const args=JSON.parse(c.arguments_json);if(typeof c.name!=='string'||!args||typeof args!=='object'||Array.isArray(args))throw Error();return {function:{name:c.name,arguments:args}};});finish(null,{role:'assistant',content:parsed.content,tool_calls:calls});}catch{finish(new Error('Codex returned an invalid research response'));}});
    child.stdin.on('error',()=>{});child.stdin.end(prompt);
  });
}
