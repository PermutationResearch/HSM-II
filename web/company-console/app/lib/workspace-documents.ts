import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  isBooleanValue,
  isJsonValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonValue,
} from "@/app/lib/json-value";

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

export type WorkspaceIngestResult = {
  queued?: boolean;
  artifact?: { id?: string };
  error?: string;
};

function parsePdfExtractMethod(value: JsonValue | undefined): WorkspaceUploadResult["pdf_extract_method"] {
  if (value === "native" || value === "stream" || value === "ocr") return value;
  return undefined;
}

function parseWorkspaceUploadResult(value: JsonValue): WorkspaceUploadResult {
  const object = isRecordValue(value) ? value : {};
  const ingest = isRecordValue(object.ingest) ? object.ingest : null;
  const artifact = ingest && isRecordValue(ingest.artifact) ? ingest.artifact : null;
  return {
    ok: isBooleanValue(object.ok) ? object.ok : undefined,
    path: isStringValue(object.path) ? object.path : undefined,
    byte_len: isNumberValue(object.byte_len) ? object.byte_len : undefined,
    filename: isStringValue(object.filename) ? object.filename : undefined,
    pdf_extract_ok: isBooleanValue(object.pdf_extract_ok) ? object.pdf_extract_ok : undefined,
    pdf_text_chars: isNumberValue(object.pdf_text_chars) ? object.pdf_text_chars : undefined,
    pdf_extract_method: parsePdfExtractMethod(object.pdf_extract_method),
    pdf_ocr_pages: isNumberValue(object.pdf_ocr_pages) ? object.pdf_ocr_pages : undefined,
    pdf_extract_error: isStringValue(object.pdf_extract_error) ? object.pdf_extract_error : undefined,
    ingest: ingest
      ? {
          queued: isBooleanValue(ingest.queued) ? ingest.queued : undefined,
          artifact: artifact ? { id: isStringValue(artifact.id) ? artifact.id : undefined } : undefined,
          error: isStringValue(ingest.error) ? ingest.error : undefined,
        }
      : undefined,
    error: isStringValue(object.error) ? object.error : undefined,
  };
}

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
  const raw = await r.json().catch(() => ({}));
  const j = parseWorkspaceUploadResult(isJsonValue(raw) ? raw : {});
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
): Promise<WorkspaceIngestResult> {
  type WorkspaceIngestRequest = { path: string; scope: "shared"; extracted_text?: string };
  const body: WorkspaceIngestRequest = { path, scope: "shared" };
  if (extractedText?.trim()) body.extracted_text = extractedText;
  const r = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/memory/ingest/file`),
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  const raw = await r.json().catch(() => ({}));
  const decoded = isJsonValue(raw) ? raw : {};
  const object = isRecordValue(decoded) ? decoded : {};
  const artifact = isRecordValue(object.artifact) ? object.artifact : null;
  const j: WorkspaceIngestResult = {
    queued: isBooleanValue(object.queued) ? object.queued : undefined,
    artifact: artifact ? { id: isStringValue(artifact.id) ? artifact.id : undefined } : undefined,
    error: isStringValue(object.error) ? object.error : undefined,
  };
  if (!r.ok && r.status !== 202) {
    const err = j.error ?? `ingest failed (${r.status})`;
    throw new Error(err);
  }
  return j;
}
