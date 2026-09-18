"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import {
  CheckCircle2,
  Database,
  FileSearch,
  File,
  FileCheck2,
  FileText,
  Folder,
  FolderOpen,
  GitBranch,
  Image as ImageIcon,
  ListChecks,
  Loader2,
  Paperclip,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Upload,
} from "lucide-react";
import { FileSystemBlock } from "@/app/components/blocks/file-system-block";
import type { FileSystemFileItem, FileSystemItem } from "@/app/components/ui/file-system";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { DocxViewerPreview } from "@/app/components/ui/docx-viewer";
import { FileUpload } from "@/app/components/ui/file-upload";
import { PDFViewer } from "@/app/components/ui/pdf-viewer";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { cn } from "@/app/lib/utils";

type WorkspaceEntry = {
  name: string;
  path: string;
  kind: "dir" | "file";
  size_bytes?: number | null;
  modified_at?: string | null;
};

type WorkspaceListResponse = {
  hsmii_home?: string;
  path?: string;
  entries?: WorkspaceEntry[];
  error?: string;
};

type WorkspaceFileResponse = {
  path?: string;
  encoding?: "utf-8" | "base64" | string;
  content?: string;
  content_base64?: string;
  mime_type?: string;
  byte_len?: number;
  error?: string;
};

type ParserSlot = {
  enabled?: boolean;
  available?: boolean;
  bin?: string;
};

type ParserStatus = {
  officemd?: ParserSlot;
  liteparse?: ParserSlot;
  pdf_backend?: string;
};

type ParseResult = {
  ok?: boolean;
  path?: string;
  engine?: string;
  extension?: string;
  char_count?: number;
  preview?: string;
  error?: string;
  parsers?: ParserStatus;
};

const documentPipelineStages = [
  {
    agent: "Classificator",
    signal: "Document family, risk, and routing",
    gate: "Low-confidence classes require human routing before extraction.",
  },
  {
    agent: "Splitter",
    signal: "Page, attachment, and table boundaries",
    gate: "Ambiguous boundaries block downstream field writes.",
  },
  {
    agent: "Parser",
    signal: "OCR/layout text with parser version",
    gate: "Parser failures keep the item in review-only mode.",
  },
  {
    agent: "Extraction",
    signal: "Fields, spans, and source citations",
    gate: "Every customer-visible field needs a source span.",
  },
  {
    agent: "Validator",
    signal: "Confidence, contradictions, and HITL verdict",
    gate: "Only reviewed fields can move to DB writes or customer output.",
  },
];

const provenanceSchemaChecks = [
  "company_os.document_evidence_provenance.v1",
  "source file path + byte length",
  "parser/OCR engine and parse result",
  "claim-to-source citation links",
  "field confidence and human verdict",
  "downstream write or output target",
];

const personaAssistantPatterns = [
  {
    source: "beads_rust",
    adaptation: "Local-first task ledger, JSONL/exportable trail, agent-readable ready work.",
    evidence: "task_ledger.jsonl + ready_work_snapshot.json",
  },
  {
    source: "beads_viewer",
    adaptation: "Dependency-aware triage, bottleneck insight, and next-work recommendation.",
    evidence: "dependency_graph.json + verified run timeline",
  },
  {
    source: "cass_memory_system",
    adaptation: "Episodic traces, working summaries, procedural rules, confidence decay, anti-patterns.",
    evidence: "persona_context.json + memory_promotion_evidence.json",
  },
  {
    source: "asupersync",
    adaptation: "Owned run regions, bounded cancellation cleanup, rollback evidence, replayable reports.",
    evidence: "region_run_report.json + cancellation_drain_report.json",
  },
];

const personaContextLayers = [
  {
    layer: "L1",
    title: "Always resident",
    detail: "Common task types, approval rules, formatting, evidence policy, and tool discipline stay compressed in the live prompt.",
  },
  {
    layer: "L2",
    title: "Curated on demand",
    detail: "Scoped memory, recipes, integration gotchas, and customer context are fetched only when the task needs them.",
  },
  {
    layer: "L3",
    title: "Raw substrate",
    detail: "Rare edge cases mine traces, workspace files, connector docs, and raw sessions through bounded skills.",
  },
];

const personaOrchestrationLayers = [
  {
    layer: "L1",
    title: "Mechanism Manager",
    role: "Global bead registry, system memory, swarm spawning, routing, and signals.",
    artifacts: "bead_registry_snapshot.json + swarm_routing_decision.json",
  },
  {
    layer: "L2",
    title: "Planners",
    role: "PRD -> RFC -> Epics -> Tasks -> AC & Edge Cases as an adaptive DAG.",
    artifacts: "dag_plan.json + ready_work_snapshot.json",
  },
  {
    layer: "L3",
    title: "Tool Builder / Tool User / Verifier",
    role: "Parallel bounded execution across dashboard, database, browser, and document surfaces.",
    artifacts: "worker_outcome_report.json + verifier_verdict.json",
  },
];

const flatTaskEnvelopeFlow = [
  "adapter -> TaskEnvelope",
  "equivalence resolver",
  "bead router",
  "Swarms only after routing",
];

const flatTaskEnvelopeFields = [
  "source",
  "sourceRef",
  "intent",
  "priority",
  "projectHint",
  "customerHint",
  "evidenceRefs",
  "dedupeKeys",
  "tags",
];

