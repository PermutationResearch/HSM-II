import { closeSync, constants, fstatSync, mkdirSync, openSync, writeSync } from "node:fs";
import { basename, dirname, isAbsolute } from "node:path";

const AUDIT_SCHEMA = "hsm.company_os.mcp_call_audit.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const TOOL_NAME = /^company_os_[a-z0-9_-]{1,128}$/;

type AuditEnvironment = Record<string, string | undefined>;

/** Check the sink before running the tool, but only attest a settled success. */
export async function withMcpCallAudit<T>(
  tool: string,
  run: () => Promise<T>,
  env: AuditEnvironment = process.env,
): Promise<T> {
  const required = env.HSM_COMPANY_OS_MCP_AUDIT_REQUIRED === "1";
  const auditPath = env.HSM_COMPANY_OS_MCP_AUDIT_PATH?.trim();
  const runId = env.COMPANY_OS_BROKER_RUN_ID?.trim();

  if (!auditPath) {
    if (required) throw new Error("governed MCP audit path is required");
    return run();
  }
  if (!runId || !UUID.test(runId)) throw new Error("governed MCP audit run id is malformed");
  if (!TOOL_NAME.test(tool)) throw new Error("governed MCP audit tool name is malformed");
  if (!isAbsolute(auditPath) || basename(auditPath) !== `${runId}.mcp.jsonl`) {
    throw new Error("governed MCP audit path does not match the admitted run");
  }

  mkdirSync(dirname(auditPath), { recursive: true, mode: 0o700 });
  const fd = openSync(
    auditPath,
    constants.O_WRONLY | constants.O_APPEND | constants.O_CREAT | constants.O_NOFOLLOW,
    0o600,
  );
  try {
    const metadata = fstatSync(fd);
    if (!metadata.isFile() || (metadata.mode & 0o777) !== 0o600) {
      throw new Error("governed MCP audit file must be a mode-0600 regular file");
    }
    const result = await run();
    writeSync(fd, `${JSON.stringify({ schema: AUDIT_SCHEMA, run_id: runId, tool })}\n`);
    return result;
  } finally {
    closeSync(fd);
  }
}
