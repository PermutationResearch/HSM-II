import "server-only";

import { companyCredential, requireDeviceIdentity, validateEmailDeviceSession } from "@/app/lib/company-access-broker";
import { verifyOperatorToken } from "@/app/lib/auth";
import { normalizeCompanyId } from "@/app/lib/proxy-safety";

export const HUMAN_DEVICE_COOKIE = "hsm_human_device";
export const HUMAN_COMPANY_COOKIE = "hsm_human_company_id";
const LEGACY_PRINCIPAL_COOKIE = "hsm_principal_token";
const LEGACY_COMPANY_COOKIE = "hsm_principal_company_id";

export type CompanyPrincipalSession = { token: string; companyId: string };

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
  const cookie = humanDeviceId(req);
  if (!cookie) throw new Error("This device needs to sign in");
  const separator = cookie.indexOf(".");
  if (separator >= 0) {
    const deviceId = cookie.slice(0, separator);
    const secret = cookie.slice(separator + 1);
    if (!/^[0-9a-f-]{36}$/i.test(deviceId) || !/^[A-Za-z0-9_-]{43}$/.test(secret)) {
      throw new Error("This device session is invalid");
    }
    const identity = await requireDeviceIdentity(deviceId);
    const verified = await validateEmailDeviceSession(deviceId, secret);
    if (verified.deviceId !== identity.deviceId || verified.identityId !== identity.humanIdentityId) {
      throw new Error("This device session does not match its identity");
    }
    return identity;
  }
  // Legacy UUID-only cookies were minted behind the deployment operator key.
  // They are never sufficient to enter account-authenticated routes by themselves.
  if (!verifyOperatorToken(req)) throw new Error("This device session is invalid");
  return requireDeviceIdentity(cookie);
}

/** Admit only a host-validated email session or the deployment operator key. */
export async function hasHumanOrOperatorSession(req: Request): Promise<boolean> {
  if (verifyOperatorToken(req)) return true;
  try {
    await requireHumanDeviceSession(req);
    return true;
  } catch {
    return false;
  }
}

/**
 * Resolve the server-only transport credential for special-purpose Next routes
 * that do not pass through the generic Company OS proxy. A present human
 * session fails closed; legacy cookies are considered only when no human
 * company is selected and remain an explicit advanced-recovery path.
 */
export async function resolveCompanyPrincipalSession(req: Request): Promise<CompanyPrincipalSession | null> {
  const humanCompanyId = normalizeCompanyId(cookieValue(req, HUMAN_COMPANY_COOKIE));
  if (humanCompanyId) {
    try {
      const identity = await requireHumanDeviceSession(req);
      const authorization = await companyCredential(identity, humanCompanyId);
      return { token: authorization.credential, companyId: humanCompanyId };
    } catch {
      return null;
    }
  }

  const companyId = normalizeCompanyId(cookieValue(req, LEGACY_COMPANY_COOKIE));
  const token = cookieValue(req, LEGACY_PRINCIPAL_COOKIE)?.trim() ?? "";
  return companyId && token ? { token, companyId } : null;
}
