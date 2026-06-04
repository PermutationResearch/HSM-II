import { companyOsUrl } from "@/app/lib/company-api-url";

export type WorkspaceUploadResult = {
  ok?: boolean;
  path?: string;
  byte_len?: number;
  filename?: string;
  pdf_extract_ok?: boolean;
  pdf_text_chars?: number;
  pdf_extract_method?: "native" | "stream" | "ocr";
  pdf_ocr_pages?: number;
  pdf_extract_error?: string;
  ingest?: { queued?: boolean; artifact?: { id?: string }; error?: string };
  error?: string;
};

export async function uploadWorkspaceDocument(
  apiBase: string,
  companyId: string,
  opts: {
    file: File;
    dir: string;
    autoIndex?: boolean;
  },
): Promise<WorkspaceUploadResult> {
  const form = new FormData();
  form.append("file", opts.file, opts.file.name);
  const qs = new URLSearchParams();
  if (opts.dir.trim()) qs.set("dir", opts.dir.trim());
  if (opts.autoIndex) qs.set("auto_index", "1");
  const url = companyOsUrl(
    apiBase,
    `/api/company/companies/${companyId}/workspace/upload?${qs.toString()}`,
  );
  const r = await fetch(url, { method: "POST", body: form });
  const j = (await r.json().catch(() => ({}))) as WorkspaceUploadResult & { error?: string };
  if (!r.ok) {
    throw new Error(j.error ?? `upload failed (${r.status})`);
  }
  return j;
}

export async function ingestWorkspaceFile(
  apiBase: string,
  companyId: string,
  path: string,
  extractedText?: string,
): Promise<unknown> {
  const r = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/memory/ingest/file`),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        path,
        scope: "shared",
        ...(extractedText?.trim() ? { extracted_text: extractedText } : {}),
      }),
    },
  );
  const j = await r.json().catch(() => ({}));
  if (!r.ok && r.status !== 202) {
    const err =
      typeof j === "object" && j && "error" in j && typeof (j as { error: string }).error === "string"
        ? (j as { error: string }).error
        : `ingest failed (${r.status})`;
    throw new Error(err);
  }
  return j;
}
