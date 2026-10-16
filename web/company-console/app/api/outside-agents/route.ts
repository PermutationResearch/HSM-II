import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { companyCredential } from "@/app/lib/company-access-broker";
import { humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";
import { outsideAgentConsent, outsideAgentHostBody, readOutsideAgentBody } from "@/app/lib/outside-agent-consent-server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

async function handle(req: Request): Promise<Response> {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  return outsideAgentConsent(req, {
    resolveDevice: async (request) => {
      if (!humanDeviceId(request)) throw new Error("Device sign-in required");
      return requireHumanDeviceSession(request);
    },
    request: async (identity, companyId, suffix, body) => {
      const authorization = await companyCredential(identity, companyId);
      const headers = new Headers({ accept: "application/json", "x-hsm-principal-token": authorization.credential });
      const bearer = (process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? "").trim();
      if (bearer) headers.set("authorization", `Bearer ${bearer}`);
      if (body) headers.set("content-type", "application/json");
      const upstream = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
      const response = await fetch(`${upstream}/api/company/companies/${companyId}/human-access/outside-agents${suffix}`, {
        method: body ? "POST" : "GET", headers, body: body ? JSON.stringify(body) : undefined,
        cache: "no-store", redirect: "error", signal: AbortSignal.timeout(15_000),
      });
      const raw = await readOutsideAgentBody(response, 512 * 1024);
      return { status: response.status, body: outsideAgentHostBody(raw ? JSON.parse(raw) : {}) };
    },
  });
}

export const GET = handle;
export const POST = handle;
