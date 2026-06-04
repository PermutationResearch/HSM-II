"use client";

import { useCallback, useRef, useState } from "react";
import { FileUp, Loader2 } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { cn } from "@/app/lib/utils";
import { uploadWorkspaceDocument, type WorkspaceUploadResult } from "@/app/lib/workspace-documents";

const ACCEPT =
  ".md,.txt,.pdf,.json,.csv,.html,.htm,.doc,.docx,.png,.jpg,.jpeg,.webp,.mp3,.wav,.m4a";

type Props = {
  apiBase: string;
  companyId: string;
  /** Relative directory under hsmii_home (e.g. agents/corey/docs). */
  uploadDir: string;
  disabled?: boolean;
  onUploaded?: (result: WorkspaceUploadResult) => void;
  onError?: (message: string) => void;
};

export function WorkspaceDocumentUpload({
  apiBase,
  companyId,
  uploadDir,
  disabled,
  onUploaded,
  onError,
}: Props) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [dragOver, setDragOver] = useState(false);
  const [busy, setBusy] = useState(false);
  const [indexAsSource, setIndexAsSource] = useState(true);
  const [lastStatus, setLastStatus] = useState<string | null>(null);

  const runUpload = useCallback(
    async (files: FileList | File[]) => {
      const list = Array.from(files);
      if (list.length === 0 || disabled || busy) return;
      setBusy(true);
      setLastStatus(null);
      try {
        for (const file of list) {
          const result = await uploadWorkspaceDocument(apiBase, companyId, {
            file,
            dir: uploadDir,
            autoIndex: indexAsSource,
          });
          const ingestNote = result.ingest?.queued
            ? " · indexing for chat"
            : result.ingest?.error
              ? ` · index: ${result.ingest.error}`
              : "";
          const pdfNote =
            file.name.toLowerCase().endsWith(".pdf") && result.pdf_extract_ok === false
              ? ` · PDF: ${result.pdf_extract_error ?? "extract failed"}`
              : file.name.toLowerCase().endsWith(".pdf") && result.pdf_text_chars
                ? ` · PDF ${result.pdf_text_chars} chars${
                    result.pdf_extract_method === "ocr"
                      ? ` (OCR${result.pdf_ocr_pages ? `, ${result.pdf_ocr_pages} pg` : ""})`
                      : ""
                  }`
                : "";
          setLastStatus(`Uploaded ${result.path ?? file.name}${pdfNote}${ingestNote}`);
          onUploaded?.(result);
        }
      } catch (e) {
        const msg = e instanceof Error ? e.message : "upload failed";
        setLastStatus(msg);
        onError?.(msg);
      } finally {
        setBusy(false);
        setDragOver(false);
      }
    },
    [apiBase, companyId, uploadDir, disabled, busy, indexAsSource, onUploaded, onError],
  );

  return (
    <div className="flex flex-col gap-2">
      <div
        className={cn(
          "rounded-lg border border-dashed px-3 py-3 transition-colors",
          dragOver ? "border-primary/60 bg-primary/5" : "border-admin-border bg-black/5",
          (disabled || busy) && "pointer-events-none opacity-60",
        )}
        onDragOver={(e) => {
          e.preventDefault();
          setDragOver(true);
        }}
        onDragLeave={() => setDragOver(false)}
        onDrop={(e) => {
          e.preventDefault();
          void runUpload(e.dataTransfer.files);
        }}
      >
        <input
          ref={inputRef}
          type="file"
          className="sr-only"
          accept={ACCEPT}
          multiple
          onChange={(e) => {
            if (e.target.files) void runUpload(e.target.files);
            e.target.value = "";
          }}
        />
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={disabled || busy}
            onClick={() => inputRef.current?.click()}
          >
            {busy ? (
              <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" aria-hidden />
            ) : (
              <FileUp className="mr-1 h-3.5 w-3.5" aria-hidden />
            )}
            Upload files
          </Button>
          <label className="flex cursor-pointer items-center gap-1.5 font-sans text-[11px] text-muted-foreground">
            <input
              type="checkbox"
              className="size-3.5 rounded border-admin-border"
              checked={indexAsSource}
              onChange={(e) => setIndexAsSource(e.target.checked)}
              disabled={disabled || busy}
            />
            Index as chat source
          </label>
        </div>
        <p className="mt-1.5 font-sans text-[10px] text-muted-foreground">
          Drop PDFs, markdown, text, CSV, or images into{" "}
          <span className="font-mono text-foreground/80">{uploadDir || "(workspace root)"}</span>.
          PDFs: Poppler for text PDFs; scanned pages use Tesseract OCR when installed (
          <span className="font-mono">brew install poppler tesseract</span>).
        </p>
      </div>
      {lastStatus ? (
        <p
          className={cn(
            "font-sans text-[11px]",
            lastStatus.startsWith("Uploaded") ? "text-muted-foreground" : "text-destructive",
          )}
        >
          {lastStatus}
        </p>
      ) : null}
    </div>
  );
}
