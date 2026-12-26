"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  PatchDiff as PierrePatchDiff,
  type SelectedLineRange,
  type ThemesType,
  type VirtualFileMetrics,
} from "@pierre/diffs/react";
import {
  AlertTriangle,
  GitBranch,
  Loader2,
  MessageSquare,
  RotateCcw,
  ShieldCheck,
} from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import {
  type ArtifactAnnotationRequest,
  type ArtifactScope,
  type ReviewArtifact,
  type ReviewAnnotation,
  type ReviewFocus,
  type ReviewFocusStatus,
  type ReviewFileProof,
  type ReviewMapPacket,
  type ReadingDiffPacket,
  type ReviewReadinessPacket,
  buildFocusedPatch,
  deliverReviewArtifactAnnotation,
  filePathAtPhysicalDiffLine,
  getLocalPatchStats,
  isCompleteUnifiedPatch,
  loadLatestReviewMap,
  loadLatestReadingDiff,
  loadLatestReviewReadiness,
  loadReviewArtifact,
  loadReviewArtifactAnnotations,
  riskOrderedFocuses,
  reviseReviewArtifactAnnotation,
  splitReviewArtifactPatchFiles,
  submitReviewArtifactAnnotation,
  submitStagedReviewArtifactAnnotation,
  updateReviewFocusProgress,
} from "./workspace-diff-review-model";
import { ReviewMapOverview } from "./ReviewMapOverview";
import { ReadingDiffPanel } from "./ReadingDiffPanel";

const DIFF_THEMES: ThemesType = { dark: "github-dark", light: "github-light" };
const DIFF_THEME_TYPE = "system" as const;
const VIRTUAL_PATCH_METRICS: VirtualFileMetrics = {
  hunkLineCount: 120,
  lineHeight: 20,
  diffHeaderHeight: 36,
  spacing: 8,
};

type SubmissionKeys = Pick<ArtifactAnnotationRequest, "author_idempotency_key">;

function shortDigest(value: string, length = 12): string {
  return value.length <= length ? value : `${value.slice(0, length)}…`;
}

function selectionLabel(selection: SelectedLineRange | null): string {
  if (!selection) return "No lines selected.";
  const side = selection.side === "deletions" ? "removed" : "added";
  const end =
    selection.end === selection.start
      ? `${selection.start}`
      : `${selection.start}–${selection.end}`;
  return `Selected ${side} line${selection.end === selection.start ? "" : "s"} ${end}.`;
}

function additionsSelectionRefusal(
  selection: SelectedLineRange | null,
  file: ReviewFileProof | undefined,
): string | null {
  if (!file) return "Select a broker-proven file first.";
  if (file.disposition !== "text")
    return `${file.disposition === "binary" ? "Binary" : "Deleted"} proofs cannot receive line annotations.`;
  if (!selection) return "Select a contiguous additions-side line range in the diff.";
  if (selection.side !== "additions" || (selection.endSide && selection.endSide !== "additions")) {
    return "Deletion-side and cross-side selections are read-only. Select added lines to comment.";
  }
  if (
    selection.start < 1 ||
    selection.end < selection.start ||
    selection.end > file.line_anchors.length
  ) {
    return "The selected range is outside this artifact's line proof. Refresh the artifact.";
  }
  return null;
}

function newSubmissionKeys(): SubmissionKeys {
  return {
    author_idempotency_key: crypto.randomUUID(),
  };
}

