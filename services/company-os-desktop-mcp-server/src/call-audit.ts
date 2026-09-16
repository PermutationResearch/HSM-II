import { closeSync, constants, fstatSync, mkdirSync, openSync, writeSync } from "node:fs";
import { basename, dirname, isAbsolute } from "node:path";
import { DESKTOP_TOOL_NAMES } from "./contracts.js";

// Same secret-free run audit schema consumed by Zeron's MCP audit cursor.
export function recordDesktopCall(tool: typeof DESKTOP_TOOL_NAMES[number], env = process.env) {
  const path = env.HSM_COMPANY_OS_MCP_AUDIT_PATH;
  if (!path) {
    if (env.HSM_COMPANY_OS_MCP_AUDIT_REQUIRED === "1") throw new Error("governed desktop MCP audit path is required");
    return;
  }
  const run = env.HSM_COMPANY_DESKTOP_RUN_ID;
  if (!run || !/^[0-9a-f-]{36}$/i.test(run) || !isAbsolute(path) || basename(path) !== `${run}.mcp.jsonl`) {
    throw new Error("desktop MCP audit path must match the admitted run");
  }
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const fd = openSync(path, constants.O_WRONLY | constants.O_APPEND | constants.O_CREAT | constants.O_NOFOLLOW, 0o600);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || (stat.mode & 0o777) !== 0o600) throw new Error("desktop MCP audit must be a mode-0600 regular file");
    writeSync(fd, `${JSON.stringify({ schema: "hsm.company_os.mcp_call_audit.v1", run_id: run, tool })}\n`);
  } finally { closeSync(fd); }
}
