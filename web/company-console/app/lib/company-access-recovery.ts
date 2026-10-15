const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

/**
 * Principal refresh can replay only HTTP-safe reads plus the one bounded PPL
 * query whose API uses POST despite having no Company OS write side effects.
 */
export function canRetryCompanyPrincipalRead(method: string, pathSegments: string[]): boolean {
  const normalizedMethod = method.toUpperCase();
  if (normalizedMethod === "GET" || normalizedMethod === "HEAD") return true;
  return normalizedMethod === "POST"
    && pathSegments.length === 4
    && pathSegments[0] === "companies"
    && COMPANY_ID.test(pathSegments[1] ?? "")
    && pathSegments[2] === "traces"
    && pathSegments[3] === "query";
}

export type CompanyReadRecoveryResult = { response: Response; retried: boolean };

/** Retry a rejected read exactly once after its caller refreshes the bound principal. */
export async function retrySafeCompanyReadAfterUnauthorized(input: {
  response: Response;
  safeRead: boolean;
  refreshCredential(): Promise<void>;
  retryRequest(): Promise<Response>;
}): Promise<CompanyReadRecoveryResult> {
  if (input.response.status !== 401 || !input.safeRead) {
    return { response: input.response, retried: false };
  }
  await input.response.body?.cancel().catch(() => undefined);
  await input.refreshCredential();
  return { response: await input.retryRequest(), retried: true };
}

/**
 * Whether a failed company principal exchange means this device has lost access
 * to the selected company, so the selection must be dropped instead of retried.
 * 401/403 are revoked access; 404 is a company that no longer exists; any other
 * 4xx except 408/429 cannot succeed on retry. 5xx (and network failures, which
 * callers map to 503) are transient and keep the saved selection.
 */
export function companyAccessWasLost(status: number): boolean {
  return status >= 400 && status < 500 && status !== 408 && status !== 429;
}
