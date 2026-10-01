"use client";

import { useState } from "react";
import type { Dispatch, SetStateAction } from "react";

import { Pencil, Save, X } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { TabsContent } from "@/app/components/ui/tabs";
import type { HsmMemoryArtifact, HsmMemoryInspect, HsmMemoryMatch } from "@/app/lib/hsm-api-types";
import type { JsonObject } from "@/app/lib/json-value";

type MemoryRetrievalResponse = { matches?: HsmMemoryMatch[]; meta?: JsonObject; error?: string };
type MemoryMetricsResponse = {
  artifact_status_counts?: Array<{ status: string; count: number }>;
  chunk_embeddings_ready?: number;
  error?: string;
};
type IngestRequest = { endpoint: "web" | "file" | "image" | "audio"; body: JsonObject };
type MemoryUpdateVariables = { memoryId: string; title?: string; body?: string };
type MemoryUpdateResult = { candidate_id?: string; evidence_state?: string };
type MutationControl<TArg> = {
  isPending: boolean;
  isError: boolean;
  error: Error | null;
  mutate: (argument: TArg) => void;
};
type MemoryUpdateControl = {
  isPending: boolean;
  isError: boolean;
  error: Error | null;
  data?: MemoryUpdateResult;
  variables?: MemoryUpdateVariables;
  mutate: (
    argument: MemoryUpdateVariables,
    options?: { onSuccess?: (result: MemoryUpdateResult) => void },
  ) => void;
  reset: () => void;
};

type IntelligenceMemoryTabProps = {
  memoryMetrics: { data?: MemoryMetricsResponse };
  webIngestUrl: string;
  setWebIngestUrl: Dispatch<SetStateAction<string>>;
  fileIngestPath: string;
  setFileIngestPath: Dispatch<SetStateAction<string>>;
  imageIngestText: string;
  setImageIngestText: Dispatch<SetStateAction<string>>;
  audioIngestText: string;
  setAudioIngestText: Dispatch<SetStateAction<string>>;
  ingestMemory: MutationControl<IngestRequest>;
  updateMemory: MemoryUpdateControl;
  artifacts: HsmMemoryArtifact[];
  artifactsLoading: boolean;
  retryArtifact: MutationControl<string>;
  retrievalDraft: string;
  setRetrievalDraft: Dispatch<SetStateAction<string>>;
  setRetrievalApplied: Dispatch<SetStateAction<string>>;
  memoryEntityType: string;
  setMemoryEntityType: Dispatch<SetStateAction<string>>;
  memoryEntityId: string;
  setMemoryEntityId: Dispatch<SetStateAction<string>>;
  memoryLatestOnly: boolean;
  setMemoryLatestOnly: Dispatch<SetStateAction<boolean>>;
  retrievalDebug: { isLoading: boolean; error: Error | null; data?: MemoryRetrievalResponse };
  selectedMemoryId: string | null;
  setSelectedMemoryId: Dispatch<SetStateAction<string | null>>;
  memoryInspect?: HsmMemoryInspect;
};

