import { buildScopedUpstreamUrl, normalizeCompanyId } from "@/app/lib/proxy-safety";
import { declaredBodyTooLarge, readBoundedUtf8Body } from "@/app/lib/integration-import";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

const TASK_COMPANY_LOOKUP_TIMEOUT_MS = 10_000;
const TASK_COMPANY_LOOKUP_MAX_BYTES = 16 * 1024;

/**
 * The company that owns a task, asked of Company OS over the host transport.
 * Any failure reads as "unknown" so callers refuse rather than guess.
 */
export async function lookupTaskCompanyId(upstream: string, taskId: string): Promise<string | null> {
  let url: string;
  try {
    url = buildScopedUpstreamUrl(upstream, "/api/company", ["tasks", taskId, "company"], "");
  } catch {
    return null;
  }
  const headers = new Headers({ Accept: "application/json" });
  const bearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  if (bearer) headers.set("authorization", `Bearer ${bearer}`);
  try {
    const response = await fetch(url, {
      method: "GET",
      headers,
      cache: "no-store",
      signal: AbortSignal.timeout(TASK_COMPANY_LOOKUP_TIMEOUT_MS),
    });
    if (!response.ok) return null;
    if (declaredBodyTooLarge(response.headers, TASK_COMPANY_LOOKUP_MAX_BYTES)) return null;
    const result = await readBoundedUtf8Body(response.body, TASK_COMPANY_LOOKUP_MAX_BYTES);
    if (!result.ok) return null;
    const body = (() => {
      try {
        const parsed = JSON.parse(result.text);
        return isRecordValue(parsed) ? parsed : null;
      } catch {
        return null;
      }
    })();
    return normalizeCompanyId(isStringValue(body?.company_id) ? body.company_id : null);
  } catch {
    return null;
  }
}
