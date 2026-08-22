import { companyOsUrl } from "@/app/lib/company-api-url";
import { isJsonValue, isRecordValue, isStringValue } from "@/app/lib/json-value";

export type FetchWorkspaceFileResult =
  | { ok: true; content: string }
  | { ok: false; status: number; error: string };

/** GET file under company hsmii_home (relative path, e.g. visions.md). */
export async function fetchCompanyWorkspaceFile(
  apiBase: string,
  companyId: string,
  relPath: string,
): Promise<FetchWorkspaceFileResult> {
  const url = companyOsUrl(
    apiBase,
    `/api/company/companies/${companyId}/workspace/file?path=${encodeURIComponent(relPath)}`,
  );
  const r = await fetch(url);
  const raw = await r.json().catch(() => ({}));
  const value = isJsonValue(raw) ? raw : {};
  const j = isRecordValue(value) ? value : {};
  if (!r.ok) {
    return { ok: false, status: r.status, error: isStringValue(j.error) ? j.error : r.statusText };
  }
  return { ok: true, content: isStringValue(j.content) ? j.content : "" };
}
