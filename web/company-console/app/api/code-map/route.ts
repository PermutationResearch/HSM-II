import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { promisify } from "node:util";

import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import { resolveTtlMs, SingleflightCache } from "@/app/lib/command-cache";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const run = promisify(execFile);
const SCRIPT = join("scripts", "company-os-map.mjs");
const COMMAND_TIMEOUT_MS = 60_000;
const MAX_OUTPUT_BYTES = 64 * 1024 * 1024;
const DEFAULT_DAYS = 60;
const MAX_DAYS = 365;

// Measuring reads every tracked source file and walks the commit log, so one
// result is shared across viewers for a short window.
const cache = new SingleflightCache({
  ttlMs: resolveTtlMs(process.env.HSM_CODE_MAP_CACHE_MS, 30_000),
  maxEntries: 8,
});

/** The checkout that holds `scripts/company-os-map.mjs`: the configured repo, else cwd or its grandparent. */
function checkoutRoot(): string | null {
  const configured = process.env.HSM_COMPANY_OS_REPO?.trim();
  const candidates = configured ? [resolve(configured)] : [process.cwd(), resolve(process.cwd(), "..", "..")];
  return candidates.find((candidate) => existsSync(join(candidate, SCRIPT))) ?? null;
}

function requestedDays(raw: string | null): number {
  const value = Number(raw);
  return Number.isInteger(value) && value >= 1 && value <= MAX_DAYS ? value : DEFAULT_DAYS;
}

/** GET /api/code-map?days=60 → `company-os map --json` for this checkout. */
export async function GET(request: Request): Promise<Response> {
  if (!verifyOperatorToken(request)) return unauthorizedResponse("json");
  const root = checkoutRoot();
  if (!root) {
    return Response.json(
      { error: "Code map unavailable", detail: `No ${SCRIPT} found next to the console.` },
      { status: 404, headers: { "Cache-Control": "no-store" } },
    );
  }
  const days = requestedDays(new URL(request.url).searchParams.get("days"));
  try {
    const body = await cache.run(`${root}\0${days}`, async () => {
      const { stdout } = await run(process.execPath, [join(root, SCRIPT), "--json", "--days", String(days), "--root", root], {
        timeout: COMMAND_TIMEOUT_MS,
        maxBuffer: MAX_OUTPUT_BYTES,
      });
      return stdout;
    });
    return new Response(body, {
      headers: { "Cache-Control": "no-store", "Content-Type": "application/json; charset=utf-8" },
    });
  } catch (error) {
    const detail = error instanceof Error ? error.message.slice(0, 2_000) : String(error);
    return Response.json({ error: "Code map failed", detail }, { status: 502, headers: { "Cache-Control": "no-store" } });
  }
}
