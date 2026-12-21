import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, chmodSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { codexStreamingModelCall } from '../models/streaming-models.mjs';

test('Codex receives the attached image as image input rather than text', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'research-image-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const bin = join(dir, 'provider');
  writeFileSync(bin, `#!/usr/bin/env node
let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'x'}}}));if(m.id===3){const image=m.params.input.find(x=>x.type==='image');const content=image?.url||'missing';console.log(JSON.stringify({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content,tool_calls:[]})}}));console.log(JSON.stringify({method:'turn/completed',params:{turn:{status:'completed'}}}));}}});`);
  chmodSync(bin, 0o755);
  const image = 'data:image/png;base64,aW1hZ2U=';
  const result = await codexStreamingModelCall({ messages: [], tools: [], images: [{ media_type: 'image/png', data: 'aW1hZ2U=' }] }, { command: bin });
  assert.equal(result.content, image);
});
