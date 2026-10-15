import assert from "node:assert/strict";
import test from "node:test";
import { CompanyOsMcpClient } from "./client.js";
import { createCompanyOsMcpServer } from "./tool-definitions.js";

const company = "10000000-0000-4000-8000-000000000001";
const run = "20000000-0000-4000-8000-000000000002";
const source = 'root = Stack([Text("Hello")]);';
function fixture() {
  const requests: Array<{url:string;method:string;body:unknown;principal:string|null}> = [];
  const fetchImpl: typeof fetch = async (input,init) => {
    requests.push({url:String(input),method:init?.method ?? "GET",body:JSON.parse(String(init?.body)),principal:new Headers(init?.headers).get("x-hsm-principal-token")});
    return new Response(JSON.stringify({id:run,revision:1}),{headers:{"Content-Type":"application/json"}});
  };
  const client = new CompanyOsMcpClient({apiBase:"http://company.test",defaultCompanyId:company,principalCompanyId:company,principalToken:"tenant-token",approvalMode:"strict",fetchImpl});
  const runtime = createCompanyOsMcpServer({client,loadAuthFiles:false,reloadAuth:()=>undefined});
  const tool = runtime.toolDefinitions.get("company_os_openui");
  assert.ok(tool,"OpenUI authoring must be available in executable MCP definitions");
  return {tool,requests};
}

test("OpenUI MCP publishes source through the authenticated compiler with stable run and replay identity",async()=>{
  const {tool,requests}=fixture();
  const input={operation:"publish",source,title:"Hello",run_id:run,idempotency_key:"authoring-once"};
  await assert.rejects(async()=>tool.handler(input),/approval|confirm/i);
  assert.equal(requests.length,0);
  await tool.handler({...input,confirm:true});
  assert.equal(requests.length,1);
  assert.deepEqual(requests[0],{url:`http://company.test/api/company/companies/${company}/openui`,method:"POST",principal:"tenant-token",body:{operation:"publish",companyId:company,source,runId:run,title:"Hello",idempotencyKey:"authoring-once",state:{}}});
});

test("OpenUI MCP rejects tenant escape, operator operations, oversized bytes, and missing publication prerequisites",async()=>{
  const {tool,requests}=fixture();
  for(const input of [
    {operation:"compile",source,company_id:run,confirm:true},
    {operation:"submit",surface_id:run,confirm:true},
    {operation:"compile",source:"é".repeat(131073),confirm:true},
    {operation:"publish",source,title:"x".repeat(161),run_id:run,idempotency_key:"once",confirm:true},
    {operation:"publish",source,title:"é".repeat(81),run_id:run,idempotency_key:"once",confirm:true},
    {operation:"publish",source,title:"Hello",idempotency_key:"once",confirm:true},
    {operation:"publish",source,title:"Hello",run_id:run,confirm:true},
  ]) await assert.rejects(async()=>tool.handler(input));
  assert.equal(requests.length,0);
});

test("OpenUI MCP compile and read use selected company and typed request fields",async()=>{
  const {tool,requests}=fixture();
  await tool.handler({operation:"compile",source,is_streaming:true,confirm:true});
  await tool.handler({operation:"read",surface_id:run,confirm:true});
  assert.deepEqual(requests.map(request=>request.body),[
    {operation:"compile",companyId:company,source,isStreaming:true},
    {operation:"read",companyId:company,surfaceId:run},
  ]);
});