export function IntelligenceMemoryTab({
  memoryMetrics,
  webIngestUrl,
  setWebIngestUrl,
  fileIngestPath,
  setFileIngestPath,
  imageIngestText,
  setImageIngestText,
  audioIngestText,
  setAudioIngestText,
  ingestMemory,
  updateMemory,
  artifacts,
  artifactsLoading,
  retryArtifact,
  retrievalDraft,
  setRetrievalDraft,
  setRetrievalApplied,
  memoryEntityType,
  setMemoryEntityType,
  memoryEntityId,
  setMemoryEntityId,
  memoryLatestOnly,
  setMemoryLatestOnly,
  retrievalDebug,
  selectedMemoryId,
  setSelectedMemoryId,
  memoryInspect,
}: IntelligenceMemoryTabProps) {
  const [editingMemoryId, setEditingMemoryId] = useState<string | null>(null);
  const [titleDraft, setTitleDraft] = useState("");
  const [bodyDraft, setBodyDraft] = useState("");
  const currentMemory = memoryInspect?.memory;
  const editingCurrentMemory = Boolean(currentMemory && editingMemoryId === currentMemory.id);
  const updateMatchesCurrentMemory = Boolean(
    currentMemory && updateMemory.variables?.memoryId === currentMemory.id,
  );
  const trimmedTitle = titleDraft.trim();
  const trimmedBody = bodyDraft.trim();
  const editIsValid = trimmedTitle.length > 0 && trimmedBody.length > 0;
  const editIsDirty = Boolean(
    currentMemory && (trimmedTitle !== currentMemory.title || trimmedBody !== currentMemory.body),
  );

  return (
        <TabsContent value="memory" className="space-y-4 pt-2">
          <div className="grid gap-4 xl:grid-cols-[1.2fr_0.8fr]">
            <Card className="pc-panel border-admin-border">
              <CardHeader className="pb-2">
                <CardTitle className="text-base">Add to memory</CardTitle>
                <CardDescription>
                  Import web pages, files, images, and audio into your company's shared memory.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-4 pt-0">
                <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                  {(memoryMetrics.data?.artifact_status_counts ?? []).slice(0, 4).map((row) => (
                    <div key={row.status} className="rounded border border-admin-border px-3 py-2">
                      <p className="font-mono text-lg">{row.count}</p>
                      <p className="text-[11px] text-muted-foreground">{row.status.replace(/_/g, " ")}</p>
                    </div>
                  ))}
                </div>
                <div className="grid gap-3 lg:grid-cols-2">
                  <div className="space-y-2 rounded border border-admin-border p-3">
                    <p className="text-[11px] font-medium text-foreground/90">Ingest web page</p>
                    <Input
                      className="h-8 border-admin-border bg-black/20 text-xs"
                      placeholder="https://example.com/notes"
                      value={webIngestUrl}
                      onChange={(e) => setWebIngestUrl(e.target.value)}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={ingestMemory.isPending || !webIngestUrl.trim()}
                      onClick={() =>
                        ingestMemory.mutate({
                          endpoint: "web",
                          body: { url: webIngestUrl.trim(), scope: "shared" },
                        })
                      }
                    >
                      {ingestMemory.isPending ? "Queueing…" : "Queue web ingest"}
                    </Button>
                  </div>
                  <div className="space-y-2 rounded border border-admin-border p-3">
                    <p className="text-[11px] font-medium text-foreground/90">Ingest file</p>
                    <Input
                      className="h-8 border-admin-border bg-black/20 font-mono text-xs"
                      placeholder="docs/strategy.md or /abs/path/report.pdf"
                      value={fileIngestPath}
                      onChange={(e) => setFileIngestPath(e.target.value)}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={ingestMemory.isPending || !fileIngestPath.trim()}
                      onClick={() =>
                        ingestMemory.mutate({
                          endpoint: "file",
                          body: { path: fileIngestPath.trim(), scope: "shared" },
                        })
                      }
                    >
                      {ingestMemory.isPending ? "Queueing…" : "Queue file ingest"}
                    </Button>
                  </div>
                  <div className="space-y-2 rounded border border-admin-border p-3">
                    <p className="text-[11px] font-medium text-foreground/90">Ingest image OCR/caption</p>
                    <textarea
                      className="min-h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 text-xs text-foreground placeholder:text-muted-foreground"
                      placeholder="Paste OCR or caption text for an image artifact"
                      value={imageIngestText}
                      onChange={(e) => setImageIngestText(e.target.value)}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={ingestMemory.isPending || !imageIngestText.trim()}
                      onClick={() =>
                        ingestMemory.mutate({
                          endpoint: "image",
                          body: { extracted_text: imageIngestText.trim(), scope: "shared" },
                        })
                      }
                    >
                      {ingestMemory.isPending ? "Queueing…" : "Queue image ingest"}
                    </Button>
                  </div>
                  <div className="space-y-2 rounded border border-admin-border p-3">
                    <p className="text-[11px] font-medium text-foreground/90">Ingest audio transcript</p>
                    <textarea
                      className="min-h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 text-xs text-foreground placeholder:text-muted-foreground"
                      placeholder="Paste transcript text for an audio artifact"
                      value={audioIngestText}
                      onChange={(e) => setAudioIngestText(e.target.value)}
                    />
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={ingestMemory.isPending || !audioIngestText.trim()}
                      onClick={() =>
                        ingestMemory.mutate({
                          endpoint: "audio",
                          body: { extracted_text: audioIngestText.trim(), scope: "shared" },
                        })
                      }
                    >
                      {ingestMemory.isPending ? "Queueing…" : "Queue audio ingest"}
                    </Button>
                  </div>
                </div>
                {ingestMemory.isError ? (
                  <p className="text-[11px] text-destructive">
                    {ingestMemory.error instanceof Error ? ingestMemory.error.message : "Ingest failed"}
                  </p>
                ) : null}
              </CardContent>
            </Card>

            <Card className="pc-panel border-admin-border">
              <CardHeader className="pb-2">
                <CardTitle className="text-base">Import queue</CardTitle>
                <CardDescription>
                  Status of memory imports — processing, ready, or needs retry.
                </CardDescription>
              </CardHeader>
              <CardContent className="p-0">
                <ScrollArea className="h-[min(48vh,420px)]">
                  <div className="min-w-[420px]">
                    <div className="pc-table-header grid-cols-[84px_78px_1fr_80px_90px]">
                      <span>When</span><span>Type</span><span>Source</span><span>Status</span><span>Action</span>
                    </div>
                    {artifactsLoading ? (
                      Array.from({ length: 4 }).map((_, i) => (
                        <div key={i} className="flex gap-2 border-b border-admin-border px-3 py-3">
                          <Skeleton className="h-4 w-20" />
                          <Skeleton className="h-4 flex-1" />
                        </div>
                      ))
                    ) : artifacts.length === 0 ? (
                      <p className="px-4 py-6 text-sm text-muted-foreground">
                        No artifacts yet. Queue a web page, file, image, or transcript above.
                      </p>
                    ) : (
                      artifacts.map((artifact: HsmMemoryArtifact) => (
                        <div
                          key={artifact.id}
                          className="pc-table-row grid grid-cols-[84px_78px_1fr_80px_90px] gap-2 border-b border-admin-border"
                        >
                          <span className="truncate font-mono text-[10px] text-muted-foreground">
                            {artifact.created_at.slice(0, 10)}
                          </span>
                          <span>
                            <Badge variant="outline" className="text-[9px]">
                              {artifact.media_type}
                            </Badge>
                          </span>
                          <span className="min-w-0">
                            <p className="truncate text-[11px] text-foreground/90">
                              {artifact.title || artifact.source_uri || artifact.id}
                            </p>
                            {artifact.last_error ? (
                              <p className="truncate text-[9px] text-destructive/90">{artifact.last_error}</p>
                            ) : null}
                          </span>
                          <span>
                            <Badge
                              variant={
                                artifact.extraction_status === "indexed"
                                  ? "default"
                                  : artifact.extraction_status === "dead_letter"
                                    ? "destructive"
                                    : "outline"
                              }
                              className="text-[9px]"
                            >
                              {artifact.extraction_status.replace(/_/g, " ")}
                            </Badge>
                          </span>
                          <span className="flex gap-1">
                            {artifact.memory_id ? (
                              <Button
                                size="sm"
                                variant="ghost"
                                className="h-6 px-2 text-[9px]"
                                onClick={() => setSelectedMemoryId(artifact.memory_id ?? null)}
                              >
                                Inspect
                              </Button>
                            ) : null}
                            {artifact.extraction_status === "retry_waiting" ||
                            artifact.extraction_status === "dead_letter" ? (
                              <Button
                                size="sm"
                                variant="outline"
                                className="h-6 border-admin-border px-2 text-[9px]"
                                disabled={retryArtifact.isPending}
                                onClick={() => retryArtifact.mutate(artifact.id)}
                              >
                                Retry
                              </Button>
                            ) : null}
                          </span>
                        </div>
                      ))
                    )}
                  </div>
                </ScrollArea>
              </CardContent>
            </Card>
          </div>

          <div className="grid gap-4 xl:grid-cols-[1fr_1fr]">
            <Card className="pc-panel border-admin-border">
              <CardHeader className="pb-2">
                <CardTitle className="text-base">Search memory</CardTitle>
                <CardDescription>
                  Test what agents will find when they search memory.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 pt-0">
                <div className="grid gap-2 md:grid-cols-[1fr_auto]">
                  <Input
                    className="h-8 border-admin-border bg-black/20 text-xs"
                    placeholder="Query the memory graph…"
                    value={retrievalDraft}
                    onChange={(e) => setRetrievalDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") setRetrievalApplied(retrievalDraft.trim());
                    }}
                  />
                  <Button
                    size="sm"
                    variant="outline"
                    className="h-8 border-admin-border text-[10px]"
                    onClick={() => setRetrievalApplied(retrievalDraft.trim())}
                  >
                    Run search
                  </Button>
                </div>
                <div className="grid gap-2 sm:grid-cols-3">
                  <Input
                    className="h-8 border-admin-border bg-black/20 text-xs"
                    placeholder="Entity type (optional)"
                    value={memoryEntityType}
                    onChange={(e) => setMemoryEntityType(e.target.value)}
                  />
                  <Input
                    className="h-8 border-admin-border bg-black/20 text-xs"
                    placeholder="Entity ID (optional)"
                    value={memoryEntityId}
                    onChange={(e) => setMemoryEntityId(e.target.value)}
                  />
                  <label className="flex items-center gap-2 rounded border border-admin-border px-3 py-2 text-[11px] text-muted-foreground">
                    <input
                      type="checkbox"
                      checked={memoryLatestOnly}
                      onChange={(e) => setMemoryLatestOnly(e.target.checked)}
                    />
                    latest only
                  </label>
                </div>
                <ScrollArea className="h-[min(42vh,360px)]">
                  <div className="space-y-2 pr-2">
                    {retrievalDebug.isLoading ? (
                      Array.from({ length: 4 }).map((_, i) => <Skeleton key={i} className="h-20 rounded-md" />)
                    ) : retrievalDebug.error ? (
                      <p className="text-[11px] text-destructive">
                        {retrievalDebug.error instanceof Error ? retrievalDebug.error.message : "Retrieval failed"}
                      </p>
                    ) : !(retrievalDebug.data?.matches?.length) ? (
                      <p className="text-sm text-muted-foreground">
                        Run a query to see chunk-level matches and their retrieval channels.
                      </p>
                    ) : (
                      retrievalDebug.data.matches.map((match: HsmMemoryMatch) => (
                        <div key={match.id} className="rounded border border-admin-border p-3">
                          <div className="flex items-start justify-between gap-2">
                            <div className="min-w-0">
                              <p className="truncate font-mono text-[10px] text-muted-foreground">{match.id}</p>
                              <p className="mt-1 text-[11px] text-foreground/90">
                                matched via {match.matched_via.join(", ") || "unknown"}
                              </p>
                              {match.lineage_summary ? (
                                <p className="text-[10px] text-muted-foreground">{match.lineage_summary}</p>
                              ) : null}
                            </div>
                            <Button
                              size="sm"
                              variant="ghost"
                              className="h-6 px-2 text-[9px]"
                              onClick={() => setSelectedMemoryId(match.id)}
                            >
                              Inspect
                            </Button>
                          </div>
                          <div className="mt-2 space-y-1">
                            {match.supporting_chunks.map((chunk) => (
                              <div key={chunk.chunk_id} className="rounded border border-admin-border/70 bg-black/10 px-2 py-1.5">
                                <p className="font-mono text-[9px] text-muted-foreground">
                                  {chunk.modality} #{chunk.chunk_index}
                                  {chunk.source_label ? ` · ${chunk.source_label}` : ""}
                                </p>
                                <p className="mt-1 text-[10px] text-muted-foreground">{chunk.text}</p>
                              </div>
                            ))}
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                </ScrollArea>
              </CardContent>
            </Card>

            <Card className="pc-panel border-admin-border">
              <CardHeader className="pb-2">
                <CardTitle className="text-base">Memory details</CardTitle>
                <CardDescription>
                  View a memory entry's source, content, and version history.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 pt-0">
                {!selectedMemoryId ? (
                  <p className="text-sm text-muted-foreground">
                    Select a memory from the artifact queue or retrieval debugger.
                  </p>
                ) : !memoryInspect ? (
                  <Skeleton className="h-40 rounded-md" />
                ) : (
                  <>
                    <div className="rounded border border-admin-border p-3">
                      <div className="flex flex-wrap items-start justify-between gap-3">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <p className="text-sm font-medium text-foreground">{memoryInspect.memory.title}</p>
                            <Badge variant={memoryInspect.memory.is_latest ? "default" : "outline"} className="text-[9px]">
                              v{memoryInspect.memory.version}
                            </Badge>
                            {memoryInspect.memory.entity_type ? (
                              <Badge variant="secondary" className="text-[9px]">
                                {memoryInspect.memory.entity_type}
                              </Badge>
                            ) : null}
                          </div>
                          {editingCurrentMemory ? (
                            <div className="mt-3 space-y-2">
                              <label className="block space-y-1 text-[10px] text-muted-foreground">
                                <span>Title</span>
                                <Input
                                  aria-label="Memory title"
                                  className="h-8 border-admin-border bg-black/20 text-xs text-foreground"
                                  value={titleDraft}
                                  onChange={(event) => setTitleDraft(event.target.value)}
                                />
                              </label>
                              <label className="block space-y-1 text-[10px] text-muted-foreground">
                                <span>Memory text</span>
                                <textarea
                                  aria-label="Memory text"
                                  className="min-h-28 w-full resize-y rounded border border-admin-border bg-black/20 p-2 text-xs text-foreground"
                                  value={bodyDraft}
                                  onChange={(event) => setBodyDraft(event.target.value)}
                                />
                              </label>
                            </div>
                          ) : (
                            <p className="mt-2 whitespace-pre-wrap text-[11px] text-muted-foreground">
                              {memoryInspect.memory.body}
                            </p>
                          )}
                        </div>
                        {!editingCurrentMemory ? (
                          <Button
                            size="sm"
                            variant="outline"
                            className="h-7 border-admin-border text-[10px]"
                            onClick={() => {
                              updateMemory.reset();
                              setTitleDraft(memoryInspect.memory.title);
                              setBodyDraft(memoryInspect.memory.body);
                              setEditingMemoryId(memoryInspect.memory.id);
                            }}
                          >
                            <Pencil className="mr-1 h-3 w-3" />
                            Edit memory
                          </Button>
                        ) : (
                          <div className="flex shrink-0 gap-2">
                            <Button
                              size="sm"
                              variant="outline"
                              className="h-7 border-admin-border text-[10px]"
                              disabled={updateMemory.isPending || !editIsValid || !editIsDirty}
                              onClick={() => {
                                const patch: MemoryUpdateVariables = { memoryId: memoryInspect.memory.id };
                                if (trimmedTitle !== memoryInspect.memory.title) patch.title = trimmedTitle;
                                if (trimmedBody !== memoryInspect.memory.body) patch.body = trimmedBody;
                                updateMemory.mutate(patch, {
                                  onSuccess: () => setEditingMemoryId(null),
                                });
                              }}
                            >
                              {updateMemory.isPending ? <span>Saving…</span> : <><Save className="mr-1 h-3 w-3" />Save</>}
                            </Button>
                            <Button
                              size="sm"
                              variant="ghost"
                              className="h-7 px-2 text-[10px]"
                              disabled={updateMemory.isPending}
                              onClick={() => {
                                setEditingMemoryId(null);
                                updateMemory.reset();
                              }}
                            >
                              <X className="mr-1 h-3 w-3" />Cancel
                            </Button>
                          </div>
                        )}
                      </div>
                      {editingCurrentMemory && (!editIsValid || !editIsDirty) ? (
                        <p className="mt-2 text-[10px] text-muted-foreground">
                          Keep a non-empty title and memory text, and change at least one field to save.
                        </p>
                      ) : null}
                      {updateMatchesCurrentMemory && updateMemory.isError ? (
                        <p role="alert" className="mt-2 text-[10px] text-destructive">
                          {updateMemory.error?.message ?? "Memory update failed."}
                        </p>
                      ) : null}
                      {updateMatchesCurrentMemory && updateMemory.data ? (
                        updateMemory.data.evidence_state === "candidate" ? (
                          <p role="status" className="mt-2 text-[10px] text-amber-300">
                            Edit retained for review as candidate {updateMemory.data.candidate_id ?? "(ID unavailable)"}. The current memory stays active until approval.
                          </p>
                        ) : (
                          <p role="status" className="mt-2 text-[10px] text-emerald-300">
                            Memory updated. Its version and source history remain available below.
                          </p>
                        )
                      ) : null}
                      <div className="mt-2 flex flex-wrap gap-3 font-mono text-[9px] text-muted-foreground">
                        <span>artifacts {memoryInspect.memory.source_artifact_count}</span>
                        <span>chunks {memoryInspect.memory.chunk_count}</span>
                        {memoryInspect.memory.event_date ? <span>event {memoryInspect.memory.event_date}</span> : null}
                        {memoryInspect.memory.document_date ? (
                          <span>doc {memoryInspect.memory.document_date}</span>
                        ) : null}
                      </div>
                    </div>
                    <div className="grid gap-3 lg:grid-cols-2">
                      <div className="rounded border border-admin-border p-3">
                        <p className="text-[11px] font-medium text-foreground/90">Artifacts</p>
                        <div className="mt-2 space-y-2">
                          {memoryInspect.artifacts.map((artifact) => (
                            <div key={artifact.id} className="rounded border border-admin-border/70 bg-black/10 px-2 py-2">
                              <p className="text-[10px] text-foreground/90">
                                {artifact.title || artifact.source_uri || artifact.id}
                              </p>
                              <p className="font-mono text-[9px] text-muted-foreground">
                                {artifact.media_type} · {artifact.extraction_status}
                              </p>
                            </div>
                          ))}
                        </div>
                      </div>
                      <div className="rounded border border-admin-border p-3">
                        <p className="text-[11px] font-medium text-foreground/90">Lineage</p>
                        <div className="mt-2 space-y-2">
                          {memoryInspect.lineage.length === 0 ? (
                            <p className="text-[10px] text-muted-foreground">No version chain.</p>
                          ) : (
                            memoryInspect.lineage.map((row) => (
                              <div key={row.id} className="rounded border border-admin-border/70 bg-black/10 px-2 py-2">
                                <p className="font-mono text-[9px] text-muted-foreground">{row.id}</p>
                                <p className="text-[10px] text-foreground/90">
                                  v{row.version} {row.is_latest ? "latest" : "historical"}
                                </p>
                              </div>
                            ))
                          )}
                        </div>
                      </div>
                    </div>
                    <div className="rounded border border-admin-border p-3">
                      <p className="text-[11px] font-medium text-foreground/90">Supporting chunks</p>
                      <ScrollArea className="mt-2 h-[min(24vh,220px)]">
                        <div className="space-y-2 pr-2">
                          {memoryInspect.chunks.map((chunk) => (
                            <div key={chunk.id} className="rounded border border-admin-border/70 bg-black/10 px-2 py-2">
                              <p className="font-mono text-[9px] text-muted-foreground">
                                #{chunk.chunk_index} · {chunk.modality} · {chunk.token_count} tokens
                              </p>
                              <p className="mt-1 text-[10px] text-muted-foreground">
                                {chunk.redacted_text || chunk.summary_l1 || chunk.text}
                              </p>
                            </div>
                          ))}
                        </div>
                      </ScrollArea>
                    </div>
                  </>
                )}
              </CardContent>
            </Card>
          </div>
        </TabsContent>
  );
}
