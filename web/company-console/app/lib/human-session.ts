import "server-only";

import {
  companyCredential,
  companyTaskCredential,
  refreshCompanyTaskCredentialAfterRejection,
  requireDeviceIdentity,
} from "@/app/lib/company-access-broker";
import { normalizeCompanyId } from "@/app/lib/proxy-safety";

export const HUMAN_DEVICE_COOKIE = "hsm_human_device";
export const HUMAN_COMPANY_COOKIE = "hsm_human_company_id";
const LEGACY_PRINCIPAL_COOKIE = "hsm_principal_token";
const LEGACY_COMPANY_COOKIE = "hsm_principal_company_id";

/** Re-exchange a task credential the upstream rejected; resolves the replacement. */
export type TaskCredentialRefresh = (rejectedToken: string) => Promise<{ token: string; principal: string }>;

export type CompanyPrincipalSession = {
  token: string;
  companyId: string;
  principal?: string;
  refreshTask?: TaskCredentialRefresh;
};

function cookieValue(req: Request, name: string): string | null {
  for (const part of (req.headers.get("cookie") ?? "").split(";")) {
    const separator = part.indexOf("=");
    if (separator <= 0 || part.slice(0, separator).trim() !== name) continue;
    const raw = part.slice(separator + 1).trim();
    try {
      return decodeURIComponent(raw);
    } catch {
      return raw;
    }
  }
  return null;
}

export function humanDeviceId(req: Request): string | null {
  return cookieValue(req, HUMAN_DEVICE_COOKIE)?.trim() || null;
}

export async function requireHumanDeviceSession(req: Request) {
  return requireDeviceIdentity(humanDeviceId(req));
}

/**
 * Resolve the server-only transport credential for special-purpose Next routes
 * that do not pass through the generic Company OS proxy. A present human
 * session fails closed; legacy cookies are considered only when no human
 * company is selected and remain an explicit advanced-recovery path.
 */
async function resolveCompanySession(req: Request, taskExecution: boolean): Promise<CompanyPrincipalSession | null> {
  const humanCompanyId = normalizeCompanyId(cookieValue(req, HUMAN_COMPANY_COOKIE));
  if (humanCompanyId) {
    try {
      const identity = await requireHumanDeviceSession(req);
      if (!taskExecution) {
        const authorization = await companyCredential(identity, humanCompanyId);
        return { token: authorization.credential, companyId: humanCompanyId };
      }
      const authorization = await companyTaskCredential(identity, humanCompanyId);
      return {
        token: authorization.credential,
        companyId: humanCompanyId,
        principal: authorization.principal,
        refreshTask: async (rejectedToken) => {
          const refreshed = await refreshCompanyTaskCredentialAfterRejection(identity, humanCompanyId, rejectedToken);
          return { token: refreshed.credential, principal: refreshed.principal };
        },
      };
    } catch {
      return null;
    }
  }

  const companyId = normalizeCompanyId(cookieValue(req, LEGACY_COMPANY_COOKIE));
  const token = cookieValue(req, LEGACY_PRINCIPAL_COOKIE)?.trim() ?? "";
  return companyId && token ? { token, companyId } : null;
}

export async function resolveCompanyPrincipalSession(req: Request): Promise<CompanyPrincipalSession | null> {
  return resolveCompanySession(req, false);
}

/** Resolve worker authority only for task execution routes; a human-session failure stays closed. */
export async function resolveCompanyTaskSession(req: Request): Promise<CompanyPrincipalSession | null> {
  return resolveCompanySession(req, true);
}
