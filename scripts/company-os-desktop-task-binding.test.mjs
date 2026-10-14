import test from 'node:test';
import assert from 'node:assert/strict';
import {generateKeyPairSync,randomUUID,sign} from 'node:crypto';
import {mkdtemp,mkdir,writeFile,rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {join,resolve} from 'node:path';

const root=resolve(import.meta.dirname,'..');
test('broker MCP uses the device task binding and refuses a contradictory origin hint', {timeout:120000},async()=>{
 const home=await mkdtemp('/private/tmp/zeron-broker-binding-');
 try {
  const auth=join(home,'.hsmii');await mkdir(join(auth,'company-os-desktop-agents'),{recursive:true,mode:0o700});
  const company=randomUUID(),principal='zeron-desktop-0123456789abcdef0123',run=randomUUID();
  const human=join(home,'human.env'),worker=join(auth,'company-os-desktop-agents',`${company}.env`),bearer=join(auth,'company-os-api.bearer');
  await writeFile(human,`HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=human-secret\n`,{mode:0o600});
  await writeFile(worker,`HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=task-secret\nHSM_PRINCIPAL=${principal}\n`,{mode:0o600});
  await writeFile(bearer,'transport-secret',{mode:0o600});
  const peer=join(home,'mcp-peer.sh');await writeFile(peer,'#!/bin/bash\nprintf "%s\\n" "$HSM_COMPANY_OS_BINDING_FILE"\n',{mode:0o700});
  const envFile=join(home,'empty.env');await writeFile(envFile,'',{mode:0o600});
  const {privateKey,publicKey}=generateKeyPairSync('ed25519');const now=Math.floor(Date.now()/1000),model='openrouter/openrouter/free';
  const claims={schema:'hsm.company_os.run_capability_grant.v1',grant_id:randomUUID(),company_id:company,principal,role:'worker',run_id:run,provider:'omp',model,scopes:['company_os:tasks'],mcp_tools:['company_os_health'],workspace_roots:[root],command_prefixes:[],egress_domains:[],native_tools:[],allow_subagents:false,risk_ceiling:0.5,issued_at_unix:now,expires_at_unix:now+300,delegable:false};
  const payload=Buffer.from(JSON.stringify(claims)),signature=sign(null,Buffer.concat([Buffer.from('hsm.company_os.run_capability_grant.v1\0'),payload]),privateKey).toString('base64url');
  const env={...process.env,HOME:home,HSM_COMPANY_OS_AUTH_HOME:auth,HSM_COMPANY_OS_BINDING_FILE:human,HSM_COMPANY_API_BEARER_FILE:bearer,HSM_COMMAND_RECEIPT_DIR:join(home,'receipts'),COMPANY_OS_BROKER_ENV_FILE:envFile,COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE:peer,COMPANY_OS_BROKER_PROVIDER:'omp',COMPANY_OS_BROKER_COMPANY_ID:company,COMPANY_OS_BROKER_PRINCIPAL:principal,COMPANY_OS_BROKER_SCOPES:'company_os:tasks',COMPANY_OS_BROKER_RUN_ID:run,COMPANY_OS_BROKER_MODEL:model,COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA:'hsm.company_os.host_model_binding.v1',COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER:'omp',COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL:model,COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE:'zeron_selected',COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY:'zeron',COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE:run,COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY:'deny',COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL:model,COMPANY_OS_BROKER_RUN_GRANT:payload.toString('base64url'),COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE:signature,HSM_RUN_CAPABILITY_VERIFYING_KEY:'base64:'+publicKey.export({type:'spki',format:'der'}).subarray(-32).toString('base64'),COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL:principal,CARGO_HOME:process.env.CARGO_HOME||join(process.env.HOME,'.cargo'),RUSTUP_HOME:process.env.RUSTUP_HOME||join(process.env.HOME,'.rustup')};
  const invoke=()=>spawnSync('bash',[join(root,'scripts/provider-broker-implementation'),'--mcp'],{env,encoding:'utf8',timeout:100000,maxBuffer:512*1024});
  let r=invoke();assert.equal(r.status,0,r.stderr);assert.equal(r.stdout.trim(),worker,'sidecar must use its admitted worker rather than selected human credential');
  env.COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL='different-worker';r=invoke();assert.notEqual(r.status,0,'a provider cannot redirect its admitted identity');assert.equal(r.stdout,'');
  delete env.COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL;r=invoke();assert.equal(r.status,0,r.stderr);assert.equal(r.stdout.trim(),human,'existing agent sessions retain their protected binding path');
 }finally{await rm(home,{recursive:true,force:true});}
});