function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function WorkspaceDiffReviewPanel() {
  const searchParams = useSearchParams();
  const scope = useMemo<ArtifactScope | null>(() => {
    const companyId = searchParams.get("companyId")?.trim();
    const taskId = searchParams.get("taskId")?.trim();
    const runId = searchParams.get("runId")?.trim();
    const artifactId = searchParams.get("artifactId")?.trim();
    return companyId && taskId && runId && artifactId
      ? { companyId, taskId, runId, artifactId }
      : null;
  }, [searchParams]);
  const [artifact, setArtifact] = useState<ReviewArtifact | null>(null);
  const [reviewMap, setReviewMap] = useState<ReviewMapPacket | null>(null);
  const [readingDiff, setReadingDiff] = useState<ReadingDiffPacket | null>(null);
  const [readiness, setReadiness] = useState<ReviewReadinessPacket | null>(null);
  const [readingDiffError, setReadingDiffError] = useState<string | null>(null);
  const [readinessError, setReadinessError] = useState<string | null>(null);
  const [reviewMapError, setReviewMapError] = useState<string | null>(null);
  const [reviewMode, setReviewMode] = useState<"overview" | "focused" | "reading" | "full">("full");
  const [selectedPhysicalLine, setSelectedPhysicalLine] = useState<number | null>(null);
  const [activeFocusId, setActiveFocusId] = useState<string | null>(null);
  const [updatingFocus, setUpdatingFocus] = useState(false);
  const [focusUpdateError, setFocusUpdateError] = useState<string | null>(null);
  const [annotations, setAnnotations] = useState<ReviewAnnotation[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const [loading, setLoading] = useState(false);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [selectedLines, setSelectedLines] = useState<SelectedLineRange | null>(null);
  const [comment, setComment] = useState("");
  const [submissionKeys, setSubmissionKeys] = useState<SubmissionKeys | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [submittedId, setSubmittedId] = useState<string | null>(null);
  const [draftAnnotationId, setDraftAnnotationId] = useState<string | null>(null);
  const [pendingSubmission, setPendingSubmission] = useState<{
    draftId: string;
    key: string;
  } | null>(null);
  const [deliveryAnnotationId, setDeliveryAnnotationId] = useState<string | null>(null);
  const [deliveryChannelId, setDeliveryChannelId] = useState("");
  const [deliveryRecipient, setDeliveryRecipient] = useState("");
  const [deliveryKey, setDeliveryKey] = useState<string | null>(null);
  const [delivering, setDelivering] = useState(false);
  const [deliveryError, setDeliveryError] = useState<string | null>(null);

  useEffect(() => {
    if (!scope) {
      setArtifact(null);
      setReviewMap(null);
      setReadingDiff(null);
      setReadiness(null);
      setAnnotations([]);
      setLoadError("Company, task, run, and artifact IDs are required in the review URL.");
      return;
    }
    const controller = new AbortController();
    setLoading(true);
    setLoadError(null);
    setReviewMapError(null);
    setReadingDiffError(null);
    setReadinessError(null);
    const reviewMapRequest = loadLatestReviewMap(scope, controller.signal).catch(
      (error: Error | string) => {
        if (!controller.signal.aborted) {
          setReviewMapError(
            error instanceof Error
              ? error.message
              : "Company OS could not load review intelligence.",
          );
        }
        return null;
      },
    );
    const readinessRequest = loadLatestReviewReadiness(scope, controller.signal).catch(
      (error: Error | string) => {
        if (!controller.signal.aborted) {
          setReadinessError(
            error instanceof Error ? error.message : "Company OS could not load review readiness.",
          );
        }
        return null;
      },
    );
    const readingDiffRequest = loadLatestReadingDiff(scope, controller.signal).catch(
      (error: Error | string) => {
        if (!controller.signal.aborted) {
          setReadingDiffError(
            error instanceof Error ? error.message : "Company OS could not load the Reading Diff.",
          );
        }
        return null;
      },
    );
    Promise.all([
      loadReviewArtifact(scope, controller.signal),
      loadReviewArtifactAnnotations(scope, controller.signal),
      reviewMapRequest,
      readinessRequest,
      readingDiffRequest,
    ])
      .then(([next, durableAnnotations, map, nextReadiness, nextReadingDiff]) => {
        setArtifact(next);
        setAnnotations(durableAnnotations);
        setReviewMap(map);
        setReadiness(nextReadiness);
        setReadingDiff(nextReadingDiff);
        const firstFocus = map ? riskOrderedFocuses(map.review_map.focuses)[0] : null;
        setActiveFocusId(firstFocus?.id ?? null);
        setReviewMode(map ? "overview" : "full");
        setSelectedPhysicalLine(null);
        setActivePath((current) =>
          next.files.some((file) => file.path === current)
            ? current
            : (next.files[0]?.path ?? null),
        );
        setSelectedLines(null);
        setComment("");
        setSubmissionKeys(null);
        setSubmittedId(null);
        setDraftAnnotationId(null);
        setDeliveryAnnotationId(null);
        setDeliveryChannelId("");
        setDeliveryRecipient("");
        setDeliveryKey(null);
        setDeliveryError(null);
        setFocusUpdateError(null);
      })
      .catch((error: Error | string) => {
        if (controller.signal.aborted) return;
        setArtifact(null);
        setReviewMap(null);
        setReadingDiff(null);
        setReadiness(null);
        setAnnotations([]);
        setLoadError(
          error instanceof Error
            ? error.message
            : "Company OS could not load this review artifact.",
        );
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [scope, reload]);

  const activeFocus = useMemo(
    () => reviewMap?.review_map.focuses.find((focus) => focus.id === activeFocusId) ?? null,
    [activeFocusId, reviewMap],
  );
  const focusedPatch = useMemo(
    () =>
      artifact && reviewMap && activeFocus
        ? buildFocusedPatch(artifact.patch, reviewMap.manifest, activeFocus)
        : "",
    [activeFocus, artifact, reviewMap],
  );
  const visiblePatch = reviewMode === "focused" ? focusedPatch : (artifact?.patch ?? "");
  const patchFiles = useMemo(() => splitReviewArtifactPatchFiles(visiblePatch), [visiblePatch]);
  const visibleProofs = useMemo(
    () =>
      reviewMode === "focused"
        ? (artifact?.files.filter((file) =>
            patchFiles.some((patchFile) => patchFile.label === file.path),
          ) ?? [])
        : (artifact?.files ?? []),
    [artifact, patchFiles, reviewMode],
  );
  const activeProof =
    visibleProofs.find((file) => file.path === activePath) ??
    visibleProofs[0] ??
    artifact?.files[0];
  const activePatch = patchFiles.find((file) => file.label === activeProof?.path);
  const activePatchIsRenderable = Boolean(activePatch && isCompleteUnifiedPatch(activePatch.patch));
  const stats = useMemo(() => getLocalPatchStats(artifact?.patch ?? ""), [artifact]);
  const sensitivePaths = useMemo(
    () =>
      Array.from(
        new Set([
          ...(readiness?.readiness.sensitive_paths ?? []),
          ...(reviewMap?.manifest.files
            .filter((file) => file.sensitive)
            .map((file) => file.display_path) ?? []),
        ]),
      ).sort(),
    [readiness, reviewMap],
  );
  const selectionRefusal = additionsSelectionRefusal(selectedLines, activeProof);
  const commentBytes = utf8ByteLength(comment.trim());
  const commentTooLarge = commentBytes > 8192;
  const canSaveDraft = Boolean(
    comment.trim() &&
    !commentTooLarge &&
    !submitting &&
    scope &&
    artifact &&
    (draftAnnotationId || !selectionRefusal),
  );

  const resetDraft = useCallback(() => {
    setSelectedLines(null);
    setComment("");
    setSubmissionKeys(null);
    setSubmitError(null);
    setSubmittedId(null);
    setDraftAnnotationId(null);
  }, []);

  const selectFocus = useCallback(
    (focus: ReviewFocus) => {
      setActiveFocusId(focus.id);
      setReviewMode("focused");
      setSelectedPhysicalLine(null);
      setFocusUpdateError(null);
      const hunk = reviewMap?.manifest.hunks.find((candidate) =>
        focus.hunk_refs.includes(candidate.id),
      );
      const file = hunk
        ? reviewMap?.manifest.files.find((candidate) => candidate.id === hunk.file_id)
        : null;
      if (file) setActivePath(file.display_path);
      resetDraft();
    },
    [resetDraft, reviewMap],
  );

  const openFullDiff = useCallback(
    (physicalLine?: number) => {
      setReviewMode("full");
      setSelectedPhysicalLine(physicalLine ?? null);
      if (artifact && physicalLine) {
        const path = filePathAtPhysicalDiffLine(artifact.patch, physicalLine);
        if (path) setActivePath(path);
      }
      resetDraft();
    },
    [artifact, resetDraft],
  );

  const updateFocus = useCallback(
    async (focus: ReviewFocus, status: ReviewFocusStatus, reason?: string) => {
      if (!scope) return;
      setUpdatingFocus(true);
      setFocusUpdateError(null);
      try {
        const progress = await updateReviewFocusProgress(scope, focus.id, status, reason);
        setReviewMap((current) =>
          current
            ? {
                ...current,
                progress: [
                  ...current.progress.filter((entry) => entry.focus_id !== focus.id),
                  progress,
                ],
              }
            : current,
        );
      } catch (error) {
        setFocusUpdateError(
          error instanceof Error
            ? error.message
            : "Company OS refused this advisory progress update.",
        );
      } finally {
        setUpdatingFocus(false);
      }
    },
    [scope],
  );

  const saveDraft = async () => {
    if (!scope || !artifact || !comment.trim()) return;
    if (!draftAnnotationId && (!activeProof || !selectedLines || selectionRefusal)) return;
    const range = selectedLines;
    const keys = submissionKeys ?? newSubmissionKeys();
    if (!submissionKeys) setSubmissionKeys(keys);
    setSubmitting(true);
    setSubmitError(null);
    try {
      if (draftAnnotationId) {
        await reviseReviewArtifactAnnotation(scope, draftAnnotationId, { comment: comment.trim() });
      } else {
        const result = await submitReviewArtifactAnnotation(scope, {
          path: activeProof!.path,
          side: "additions",
          end_side: "additions",
          start_line: range!.start,
          end_line: range!.end,
          comment: comment.trim(),
          ...keys,
        });
        setDraftAnnotationId(result.annotation.id);
      }
      setAnnotations(await loadReviewArtifactAnnotations(scope));
    } catch (error) {
      setSubmitError(
        error instanceof Error ? error.message : "Company OS refused this annotation.",
      );
    } finally {
      setSubmitting(false);
    }
  };

  const submitStagedAnnotation = async () => {
    if (!scope || !draftAnnotationId) return;
    // A lost response can follow a successful submission. Retry with the same
    // key, but never carry it to a different draft.
    const key =
      pendingSubmission?.draftId === draftAnnotationId
        ? pendingSubmission.key
        : crypto.randomUUID();
    setPendingSubmission({ draftId: draftAnnotationId, key });
    setSubmitting(true);
    setSubmitError(null);
    try {
      await submitStagedReviewArtifactAnnotation(scope, draftAnnotationId, {
        submission_idempotency_key: key,
      });
      setPendingSubmission(null);
      setSubmittedId(draftAnnotationId);
      setDraftAnnotationId(null);
      setAnnotations(await loadReviewArtifactAnnotations(scope));
    } catch (error) {
      setSubmitError(
        error instanceof Error ? error.message : "Company OS refused this staged annotation.",
      );
    } finally {
      setSubmitting(false);
    }
  };

  const deliverSelectedAnnotation = async () => {
    if (!scope || !deliveryAnnotationId || !deliveryChannelId.trim() || !deliveryRecipient.trim())
      return;
    const key = deliveryKey ?? crypto.randomUUID();
    if (!deliveryKey) setDeliveryKey(key);
    setDelivering(true);
    setDeliveryError(null);
    try {
      await deliverReviewArtifactAnnotation(scope, deliveryAnnotationId, {
        channel_id: deliveryChannelId.trim(),
        recipient: deliveryRecipient.trim(),
        delivery_idempotency_key: key,
      });
      setAnnotations(await loadReviewArtifactAnnotations(scope));
      setDeliveryAnnotationId(null);
      setDeliveryChannelId("");
      setDeliveryRecipient("");
      setDeliveryKey(null);
    } catch (error) {
      setDeliveryError(
        error instanceof Error ? error.message : "Company OS refused this delivery.",
      );
    } finally {
      setDelivering(false);
    }
  };

  return (
    <div className="space-y-5">
      <header className="border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Task review · broker artifact</p>
        <h1 className="pc-page-title">Workspace diff review</h1>
        <p className="pc-page-desc">
          Inspect immutable publication evidence and author inert, additions-side annotations.
          Approval remains in the approvals workflow.
        </p>
      </header>

      {loading ? (
        <div
          className="flex min-h-64 items-center justify-center gap-2 border border-admin-border bg-card text-sm text-muted-foreground"
          role="status"
        >
          <Loader2 className="size-4 animate-spin motion-reduce:animate-none" /> Loading
          broker-authoritative review artifact…
        </div>
      ) : loadError ? (
        <div className="border border-amber-500/40 bg-amber-500/10 p-5" role="alert">
          <div className="flex items-start gap-3">
            <AlertTriangle className="mt-0.5 size-4 text-amber-500" />
            <div>
              <h2 className="text-sm font-semibold">Review artifact unavailable</h2>
              <p className="mt-1 text-sm text-muted-foreground">{loadError}</p>
            </div>
          </div>
          <Button
            className="mt-4"
            size="sm"
            variant="outline"
            onClick={() => setReload((value) => value + 1)}
            disabled={!scope}
          >
            Retry exact scope
          </Button>
        </div>
      ) : artifact ? (
        <div className="grid gap-4 xl:grid-cols-[minmax(0,1fr)_340px]">
          <main className="min-w-0 space-y-4">
            <nav
              aria-label="Review modes"
              className="flex flex-wrap gap-2 border-y border-admin-border py-2"
            >
              <Button
                type="button"
                size="sm"
                variant={reviewMode === "overview" ? "secondary" : "ghost"}
                aria-pressed={reviewMode === "overview"}
                disabled={!reviewMap}
                onClick={() => setReviewMode("overview")}
              >
                Overview
              </Button>
              <Button
                type="button"
                size="sm"
                variant={reviewMode === "focused" ? "secondary" : "ghost"}
                aria-pressed={reviewMode === "focused"}
                disabled={!reviewMap || !activeFocus}
                onClick={() => activeFocus && selectFocus(activeFocus)}
              >
                Focused diff
              </Button>
              <Button
                type="button"
                size="sm"
                variant={reviewMode === "reading" ? "secondary" : "ghost"}
                aria-pressed={reviewMode === "reading"}
                disabled={!readingDiff}
                onClick={() => {
                  setReviewMode("reading");
                  setSelectedPhysicalLine(null);
                  resetDraft();
                }}
              >
                Reading Diff · advisory
              </Button>
              <Button
                type="button"
                size="sm"
                variant={reviewMode === "full" ? "secondary" : "ghost"}
                aria-pressed={reviewMode === "full"}
                onClick={() => openFullDiff()}
              >
                Full Diff · authoritative
              </Button>
            </nav>

            {reviewMapError ? (
              <div
                role="alert"
                className="border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-700 dark:text-amber-200"
              >
                Review Map unavailable: {reviewMapError}. Full Diff remains authoritative and
                usable.
              </div>
            ) : !reviewMap && reviewMode === "full" ? (
              <div
                role="status"
                className="border border-admin-border bg-muted/20 p-3 text-sm text-muted-foreground"
              >
                No validated Review Map has been generated for this artifact. Full Diff remains
                available.
              </div>
            ) : null}

            {readingDiffError ? (
              <div
                role="alert"
                className="border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-700 dark:text-amber-200"
              >
                Reading Diff unavailable: {readingDiffError}. Full Diff remains authoritative and
                usable.
              </div>
            ) : null}

            {reviewMode === "overview" && reviewMap ? (
              <ReviewMapOverview
                packet={reviewMap}
                readiness={readiness}
                readinessError={readinessError}
                activeFocusId={activeFocusId}
                updating={updatingFocus}
                updateError={focusUpdateError}
                onSelectFocus={selectFocus}
                onUpdateProgress={updateFocus}
                onOpenFullDiff={() => openFullDiff()}
              />
            ) : reviewMode === "reading" && readingDiff ? (
              <ReadingDiffPanel
                packet={readingDiff}
                sensitivePaths={sensitivePaths}
                onOpenFull={openFullDiff}
              />
            ) : (
              <>
                {reviewMode === "focused" && activeFocus ? (
                  <div className="flex flex-wrap items-center justify-between gap-2 border border-primary/30 bg-primary/5 p-3">
                    <div>
                      <p className="text-xs text-muted-foreground">Task-focused exact projection</p>
                      <h2 className="text-sm font-semibold">{activeFocus.title}</h2>
                    </div>
                    <Button size="sm" variant="outline" onClick={() => setReviewMode("overview")}>
                      Back to Review Map
                    </Button>
                  </div>
                ) : null}
                {reviewMode === "full" && selectedPhysicalLine ? (
                  <div role="status" className="border border-primary/30 bg-primary/5 p-3 text-sm">
                    Opened authoritative source at physical diff line{" "}
                    <span className="font-mono">{selectedPhysicalLine}</span>
                    {activeProof?.path ? (
                      <>
                        {" "}
                        in <span className="font-mono">{activeProof.path}</span>
                      </>
                    ) : null}
                    . The source coordinate came from the deterministic Reading Diff map.
                  </div>
                ) : null}
                <nav
                  aria-label="Changed files"
                  data-review-scope={reviewMode === "focused" ? "focus" : "full"}
                  className="flex flex-wrap gap-1 border-y border-admin-border py-2"
                >
                  {visibleProofs.map((file) => (
                    <Button
                      key={file.path}
                      type="button"
                      size="sm"
                      variant={activeProof?.path === file.path ? "secondary" : "ghost"}
                      aria-current={activeProof?.path === file.path ? "page" : undefined}
                      onClick={() => {
                        setActivePath(file.path);
                        resetDraft();
                      }}
                    >
                      <span className="font-mono text-xs">{file.path}</span>
                      <Badge variant="outline" className="ml-2 text-[10px]">
                        {file.disposition}
                      </Badge>
                    </Button>
                  ))}
                </nav>

                <Tabs defaultValue="unified">
                  <TabsList>
                    <TabsTrigger value="unified">Unified</TabsTrigger>
                    <TabsTrigger value="split">Split</TabsTrigger>
                  </TabsList>
                  {(["unified", "split"] as const).map((view) => (
                    <TabsContent
                      key={view}
                      value={view}
                      className="mt-3 overflow-hidden border border-admin-border bg-card"
                    >
                      <div
                        className="max-h-[620px] overflow-auto motion-reduce:scroll-auto"
                        style={{ fontFamily: "var(--hsm-font-diff)" }}
                        aria-label={`${view === "unified" ? "Unified" : "Split"} ${reviewMode === "focused" ? "focused" : "broker"} patch preview`}
                        aria-describedby="workspace-diff-selection-status"
                        tabIndex={0}
                      >
                        {activeProof?.disposition !== "text" ? (
                          <div className="min-h-72 p-6 text-sm text-muted-foreground">
                            {activeProof?.disposition === "binary"
                              ? "Binary content is represented by digest proof only."
                              : "Deleted content is represented by deletion proof only."}
                          </div>
                        ) : activePatchIsRenderable && activePatch ? (
                          <PierrePatchDiff
                            patch={activePatch.patch}
                            metrics={VIRTUAL_PATCH_METRICS}
                            selectedLines={selectedLines}
                            options={{
                              diffStyle: view,
                              theme: DIFF_THEMES,
                              themeType: DIFF_THEME_TYPE,
                              overflow: "scroll",
                              enableLineSelection: true,
                              controlledSelection: true,
                              onLineSelected: (selection) => {
                                setSelectedLines(selection);
                                setSubmissionKeys(null);
                                setSubmittedId(null);
                                setSubmitError(null);
                              },
                            }}
                          />
                        ) : (
                          <div className="min-h-72 p-6 text-sm text-amber-700 dark:text-amber-200">
                            This text proof has no renderable unified hunk. Open Full Diff or
                            reconcile the broker artifact.
                          </div>
                        )}
                      </div>
                    </TabsContent>
                  ))}
                </Tabs>
              </>
            )}
          </main>

          <aside className="space-y-4 border border-admin-border bg-card p-4">
            <div className="flex items-center gap-2">
              <ShieldCheck className="size-4 text-emerald-500" />
              <h2 className="text-sm font-semibold">Proof state</h2>
            </div>
            <div className="flex flex-wrap gap-2">
              <Badge variant="outline">broker-authoritative</Badge>
              <Badge variant="outline">{stats.files} files</Badge>
              <Badge variant="outline" className="text-emerald-600">
                +{stats.added}
              </Badge>
              <Badge variant="outline" className="text-rose-600">
                -{stats.removed}
              </Badge>
            </div>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-2 border-y border-admin-border py-3 font-mono text-[11px]">
              <dt className="text-muted-foreground">patch</dt>
              <dd title={artifact.patch_digest}>{shortDigest(artifact.patch_digest)}</dd>
              <dt className="text-muted-foreground">proof</dt>
              <dd title={artifact.changed_file_proof_key}>
                {shortDigest(artifact.changed_file_proof_key)}
              </dd>
              <dt className="text-muted-foreground">revision</dt>
              <dd title={artifact.vcs_commit_id}>
                {artifact.backend}:{shortDigest(artifact.vcs_commit_id)}
              </dd>
              <dt className="text-muted-foreground">file</dt>
              <dd title={activeProof?.file_digest}>
                {shortDigest(activeProof?.file_digest ?? "—")}
              </dd>
              <dt className="text-muted-foreground">lease</dt>
              <dd title={activeProof?.file_lease_fence_digest}>
                g{activeProof?.file_lease_generation ?? "—"}:
                {shortDigest(activeProof?.file_lease_fence_digest ?? "—", 8)}
              </dd>
              <dt className="text-muted-foreground">capability</dt>
              <dd title={artifact.workspace_capability_fingerprint}>
                {shortDigest(artifact.workspace_capability_fingerprint, 8)}
              </dd>
            </dl>

            <section className="space-y-3" aria-labelledby="annotation-heading">
              <div className="flex items-center gap-2">
                <MessageSquare className="size-4 text-primary" />
                <h2 id="annotation-heading" className="text-sm font-semibold">
                  Annotation
                </h2>
              </div>
              <p
                id="workspace-diff-selection-status"
                aria-live="polite"
                className="text-xs text-muted-foreground"
              >
                {selectionLabel(selectedLines)}{" "}
                {selectionRefusal ?? "Exact additions-side proof selected."}
              </p>
              <Textarea
                value={comment}
                onChange={(event) => {
                  setComment(event.target.value);
                  setSubmittedId(null);
                  setSubmitError(null);
                }}
                disabled={(!draftAnnotationId && Boolean(selectionRefusal)) || submitting}
                maxLength={8192}
                aria-label="Review annotation comment"
                placeholder="Describe a specific issue or requested change."
                className="min-h-28 font-mono text-xs"
              />
              <p
                className={`text-xs ${commentTooLarge ? "text-amber-700 dark:text-amber-200" : "text-muted-foreground"}`}
                role={commentTooLarge ? "alert" : undefined}
              >
                {commentBytes.toLocaleString()} / 8,192 UTF-8 bytes
                {commentTooLarge ? " — shorten the annotation before submitting." : ""}
              </p>
              {submitError ? (
                <div
                  className="border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-700 dark:text-amber-200"
                  role="alert"
                >
                  {submitError} Retry reuses the same idempotency keys.
                </div>
              ) : null}
              {draftAnnotationId ? (
                <div
                  className="border border-primary/30 bg-primary/5 p-3 text-xs text-muted-foreground"
                  role="status"
                >
                  Staged draft <span className="font-mono">{shortDigest(draftAnnotationId)}</span>.
                  You can revise it until submission.
                </div>
              ) : null}
              {submittedId ? (
                <div
                  className="border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-200"
                  role="status"
                >
                  Submitted inert annotation{" "}
                  <span className="font-mono">{shortDigest(submittedId)}</span>. No approval
                  authority was granted.
                </div>
              ) : null}
              <Button
                className="w-full gap-2"
                disabled={!canSaveDraft || Boolean(submittedId)}
                onClick={saveDraft}
              >
                {submitting ? (
                  <Loader2 className="size-4 animate-spin motion-reduce:animate-none" />
                ) : (
                  <MessageSquare className="size-4" />
                )}
                {draftAnnotationId ? "Save revision" : submitError ? "Retry draft" : "Save draft"}
              </Button>
              <Button
                className="w-full gap-2"
                variant="outline"
                disabled={!draftAnnotationId || submitting}
                onClick={submitStagedAnnotation}
              >
                Submit staged annotation
              </Button>
              <Button className="w-full gap-2" variant="outline" onClick={resetDraft}>
                <RotateCcw className="size-4" />
                Reset draft
              </Button>
            </section>

            <section
              className="space-y-3 border-t border-admin-border pt-4"
              aria-labelledby="durable-annotations-heading"
            >
              <div className="flex items-center justify-between gap-2">
                <h2 id="durable-annotations-heading" className="text-sm font-semibold">
                  Durable annotations
                </h2>
                <Badge variant="outline">{annotations.length}</Badge>
              </div>
              <p className="text-xs text-muted-foreground">
                Authoritative redacted state reloads after reconnect. Delivery uses the canonical
                channel ledger.
              </p>
              <div className="max-h-72 space-y-2 overflow-auto" aria-live="polite">
                {annotations.map((annotation) => (
                  <article
                    key={annotation.id}
                    className="space-y-2 border border-admin-border p-3 text-xs"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono">
                        {annotation.path}:{annotation.start_line}
                        {annotation.end_line === annotation.start_line
                          ? ""
                          : `–${annotation.end_line}`}
                      </span>
                      <Badge variant="outline">{annotation.delivery.state.replace("_", " ")}</Badge>
                    </div>
                    <p className="whitespace-pre-wrap break-words">{annotation.comment}</p>
                    <p className="text-muted-foreground">
                      By {annotation.principal} · {annotation.lifecycle}
                    </p>
                    {annotation.lifecycle === "draft" ? (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => {
                          setDraftAnnotationId(annotation.id);
                          setComment(annotation.comment);
                          setSubmittedId(null);
                          setSubmitError(null);
                        }}
                      >
                        Edit staged draft
                      </Button>
                    ) : annotation.delivery.state === "not_delivered" ? (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => {
                          setDeliveryAnnotationId(annotation.id);
                          setDeliveryKey(null);
                          setDeliveryError(null);
                        }}
                      >
                        Prepare canonical delivery
                      </Button>
                    ) : (
                      <p className="text-muted-foreground">
                        Recipient {annotation.delivery.recipient} · message{" "}
                        {shortDigest(annotation.delivery.message_id)}
                      </p>
                    )}
                  </article>
                ))}
                {annotations.length === 0 ? (
                  <p className="text-xs text-muted-foreground">
                    No durable annotations for this immutable artifact.
                  </p>
                ) : null}
              </div>
              {deliveryAnnotationId ? (
                <div className="space-y-2 border border-admin-border bg-muted/20 p-3">
                  <Input
                    aria-label="Delivery channel UUID"
                    value={deliveryChannelId}
                    onChange={(event) => {
                      setDeliveryChannelId(event.target.value);
                      setDeliveryKey(null);
                      setDeliveryError(null);
                    }}
                    placeholder="Canonical channel UUID"
                  />
                  <Input
                    aria-label="Delivery recipient principal"
                    value={deliveryRecipient}
                    onChange={(event) => {
                      setDeliveryRecipient(event.target.value);
                      setDeliveryKey(null);
                      setDeliveryError(null);
                    }}
                    placeholder="Exact recipient principal"
                  />
                  {deliveryError ? (
                    <p role="alert" className="text-xs text-amber-700 dark:text-amber-200">
                      {deliveryError} Retry reuses the same delivery key.
                    </p>
                  ) : null}
                  <div className="flex gap-2">
                    <Button
                      size="sm"
                      disabled={
                        delivering || !deliveryChannelId.trim() || !deliveryRecipient.trim()
                      }
                      onClick={deliverSelectedAnnotation}
                    >
                      {delivering ? "Delivering…" : "Deliver reference"}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        setDeliveryAnnotationId(null);
                        setDeliveryChannelId("");
                        setDeliveryRecipient("");
                        setDeliveryKey(null);
                        setDeliveryError(null);
                      }}
                    >
                      Cancel
                    </Button>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    Only a bounded reference and line range enter the channel; the redacted comment
                    remains in Company OS.
                  </p>
                </div>
              ) : null}
            </section>

            <div className="border-t border-admin-border pt-4 text-xs text-muted-foreground">
              Annotations cannot approve, reject, stage, promote, or mutate task state.
            </div>
            <Button asChild className="w-full gap-2" variant="outline">
              <Link href={`/workspace/approvals?focus=${encodeURIComponent(artifact.task_id)}`}>
                <GitBranch className="size-4" />
                Open governed approvals
              </Link>
            </Button>
          </aside>
        </div>
      ) : null}
    </div>
  );
}