const flatTaskTypedEdges = ["blocks", "duplicates", "depends_on", "evidence_for", "follow_up_of"];
const flatTaskSavedViews = ["Customer evidence", "Ready work", "Needs human", "TRL proof"];
const flatTaskRoutingRules = ["project assignment", "customer assignment", "intent assignment"];

function parentPath(path: string): string {
  const clean = path.replace(/\/+$/, "");
  if (!clean || clean === ".") return "";
  const parts = clean.split("/").filter(Boolean);
  parts.pop();
  return parts.join("/");
}

function extensionFor(path: string): string {
  const name = path.split("/").pop() ?? path;
  const idx = name.lastIndexOf(".");
  return idx >= 0 ? name.slice(idx + 1).toLowerCase() : "";
}

function isDocumentLike(path: string): boolean {
  return /^(pdf|doc|docx|docm|xlsx|xls|xlsm|ppt|pptx|csv|tsv|odt|ods|odp|rtf|png|jpg|jpeg|webp|tif|tiff)$/i.test(extensionFor(path));
}

function isImageLike(mime?: string, path?: string): boolean {
  return Boolean(mime?.startsWith("image/") || /^(png|jpg|jpeg|gif|webp|svg)$/i.test(extensionFor(path ?? "")));
}

function isPdfLike(mime?: string, path?: string): boolean {
  return mime === "application/pdf" || extensionFor(path ?? "") === "pdf";
}

function isDocxLike(mime?: string, path?: string): boolean {
  return (
    mime === "application/vnd.openxmlformats-officedocument.wordprocessingml.document" ||
    extensionFor(path ?? "") === "docx"
  );
}

function isWorkbookLike(mime?: string, path?: string): boolean {
  const ext = extensionFor(path ?? "");
  return (
    mime === "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" ||
    mime === "application/vnd.ms-excel" ||
    ext === "xlsx" ||
    ext === "xls"
  );
}

function contentTypeFor(path: string): string | undefined {
  const ext = extensionFor(path);
  if (ext === "pdf") return "application/pdf";
  if (ext === "docx") return "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  if (ext === "xlsx") return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
  if (ext === "xls") return "application/vnd.ms-excel";
  if (ext === "csv") return "text/csv";
  if (ext === "txt" || ext === "md") return "text/plain";
  if (ext === "png") return "image/png";
  if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
  if (ext === "webp") return "image/webp";
  return undefined;
}

function toFileSystemItem(entry: WorkspaceEntry): FileSystemItem {
  if (entry.kind === "dir") {
    return {
      kind: "folder",
      path: entry.path.endsWith("/") ? entry.path : `${entry.path}/`,
      name: entry.name,
      hasChildren: true,
      updatedAt: entry.modified_at ?? undefined,
    };
  }

  return {
    kind: "file",
    path: entry.path,
    name: entry.name,
    contentType: contentTypeFor(entry.path),
    size: entry.size_bytes ?? undefined,
    updatedAt: entry.modified_at ?? undefined,
  };
}

function fromFileSystemItem(item: FileSystemItem): WorkspaceEntry {
  return {
    kind: item.kind === "folder" ? "dir" : "file",
    name: item.name ?? item.path.replace(/\/$/, "").split("/").pop() ?? item.path,
    path: item.kind === "folder" ? item.path.replace(/\/+$/, "") : item.path,
    size_bytes: item.kind === "file" ? item.size : null,
    modified_at: item.updatedAt,
  };
}

function formatBytes(value?: number | null): string {
  if (value == null) return "folder";
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  return `${(value / (1024 * 1024)).toFixed(1)} MB`;
}

function fileIcon(entry?: WorkspaceEntry | null, selectedPath?: string) {
  if (entry?.kind === "dir") return selectedPath === entry.path ? FolderOpen : Folder;
  const ext = extensionFor(entry?.path ?? selectedPath ?? "");
  if (["png", "jpg", "jpeg", "gif", "webp", "svg"].includes(ext)) return ImageIcon;
  if (["pdf", "docx", "xlsx", "pptx", "csv", "rtf"].includes(ext)) return FileText;
  return File;
}

async function readJson<T>(res: Response): Promise<T> {
  // SAFETY: this generic helper is the single workspace-file JSON boundary; callers provide the endpoint-owned response type after HTTP success.
  const body = (await res.json().catch(() => ({}))) as T;
  if (!res.ok) {
    // SAFETY: workspace-file failures use the shared optional string error envelope.
    const maybe = body as { error?: string };
    throw new Error(maybe.error || `${res.status} ${res.statusText}`);
  }
  return body;
}

function parserBadge(slot?: ParserSlot) {
  if (!slot?.enabled) return { label: "off", className: "border-zinc-700 text-zinc-400" };
  if (slot.available) return { label: "ready", className: "border-emerald-500/40 text-emerald-300" };
  return { label: "missing", className: "border-amber-500/50 text-amber-300" };
}

