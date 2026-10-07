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
