import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";

const trace = process.env.COMPANY_OS_OMP_COMPAT_TRACE;
if (!trace) throw new Error("COMPANY_OS_OMP_COMPAT_TRACE is required");

function record(method) {
  appendFileSync(trace, `${method}\n`);
}

function reply(id, result) {
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, result })}\n`);
}

const tools = [
  { name: "company_os_health", description: "Read Company OS health", inputSchema: { type: "object", properties: {} } },
  { name: "company_os_get_company", description: "Read one company", inputSchema: {
    type: "object", properties: { company_id: { type: "string" } }, required: ["company_id"],
  } },
];

for await (const line of createInterface({ input: process.stdin })) {
  let request;
  try { request = JSON.parse(line); } catch { continue; }
  if (typeof request.method !== "string") continue;
  record(request.method);
  if (request.id === undefined) continue;
  switch (request.method) {
    case "initialize":
      reply(request.id, {
        protocolVersion: request.params?.protocolVersion ?? "2025-03-26",
        capabilities: { tools: {}, resources: {}, prompts: {} },
        serverInfo: { name: "company-os-omp-compat-fixture", version: "1.0.0" },
      });
      break;
    case "tools/list": reply(request.id, { tools }); break;
    case "resources/list": reply(request.id, { resources: [] }); break;
    case "prompts/list": reply(request.id, { prompts: [] }); break;
    case "ping": reply(request.id, {}); break;
    case "tools/call":
      reply(request.id, tools.some((tool) => tool.name === request.params?.name)
        ? { content: [{ type: "text", text: JSON.stringify({ ok: true }) }] }
        : { isError: true, content: [{ type: "text", text: "unknown tool" }] });
      break;
    default:
      process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id: request.id, error: {
        code: -32601, message: "Method not found",
      } })}\n`);
  }
}
