import assert from "node:assert/strict";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { connectOutsideAgentDesktop, discoverOutsideAgentDevice } from "./outside-agent-desktop.js";
import { resolveOutsideAgentConfig, type OutsideAgentGrant } from "./outside-agent-config.js";

async function fixture(guard: boolean) {
  const directory = await mkdtemp(join(tmpdir(), "outside-agent-native-fixture-"));
  const executable = join(directory, "desktop");
  await writeFile(executable, `#!${process.execPath}
import { createInterface } from 'node:readline';
const send=(id,result)=>process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\\n');
createInterface({input:process.stdin}).on('line',line=>{
 const r=JSON.parse(line);
 if(r.method==='initialize') send(r.id,{protocolVersion:r.params.protocolVersion,serverInfo:{name:'fixture',version:'1'},capabilities:{tools:{},experimental:{companyOsOutsideAgentGrants:{version:${guard ? 1 : 0}}}}});
 if(r.method==='tools/call') send(r.id,{content:[{type:'text',text:JSON.stringify({localDeviceId:'desktop',grant:process.env.ZERON_OUTSIDE_AGENT_GRANT?JSON.parse(process.env.ZERON_OUTSIDE_AGENT_GRANT):null,hostCredentialLeaked:!!process.env.HSM_COMPANY_PRINCIPAL_TOKEN})}]});
});
`, { mode: 0o700 });
  const config = resolveOutsideAgentConfig({ HSM_COMPANY_ID: "company", HSM_COMPANY_PRINCIPAL_COMPANY_ID: "company",
    HSM_COMPANY_PRINCIPAL_TOKEN: "host-private", HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE: executable });
  return { config, async close() { await rm(directory, { recursive: true }); } };
}

test("an older desktop executable cannot serve an outside-agent grant", async () => {
  const f = await fixture(false);
  try { await assert.rejects(discoverOutsideAgentDevice(f.config), /rebuilt with outside-agent grant enforcement/); }
  finally { await f.close(); }
});

test("desktop device is verified and child receives only its grant, without host credentials", async () => {
  const f = await fixture(true);
  const previous = process.env.HSM_COMPANY_PRINCIPAL_TOKEN;
  process.env.HSM_COMPANY_PRINCIPAL_TOKEN = "test-host-private";
  try {
    assert.equal(await discoverOutsideAgentDevice(f.config), "desktop");
    f.config.deviceId = "wrong-device";
    await assert.rejects(discoverOutsideAgentDevice(f.config), /does not match local desktop/);
    f.config.deviceId = "desktop";
    const grant: OutsideAgentGrant = { id: "grant", client_id: "client", company_id: "company", mode: "read_only", project_ids: [], device_id: "desktop", sandbox: "workspace-write" };
    const desktop = await connectOutsideAgentDesktop(f.config, grant);
    try {
      const result = await desktop.callTool("whoami", {});
      assert.equal(result.content[0].type, "text");
      if (result.content[0].type === "text") {
        const value = JSON.parse(result.content[0].text);
        assert.equal(value.hostCredentialLeaked, false);
        assert.deepEqual(value.grant, grant);
      }
    } finally { await desktop.close(); }
  } finally {
    if (previous === undefined) delete process.env.HSM_COMPANY_PRINCIPAL_TOKEN;
    else process.env.HSM_COMPANY_PRINCIPAL_TOKEN = previous;
    await f.close();
  }
});