export function WorkspaceFilesPanel() {
  const { apiBase, companyId } = useWorkspace();
  const [currentPath, setCurrentPath] = useState("");
  const [selected, setSelected] = useState<WorkspaceEntry | null>(null);
  const [query, setQuery] = useState("");
  const [listData, setListData] = useState<WorkspaceListResponse | null>(null);
  const [fileData, setFileData] = useState<WorkspaceFileResponse | null>(null);
  const [parserStatus, setParserStatus] = useState<ParserStatus | null>(null);
  const [parseResult, setParseResult] = useState<ParseResult | null>(null);
  const [loadingList, setLoadingList] = useState(false);
  const [loadingFile, setLoadingFile] = useState(false);
  const [loadingParse, setLoadingParse] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [uploadedNames, setUploadedNames] = useState<string[]>([]);
  const [uploadStatus, setUploadStatus] = useState<string | null>(null);

  const selectedPath = selected?.path ?? "";
  const selectedIsFile = selected?.kind === "file";
  const selectedIsDoc = selectedIsFile && isDocumentLike(selectedPath);
  const uploadTargetDir = selected?.kind === "dir" ? selected.path : (selectedIsFile ? parentPath(selectedPath) : currentPath);
  const selectedRawUrl = useMemo(() => {
    if (!companyId || !selectedIsFile || !selectedPath) return null;
    const qs = new URLSearchParams({ path: selectedPath });
    return companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/file/raw?${qs.toString()}`);
  }, [apiBase, companyId, selectedIsFile, selectedPath]);
  const selectedFileName = selected?.name || selectedPath.split("/").pop() || selectedPath;

  const loadParserStatus = useCallback(async () => {
    if (!companyId) return;
    const res = await fetch(
      companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/document-parse`),
      { cache: "no-store" },
    );
    const status = await readJson<ParserStatus>(res);
    setParserStatus(status);
  }, [apiBase, companyId]);

  const loadList = useCallback(
    async (path: string) => {
      if (!companyId) return;
      setLoadingList(true);
      setError(null);
      try {
        const qs = new URLSearchParams();
        if (path) qs.set("path", path);
        const res = await fetch(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/list?${qs.toString()}`),
          { cache: "no-store" },
        );
        const data = await readJson<WorkspaceListResponse>(res);
        setListData(data);
        setCurrentPath(data.path ?? path);
      } catch (err) {
        setError(err instanceof Error ? err.message : "Could not load workspace files.");
        setListData(null);
      } finally {
        setLoadingList(false);
      }
    },
    [apiBase, companyId],
  );

  const loadFile = useCallback(
    async (entry: WorkspaceEntry) => {
      if (!companyId || entry.kind !== "file") return;
      setSelected(entry);
      setCurrentPath(parentPath(entry.path));
      setFileData(null);
      setParseResult(null);
      setLoadingFile(true);
      setError(null);
      try {
        const qs = new URLSearchParams({ path: entry.path });
        const res = await fetch(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/file?${qs.toString()}`),
          { cache: "no-store" },
        );
        setFileData(await readJson<WorkspaceFileResponse>(res));
      } catch (err) {
        setError(err instanceof Error ? err.message : "Could not open file.");
      } finally {
        setLoadingFile(false);
      }
    },
    [apiBase, companyId],
  );

  const getWorkspaceFileUrl = useCallback(
    (file: FileSystemFileItem) => {
      const qs = new URLSearchParams({ path: file.path });
      return companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/file/raw?${qs.toString()}`);
    },
    [apiBase, companyId],
  );

  const uploadWorkspaceFiles = useCallback(
    async (files: File[]) => {
      if (!companyId || files.length === 0) return;
      setUploading(true);
      setUploadStatus(null);
      setUploadedNames(files.map((file) => file.name));
      setError(null);
      const targetDir = uploadTargetDir.replace(/\/+$/, "");
      try {
        for (const file of files) {
          const qs = new URLSearchParams();
          if (targetDir) qs.set("dir", targetDir);
          qs.set("auto_index", "true");
          const form = new FormData();
          form.append("file", file, file.name);
          form.append("filename", file.name);
          const res = await fetch(
            companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/upload?${qs.toString()}`),
            { method: "POST", body: form },
          );
          await readJson<{ ok?: boolean; path?: string; error?: string }>(res);
        }
        setUploadStatus(`Uploaded ${files.length} file${files.length === 1 ? "" : "s"} to ${targetDir || "workspace root"}.`);
        await loadList(targetDir);
      } catch (err) {
        setUploadStatus(null);
        setError(err instanceof Error ? err.message : "Could not upload evidence files.");
      } finally {
        setUploading(false);
      }
    },
    [apiBase, companyId, loadList, uploadTargetDir],
  );

  const parseSelected = useCallback(async () => {
    if (!companyId || !selectedPath) return;
    setLoadingParse(true);
    setError(null);
    try {
      const qs = new URLSearchParams({ path: selectedPath });
      const res = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/document-parse?${qs.toString()}`),
        { method: "POST" },
      );
      setParseResult(await readJson<ParseResult>(res));
      await loadParserStatus();
    } catch (err) {
      setParseResult({ ok: false, error: err instanceof Error ? err.message : "Could not parse document." });
    } finally {
      setLoadingParse(false);
    }
  }, [apiBase, companyId, loadParserStatus, selectedPath]);

  useEffect(() => {
    void loadList("");
    void loadParserStatus();
  }, [loadList, loadParserStatus]);

  const entries = useMemo(() => {
    return listData?.entries ?? [];
  }, [listData?.entries]);

  const workspaceItems = useMemo(() => entries.map(toFileSystemItem), [entries]);

  const loadFileSystemChildren = useCallback(
    async ({ path }: { path: string; cursor: string | null }) => {
      if (!companyId) return { items: [] };
      const cleanPath = path.replace(/\/+$/, "");
      const qs = new URLSearchParams();
      if (cleanPath) qs.set("path", cleanPath);
      const res = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/workspace/list?${qs.toString()}`),
        { cache: "no-store" },
      );
      const data = await readJson<WorkspaceListResponse>(res);
      return { items: (data.entries ?? []).map(toFileSystemItem) };
    },
    [apiBase, companyId],
  );

  const handleFileSystemSelection = useCallback(
    (item: FileSystemItem | null) => {
      if (!item) return;
      const entry = fromFileSystemItem(item);
      if (entry.kind === "dir") {
        setSelected(entry);
        setCurrentPath(entry.path);
        setFileData(null);
        setParseResult(null);
        return;
      }
      void loadFile(entry);
    },
    [loadFile],
  );

  const validationItems = [
    {
      label: "Readable source selected",
      met: Boolean(selectedIsFile),
      detail: selectedIsFile ? selectedPath : "Select a workspace file.",
    },
    {
      label: "Document parser available",
      met: !selectedIsDoc || Boolean(parseResult?.ok),
      detail: selectedIsDoc ? "Run extraction before using this as evidence." : "Plain files can be reviewed directly.",
    },
    {
      label: "Human review required before write",
      met: true,
      detail: "Production writes stay behind approval and rollback policy.",
    },
  ];

  const extractedFields = [
    {
      field: "document_type",
      value: selectedIsFile ? extensionFor(selectedPath).toUpperCase() || "UNKNOWN" : "-",
      confidence: selectedIsDoc && parseResult?.ok ? "needs calibration" : "pending",
      citation: selectedIsDoc && parseResult?.ok ? "extracted preview" : "no source span yet",
    },
    {
      field: "source_path",
      value: selectedPath || "-",
      confidence: selectedIsFile ? "observed" : "pending",
      citation: selectedIsFile ? "workspace list/file API" : "select a file",
    },
    {
      field: "parse_summary",
      value: parseResult?.ok ? `${parseResult.char_count ?? 0} chars via ${parseResult.engine ?? "parser"}` : "-",
      confidence: parseResult?.ok ? "review required" : "pending",
      citation: parseResult?.ok ? "document-parse API" : "run extraction",
    },
  ];

  const PreviewIcon = fileIcon(selected, selectedPath);
  const officemd = parserBadge(parserStatus?.officemd);
  const liteparse = parserBadge(parserStatus?.liteparse);

  return (
    <div className="space-y-5">
      <div className="border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Evidence workbench</p>
        <div className="flex flex-col gap-3 lg:flex-row lg:items-end lg:justify-between">
          <div>
            <h1 className="pc-page-title text-balance">Workspace files</h1>
            <p className="pc-page-desc max-w-3xl text-pretty">
              Inspect files, parse documents, and prepare evidence before an agent uses data in a task, customer request, or production write.
            </p>
          </div>
          <div className="flex flex-wrap gap-2">
            <Badge variant="outline" className={officemd.className}>OfficeMD {officemd.label}</Badge>
            <Badge variant="outline" className={liteparse.className}>LiteParse {liteparse.label}</Badge>
            <Badge variant="outline">PDF {parserStatus?.pdf_backend ?? "auto"}</Badge>
          </div>
        </div>
      </div>

      {error ? (
        <div className="border border-rose-500/40 bg-rose-500/10 px-4 py-3 text-sm text-rose-200" role="alert">
          {error}
        </div>
      ) : null}

      {/*
        `xl:grid-cols-[320px_minmax(0,1fr)_360px]` demands 680px of unshrinkable
        track the moment the VIEWPORT passes 1280px. Inside the console chrome
        this panel is ~789px, so the middle column collapsed and its children
        overflowed by up to 251px in a 294px box. auto-fit sizes against the
        container, so the column count follows the room that exists.

        420px, not 300px: the file table below carries 388px of fixed metadata
        columns, so a 385px pane still clipped it by 35px. At 420px the panes
        stack inside the console chrome (~789px) and split into two or three
        once the agent rail is collapsed — measured 0 clipped elements either way.
      */}
      <div className="grid min-h-[680px] gap-4 [grid-template-columns:repeat(auto-fit,minmax(420px,1fr))]">
        <section className="min-w-0 overflow-hidden border border-admin-border bg-card">
          <div className="border-b border-admin-border p-3">
            <div className="flex items-center justify-between gap-2">
              {/*
                `min-w-0` is load-bearing. A flex item defaults to
                `min-width: auto`, so this div refused to shrink below the full
                width of the home path — 497px inside a 361px row — and the
                `truncate` below never engaged, because there was nothing to
                truncate into. Measured: 184px of overflow on a real path.
              */}
              <div className="min-w-0">
                <p className="text-xs font-medium uppercase text-muted-foreground">File system</p>
                <p className="truncate text-sm text-foreground">{listData?.hsmii_home ?? "workspace root"}</p>
              </div>
              <Button variant="ghost" size="icon" aria-label="Refresh file list" onClick={() => void loadList(currentPath)}>
                <RefreshCw className="size-4" />
              </Button>
            </div>
          </div>
          {loadingList ? (
            <div className="space-y-2 p-4">
              {Array.from({ length: 12 }).map((_, index) => (
                <Skeleton key={index} className="h-9 w-full" />
              ))}
            </div>
          ) : (
            <FileSystemBlock
              items={workspaceItems}
              title={currentPath || "Workspace"}
              defaultView="icons"
              searchValue={query}
              onSearchValueChange={setQuery}
              className="h-[604px] rounded-none border-0"
              getFileUrl={getWorkspaceFileUrl}
              loadChildren={loadFileSystemChildren}
              onSelectionChange={handleFileSystemSelection}
              renderFilePreview={(file) => {
                const Icon = fileIcon(undefined, file.path);
                return (
                  <div className="flex size-full flex-col items-center justify-center gap-2 bg-background text-muted-foreground">
                    <Icon className="size-7" />
                    <span className="max-w-full truncate px-2 text-[10px] uppercase">{extensionFor(file.path) || "file"}</span>
                  </div>
                );
              }}
            />
          )}
        </section>

        <section className="min-w-0 border border-admin-border bg-card">
          <div className="flex items-center justify-between gap-3 border-b border-admin-border p-4">
            <div className="min-w-0">
              <p className="text-xs font-medium uppercase text-muted-foreground">Preview</p>
              <h2 className="truncate text-base font-semibold">{selectedPath || "Select a file"}</h2>
            </div>
            {selectedIsDoc ? (
              <Button className="gap-2" variant="outline" onClick={() => void parseSelected()} disabled={loadingParse}>
                {loadingParse ? <Loader2 className="size-4 animate-spin" /> : <FileCheck2 className="size-4" />}
                Extract text
              </Button>
            ) : null}
          </div>

          <Tabs defaultValue="preview" className="p-4">
            <TabsList>
              <TabsTrigger value="preview">Preview</TabsTrigger>
              <TabsTrigger value="extraction">Extraction</TabsTrigger>
              <TabsTrigger value="validation">Validation</TabsTrigger>
            </TabsList>
            <TabsContent value="preview" className="mt-4">
              {loadingFile ? (
                <div className="space-y-3">
                  <Skeleton className="h-8 w-1/2" />
                  <Skeleton className="h-80 w-full" />
                </div>
              ) : !selected ? (
                <div className="flex min-h-[480px] flex-col items-center justify-center border border-dashed border-admin-border p-8 text-center">
                  <FolderOpen className="mb-3 size-10 text-muted-foreground" />
                  <p className="text-sm font-medium">Choose a workspace file.</p>
                  <p className="mt-1 max-w-md text-sm text-muted-foreground text-pretty">
                    Documents, images, and generated artifacts can be reviewed here before becoming evidence.
                  </p>
                </div>
              ) : selected.kind === "dir" ? (
                <div className="flex min-h-[480px] flex-col items-center justify-center border border-dashed border-admin-border p-8 text-center">
                  <Folder className="mb-3 size-10 text-primary" />
                  <p className="text-sm font-medium">{selected.path}</p>
                  <p className="mt-1 text-sm text-muted-foreground">Folder selected. Open a file to review content.</p>
                </div>
              ) : selectedRawUrl && isPdfLike(fileData?.mime_type, selectedPath) ? (
                <div className="h-[560px] min-h-[560px] overflow-hidden border border-admin-border bg-background">
                  <PDFViewer
                    key={selectedPath}
                    file={selectedRawUrl}
                    className="h-full"
                    downloadFileName={selectedFileName}
                    showUpload={false}
                  />
                </div>
              ) : selectedRawUrl && isDocxLike(fileData?.mime_type, selectedPath) ? (
                <div className="h-[560px] min-h-[560px] overflow-hidden border border-admin-border bg-background">
                  <DocxViewerPreview
                    key={selectedPath}
                    src={selectedRawUrl}
                    fileName={selectedFileName}
                    className="h-full"
                    showUpload={false}
                  />
                </div>
              ) : selectedRawUrl && isWorkbookLike(fileData?.mime_type, selectedPath) ? (
                <div className="flex min-h-[480px] flex-col items-center justify-center border border-admin-border bg-background p-8 text-center">
                  <FileText className="mb-3 size-10 text-primary" />
                  <p className="text-sm font-medium">{selectedFileName}</p>
                  <p className="mt-1 max-w-md text-sm text-muted-foreground text-pretty">
                    Workbook selected. The raw file is available inside Company OS for download and evidence extraction; the XLSX viewer is kept off this route until its WASM package is bundle-safe in dev.
                  </p>
                  <div className="mt-4 flex flex-wrap justify-center gap-2">
                    <Button asChild variant="outline">
                      <a href={selectedRawUrl} target="_blank" rel="noreferrer">
                        Open raw file
                      </a>
                    </Button>
                    <Button className="gap-2" variant="outline" onClick={() => void parseSelected()} disabled={loadingParse}>
                      {loadingParse ? <Loader2 className="size-4 animate-spin" /> : <Sparkles className="size-4" />}
                      Extract text
                    </Button>
                  </div>
                </div>
              ) : fileData?.encoding === "utf-8" ? (
                <pre className="max-h-[520px] overflow-auto border border-admin-border bg-background p-4 text-xs leading-relaxed text-muted-foreground" style={{ fontFamily: "var(--hsm-font-source)" }}>
                  {fileData.content}
                </pre>
              ) : selectedRawUrl && isImageLike(fileData?.mime_type, selectedPath) ? (
                <div className="flex min-h-[480px] items-center justify-center border border-admin-border bg-background p-4">
                  {/* eslint-disable-next-line @next/next/no-img-element */}
                  <img
                    src={selectedRawUrl}
                    alt={selectedPath}
                    className="max-h-[520px] max-w-full object-contain"
                  />
                </div>
              ) : (
                <div className="flex min-h-[480px] flex-col items-center justify-center border border-admin-border bg-background p-8 text-center">
                  <PreviewIcon className="mb-3 size-10 text-muted-foreground" />
                  <p className="text-sm font-medium">{fileData?.mime_type ?? "Binary file"}</p>
                  <p className="mt-1 text-sm text-muted-foreground">{formatBytes(fileData?.byte_len ?? selected.size_bytes)}</p>
                  {selectedIsDoc ? (
                    <Button className="mt-4 gap-2" variant="outline" onClick={() => void parseSelected()} disabled={loadingParse}>
                      {loadingParse ? <Loader2 className="size-4 animate-spin" /> : <Sparkles className="size-4" />}
                      Extract text
                    </Button>
                  ) : null}
                </div>
              )}
            </TabsContent>
            <TabsContent value="extraction" className="mt-4">
              <div className="grid gap-3 md:grid-cols-3">
                <div className="border border-admin-border p-3">
                  <p className="text-xs uppercase text-muted-foreground">Engine</p>
                  <p className="mt-1 text-sm font-medium">{parseResult?.engine ?? "not parsed"}</p>
                </div>
                <div className="border border-admin-border p-3">
                  <p className="text-xs uppercase text-muted-foreground">Characters</p>
                  <p className="mt-1 text-sm font-medium tabular-nums">{parseResult?.char_count ?? 0}</p>
                </div>
                <div className="border border-admin-border p-3">
                  <p className="text-xs uppercase text-muted-foreground">OCR / layout</p>
                  <p className="mt-1 text-sm font-medium">{parseResult?.ok ? "review required" : "pending"}</p>
                </div>
              </div>
              <div className="mt-4 border border-admin-border bg-background">
                <div className="border-b border-admin-border px-3 py-2 text-xs font-medium uppercase text-muted-foreground">
                  Extracted preview
                </div>
                <pre className="max-h-[420px] overflow-auto p-4 font-mono text-xs leading-relaxed text-muted-foreground">
                  {parseResult?.preview ?? parseResult?.error ?? "Run extraction on a document or image to inspect text before using it as evidence."}
                </pre>
              </div>
              <div className="mt-4 grid gap-3 lg:grid-cols-2">
                <div className="border border-admin-border bg-background p-3">
                  <div className="flex items-center gap-2">
                    <FileSearch className="size-4 text-primary" />
                    <p className="text-xs font-medium uppercase text-muted-foreground">Claim provenance</p>
                  </div>
                  <div className="mt-3 space-y-2 text-sm">
                    {provenanceSchemaChecks.map((check) => (
                      <div key={check} className="flex items-start gap-2">
                        <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-300" />
                        <span className="text-muted-foreground">{check}</span>
                      </div>
                    ))}
                  </div>
                </div>
                <div className="border border-admin-border bg-background p-3">
                  <p className="text-xs font-medium uppercase text-muted-foreground">Research basis</p>
                  <div className="mt-3 space-y-2 text-sm text-muted-foreground">
                    <p>MADP 2026: classify, split, parse, extract, then validate with selective HITL.</p>
                    <p>Agent provenance 2026: keep evidence chains, confidence scores, and final verdict support queryable.</p>
                  </div>
                </div>
              </div>
            </TabsContent>
            <TabsContent value="validation" className="mt-4">
              <div className="space-y-3">
                {validationItems.map((item) => (
                  <div key={item.label} className="flex items-start gap-3 border border-admin-border p-3">
                    <CheckCircle2 className={cn("mt-0.5 size-4", item.met ? "text-emerald-300" : "text-zinc-500")} />
                    <div>
                      <p className="text-sm font-medium">{item.label}</p>
                      <p className="mt-1 text-sm text-muted-foreground text-pretty">{item.detail}</p>
                    </div>
                  </div>
                ))}
              </div>
              <div className="mt-4 border border-admin-border">
                <div className="grid grid-cols-[1fr_1fr_140px_1fr] gap-3 border-b border-admin-border bg-background px-3 py-2 text-xs font-medium uppercase text-muted-foreground">
                  <span>Field</span>
                  <span>Value</span>
                  <span>Confidence</span>
                  <span>Citation</span>
                </div>
                <div className="divide-y divide-admin-border">
                  {extractedFields.map((field) => (
                    <div key={field.field} className="grid grid-cols-[1fr_1fr_140px_1fr] gap-3 px-3 py-3 text-sm">
                      <span className="font-mono text-xs text-muted-foreground">{field.field}</span>
                      <span className="truncate">{field.value}</span>
                      <Badge variant="outline" className="w-fit">{field.confidence}</Badge>
                      <span className="truncate text-muted-foreground">{field.citation}</span>
                    </div>
                  ))}
                </div>
              </div>
            </TabsContent>
          </Tabs>
        </section>

        <aside className="min-w-0">
          <Tabs defaultValue="evidence" className="border border-admin-border bg-card">
            <div className="border-b border-admin-border p-4">
              <p className="text-xs font-medium uppercase text-muted-foreground">Inspector</p>
              <div className="mt-2 grid grid-cols-4 gap-1">
                <TabsList className="col-span-4 grid grid-cols-4">
                  <TabsTrigger value="evidence">Evidence</TabsTrigger>
                  <TabsTrigger value="pipeline">Pipeline</TabsTrigger>
                  <TabsTrigger value="pack">Pack</TabsTrigger>
                  <TabsTrigger value="assistant">Assistant</TabsTrigger>
                </TabsList>
              </div>
            </div>

            <TabsContent value="evidence" className="m-0 space-y-4 p-4">
              <div className="space-y-3 text-sm">
                <div className="flex items-center justify-between gap-3">
                  <span className="text-muted-foreground">Selected file</span>
                  <span className="max-w-[190px] truncate text-right font-medium">{selectedPath || "none"}</span>
                </div>
                <div className="flex items-center justify-between gap-3">
                  <span className="text-muted-foreground">Parse status</span>
                  <Badge variant={parseResult?.ok ? "default" : "outline"}>{parseResult?.ok ? "extracted" : "pending"}</Badge>
                </div>
                <div className="flex items-center justify-between gap-3">
                  <span className="text-muted-foreground">Write safety</span>
                  <Badge variant="outline">review only</Badge>
                </div>
                <div className="flex items-center justify-between gap-3">
                  <span className="text-muted-foreground">Upload target</span>
                  <span className="max-w-[190px] truncate text-right font-medium">{uploadTargetDir || "workspace root"}</span>
                </div>
              </div>

              <div className="space-y-2">
                <Button className="w-full justify-start gap-2" variant="outline" disabled>
                  <Paperclip className="size-4" />
                  Attach after evidence-pack backend
                </Button>
                <Button className="w-full justify-start gap-2" variant="outline" disabled>
                  <Database className="size-4" />
                  Memory ingest through upload only
                </Button>
                <Button className="w-full justify-start gap-2" variant="outline" disabled>
                  <ShieldCheck className="size-4" />
                  Human verdict persistence pending
                </Button>
              </div>

              <div className="border border-admin-border bg-background p-3">
                <div className="mb-3 flex items-center justify-between gap-3">
                  <p className="text-xs font-medium uppercase text-muted-foreground">Upload evidence</p>
                  {uploading ? <Loader2 className="size-4 animate-spin text-muted-foreground" /> : <Upload className="size-4 text-muted-foreground" />}
                </div>
                <FileUpload
                  accept=".pdf,.doc,.docx,.xlsx,.xls,.csv,.txt,.md,.png,.jpg,.jpeg,.webp"
                  title="Upload files"
                  description={`Saved to ${uploadTargetDir || "workspace root"} and queued for indexing when supported.`}
                  showBorderBeam={false}
                  onFilesAccepted={(files) => void uploadWorkspaceFiles(files)}
                />
                {uploadStatus ? <p className="mt-3 text-xs text-emerald-300">{uploadStatus}</p> : null}
                {uploadedNames.length ? (
                  <p className="mt-2 truncate text-xs text-muted-foreground">
                    Latest: {uploadedNames.join(", ")}
                  </p>
                ) : null}
              </div>
            </TabsContent>

            <TabsContent value="pipeline" className="m-0 space-y-3 p-4">
              {documentPipelineStages.map((stage, index) => (
                <div key={stage.agent} className="border border-admin-border bg-background p-3">
                  <div className="flex items-center justify-between gap-2">
                    <p className="text-sm font-medium">{stage.agent}</p>
                    <Badge variant="outline" className="font-mono">{String(index + 1).padStart(2, "0")}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">{stage.signal}</p>
                  <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">{stage.gate}</p>
                </div>
              ))}
            </TabsContent>

            <TabsContent value="pack" className="m-0 p-4">
              <p className="text-xs font-medium uppercase text-muted-foreground">Customer evidence pack</p>
              <p className="mt-2 text-sm text-muted-foreground text-pretty">
                Collect screenshots, PDFs, portal exports, and parsed documents for customer requests or RAII/TRL proof folders.
              </p>
              <div className="mt-3 border border-admin-border bg-background p-3 font-mono text-xs text-muted-foreground">
                docs/pitch/evidence/
                <br />
                customer_context.md
                <br />
                trace.jsonl
                <br />
                screenshots/
              </div>
            </TabsContent>

            <TabsContent value="assistant" className="m-0 space-y-3 p-4">
              <div>
                <p className="text-xs font-medium uppercase text-muted-foreground">Persona assistant operating contract</p>
                <p className="mt-2 text-sm text-muted-foreground text-pretty">
                  Adapted from beads_rust, beads_viewer, cass_memory_system, and asupersync for Company OS agents.
                </p>
              </div>
              <div className="border border-admin-border bg-background p-3">
                <div className="flex items-center gap-2">
                  <ListChecks className="size-4 text-primary" />
                  <p className="text-xs font-medium uppercase text-muted-foreground">Layered context cache</p>
                </div>
                <div className="mt-3 space-y-2">
                  {personaContextLayers.map((layer) => (
                    <div key={layer.layer} className="grid grid-cols-[38px_minmax(0,1fr)] gap-2 text-xs">
                      <Badge variant="outline" className="justify-center font-mono">{layer.layer}</Badge>
                      <div>
                        <p className="font-medium text-foreground">{layer.title}</p>
                        <p className="mt-1 text-muted-foreground text-pretty">{layer.detail}</p>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
              <div className="border border-admin-border bg-background p-3">
                <div className="flex items-center gap-2">
                  <GitBranch className="size-4 text-primary" />
                  <p className="text-xs font-medium uppercase text-muted-foreground">Three-layer orchestrator</p>
                </div>
                <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">
                  L1 define/direct {"->"} L2 plan/adapt {"->"} L3 execute/report, then verified feedback updates the DAG and system memory.
                </p>
                <div className="mt-3 space-y-2">
                  {personaOrchestrationLayers.map((layer) => (
                    <div key={layer.layer} className="border border-admin-border/70 bg-card p-2">
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-2">
                          <Badge variant="outline" className="font-mono">{layer.layer}</Badge>
                          <p className="truncate text-sm font-medium">{layer.title}</p>
                        </div>
                      </div>
                      <p className="mt-2 text-xs text-muted-foreground text-pretty">{layer.role}</p>
                      <div className="mt-2 flex items-start gap-2 text-xs text-muted-foreground">
                        <FileCheck2 className="mt-0.5 size-3.5 shrink-0" />
                        <span>{layer.artifacts}</span>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
              <div className="border border-admin-border bg-background p-3">
                <div className="flex items-center gap-2">
                  <Database className="size-4 text-primary" />
                  <p className="text-xs font-medium uppercase text-muted-foreground">Flat task envelope intake</p>
                </div>
                <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">
                  Email, DM, ticket, browser, file, API event, and manual adapters normalize into company_os.task_envelope.v1 before equivalence, routing, or planning. Required spine: source, intent, priority, project hint.
                </p>
                <div className="mt-3 flex flex-wrap gap-1.5">
                  {flatTaskEnvelopeFields.map((field) => (
                    <Badge key={field} variant="outline" className="font-mono text-[10px]">{field}</Badge>
                  ))}
                </div>
                <div className="mt-3 space-y-2">
                  {flatTaskEnvelopeFlow.map((step, index) => (
                    <div key={step} className="flex items-start gap-2 text-xs text-muted-foreground">
                      <Badge variant="outline" className="mt-0.5 min-w-7 justify-center font-mono">{index + 1}</Badge>
                      <span>{step}</span>
                    </div>
                  ))}
                </div>
                <p className="mt-3 text-xs leading-relaxed text-muted-foreground text-pretty">
                  Beads stay flat; projects, epics, subtasks, and workstreams are tag/typed-edge views. Graph equivalence handles duplicates before any swarm is spawned. One ledger, one graph, many views.
                </p>
                <div className="mt-3 space-y-2">
                  <div>
                    <p className="text-[10px] font-medium uppercase text-muted-foreground">typed edges</p>
                    <div className="mt-1.5 flex flex-wrap gap-1.5">
                      {flatTaskTypedEdges.map((edge) => (
                        <Badge key={edge} variant="secondary" className="font-mono text-[10px]">{edge}</Badge>
                      ))}
                    </div>
                  </div>
                  <div>
                    <p className="text-[10px] font-medium uppercase text-muted-foreground">saved views</p>
                    <div className="mt-1.5 flex flex-wrap gap-1.5">
                      {flatTaskSavedViews.map((view) => (
                        <Badge key={view} variant="outline" className="text-[10px]">{view}</Badge>
                      ))}
                    </div>
                  </div>
                  <div>
                    <p className="text-[10px] font-medium uppercase text-muted-foreground">routing rules</p>
                    <div className="mt-1.5 flex flex-wrap gap-1.5">
                      {flatTaskRoutingRules.map((rule) => (
                        <Badge key={rule} variant="outline" className="text-[10px]">{rule}</Badge>
                      ))}
                    </div>
                  </div>
                </div>
              </div>
              <div className="border border-admin-border bg-background p-3">
                <p className="text-xs font-medium uppercase text-muted-foreground">Execution surface</p>
                <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">
                  Prefer one powerful execute/dispatch plan over many ambient tools: owned background regions, first-class wait/cancel, dry-run lab mode, two-phase effects, and structured diff/review feedback.
                </p>
              </div>
              {personaAssistantPatterns.map((pattern) => (
                <div key={pattern.source} className="border border-admin-border bg-background p-3">
                  <div className="flex items-center justify-between gap-2">
                    <p className="text-sm font-medium">{pattern.source}</p>
                    <Badge variant="outline">adapted</Badge>
                  </div>
                  <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">{pattern.adaptation}</p>
                  <div className="mt-3 flex items-start gap-2 text-xs text-muted-foreground">
                    <GitBranch className="mt-0.5 size-3.5 shrink-0" />
                    <span>{pattern.evidence}</span>
                  </div>
                </div>
              ))}
              <div className="border border-admin-border bg-background p-3">
                <div className="flex items-center gap-2">
                  <ListChecks className="size-4 text-primary" />
                  <p className="text-xs font-medium uppercase text-muted-foreground">Blocked without evidence</p>
                </div>
                <p className="mt-2 text-xs leading-relaxed text-muted-foreground text-pretty">
                  Durable memory, highest-leverage triage, lossless cancellation, and autonomous customer writes remain claims until the listed artifacts are attached to a run.
                </p>
              </div>
            </TabsContent>
          </Tabs>
        </aside>
      </div>
    </div>
  );
}
