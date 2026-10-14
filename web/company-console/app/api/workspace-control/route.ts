import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";
const run = promisify(execFile);

/** Local diagnostic projection only. No request parameter becomes a command. */
export async function GET(request: Request): Promise<Response> {
  if (!verifyOperatorToken(request)) return unauthorizedResponse("json");
  const configured = process.env.HSM_COMPANY_OS_REPO?.trim();
  const roots = configured ? [resolve(configured)] : [process.cwd(), resolve(process.cwd(), "../..")];
  const root = roots.find((candidate) => existsSync(join(candidate, "scripts/company-os-readiness.mjs")));
  if (!root) return Response.json({ error: "Workspace diagnostics unavailable" }, { status: 404 });
  try {
    const { stdout } = await run("bash", [join(root, "scripts/company-os"), "action", "invoke", "cockpit.refresh", "--json"], {
      cwd: root, timeout: 60_000, maxBuffer: 1024 * 1024,
    });
    return new Response(stdout, { headers: { "Content-Type": "application/json", "Cache-Control": "no-store" } });
  } catch {
    return Response.json({ error: "Workspace diagnostics failed. Inspect the local action CLI for evidence." }, { status: 502 });
  }
}
