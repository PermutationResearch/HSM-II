#!/usr/bin/env node

import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const omp = process.env.COMPANY_OS_OMP_BIN || "omp";
const adapter = resolve(process.env.COMPANY_OS_OMP_ADAPTER
  || join(scriptDir, "..", "node_modules", "pi-mcp-adapter", "index.ts"));
if (!existsSync(adapter)) throw new Error(`Pinned OMP MCP adapter is missing: ${adapter}`);
const profileWriter = join(scriptDir, "..", "dist", "omp-integration.js");
if (!existsSync(profileWriter)) throw new Error("Build the Company OS MCP package before running the OMP compatibility smoke");
const { COMPANYOS_MCP_STDIO, writeOmpCompanyProfile } = await import(pathToFileURL(profileWriter).href);
const adapterManifest = join(dirname(adapter), "package.json");
const adapterVersion = existsSync(adapterManifest)
  ? JSON.parse(readFileSync(adapterManifest, "utf8")).version : "custom";

const version = execFileSync(omp, ["--version"], { encoding: "utf8", timeout: 10_000 }).trim();
const root = mkdtempSync(join(tmpdir(), "companyos-omp-compat-"));
const bin = join(root, "bin");
const traceFile = join(root, "mcp-trace.txt");
const fixture = pathToFileURL(join(scriptDir, "omp-compat-stdio-server.mjs")).href;
mkdirSync(bin);
writeFileSync(traceFile, "");
writeFileSync(join(bin, "companyos"), `#!/usr/bin/env node
if (process.argv.slice(2).join(" ") !== ${JSON.stringify(COMPANYOS_MCP_STDIO.args.join(" "))}) process.exit(2);
await import(${JSON.stringify(fixture)});
`, { mode: 0o755 });
await writeOmpCompanyProfile(root);

const child = spawn(omp, [
  "--mode", "rpc", "--no-ui", "--no-session", "--no-tools", "--no-skills", "--no-rules",
  "--no-extensions", "--extension", adapter, "--model", "openai/gpt-5.2",
], {
  cwd: root,
  detached: process.platform !== "win32",
  env: {
    PATH: `${bin}:${process.env.PATH || ""}`,
    HOME: root,
    TMPDIR: root,
    PI_CODING_AGENT_DIR: root,
    OPENAI_API_KEY: "omp-compatibility-no-model-call",
    COMPANY_OS_OMP_COMPAT_TRACE: traceFile,
  },
  stdio: ["pipe", "pipe", "pipe"],
});

let stdout = "";
let stderr = "";
child.stdout.setEncoding("utf8").on("data", (chunk) => { stdout += chunk; });
child.stderr.setEncoding("utf8").on("data", (chunk) => { stderr += chunk; });
child.stdin.write(`${JSON.stringify({ type: "get_state" })}\n`);

function frames() {
  return stdout.split("\n").filter(Boolean).flatMap((line) => {
    try { return [JSON.parse(line)]; } catch { return []; }
  });
}

function trace() {
  return readFileSync(traceFile, "utf8").trim().split("\n").filter(Boolean);
}

function stop() {
  if (child.exitCode !== null || child.signalCode !== null || !child.pid) return;
  try { process.kill(process.platform === "win32" ? child.pid : -child.pid, "SIGTERM"); } catch { /* exited */ }
}

try {
  const deadline = Date.now() + 12_000;
  while (Date.now() < deadline && child.exitCode === null && child.signalCode === null) {
    const output = frames();
    if (output.some((frame) => frame.type === "ready")
        && output.some((frame) => frame.commands?.some((command) => command.name === "mcp"))
        && output.some((frame) => frame.type === "response")
        && trace().includes("tools/list")) break;
    await new Promise((done) => setTimeout(done, 100));
  }
  const output = frames();
  const methods = trace();
  const checks = {
    rpc_ready: output.some((frame) => frame.type === "ready"),
    adapter_command: output.some((frame) => frame.commands?.some((command) => command.name === "mcp")),
    rpc_response: output.some((frame) => frame.type === "response"),
    mcp_initialize: methods.includes("initialize"),
    mcp_tools_list: methods.includes("tools/list"),
    no_mcp_tool_call: !methods.includes("tools/call"),
  };
  const passed = Object.values(checks).every(Boolean);
  console.log(JSON.stringify({
    schema: "hsm.company_os.omp_mcp_compatibility.v1", omp_version: version,
    adapter: `pi-mcp-adapter/${adapterVersion}`,
    profile: `${COMPANYOS_MCP_STDIO.command} ${COMPANYOS_MCP_STDIO.args.join(" ")}`,
    passed, checks, ...(passed ? {} : { stderr: stderr.slice(0, 1200) }),
  }, null, 2));
  if (!passed) process.exitCode = 1;
} finally {
  stop();
  await new Promise((done) => {
    if (child.exitCode !== null || child.signalCode !== null) return done();
    const timer = setTimeout(() => {
      if (child.pid) {
        try { process.kill(process.platform === "win32" ? child.pid : -child.pid, "SIGKILL"); } catch { /* exited */ }
      }
      done();
    }, 2_000);
    child.once("exit", () => { clearTimeout(timer); done(); });
  });
  rmSync(root, { recursive: true, force: true });
}
