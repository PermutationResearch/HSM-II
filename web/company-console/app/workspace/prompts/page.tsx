"use client";

import { useEffect, useMemo, useState } from "react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  beginPromptDraft,
  promptDraftSubmission,
  type RuntimePolicyPromptDraft,
} from "@/app/lib/runtime-policy-prompt-draft";
import {
  PROMPT_LAYER_KINDS,
  type GovernedPromptLayer,
  type PromptLayerKind,
  useProposeRuntimePolicyPrompt,
  useReviewRuntimePolicyPrompt,
  useRuntimePolicyPrompts,
  useRollbackRuntimePolicy,
  useVerifyRuntimePolicyPrompt,
} from "@/app/lib/runtime-policy-prompts";

function label(kind: PromptLayerKind): string {
  return kind.replace(/_/g, " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

export default function GovernedPromptsPage() {
  const { apiBase, companyId } = useWorkspace();
  const prompts = useRuntimePolicyPrompts(apiBase, companyId);
  const propose = useProposeRuntimePolicyPrompt(apiBase, companyId ?? "");
  const verify = useVerifyRuntimePolicyPrompt(apiBase, companyId ?? "");
  const review = useReviewRuntimePolicyPrompt(apiBase, companyId ?? "");
  const rollback = useRollbackRuntimePolicy(apiBase, companyId ?? "");
  const [rollbackReason, setRollbackReason] = useState("");
  const [draft, setDraft] = useState<GovernedPromptLayer[]>([]);
  const [title, setTitle] = useState("");
  const [rationale, setRationale] = useState("");
  const [draftBaseline, setDraftBaseline] = useState<RuntimePolicyPromptDraft | null>(null);

  useEffect(() => {
    if (!draftBaseline && prompts.data) setDraft(prompts.data.activeLayers.map((layer) => ({ ...layer })));
  }, [draftBaseline, prompts.data]);

  useEffect(() => {
    setDraftBaseline(null);
    setDraft([]);
    setTitle("");
    setRationale("");
    setRollbackReason("");
  }, [companyId]);

  const beginEditing = () => {
    if (!draftBaseline && prompts.data) {
      setDraftBaseline(beginPromptDraft(prompts.data));
    }
  };

  const availableKinds = useMemo(
    () => PROMPT_LAYER_KINDS.filter((kind) => !draft.some((layer) => layer.kind === kind)),
    [draft],
  );
  const mutationError = propose.error ?? verify.error ?? review.error ?? rollback.error;

  if (!companyId) {
    return <p className="p-6 text-sm text-muted-foreground">Select a company to govern its system prompts.</p>;
  }

  return (
    <section className="space-y-5 p-4 sm:p-6" aria-labelledby="governed-prompts-title">
      <header className="space-y-1">
        <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-muted-foreground">Access &amp; governance</p>
        <h1 id="governed-prompts-title" className="text-2xl font-semibold tracking-tight">System prompts</h1>
        <p className="max-w-3xl text-sm text-muted-foreground">
          Versioned prompt layers are inert until separate verification, approval, held-out evaluation, canary evidence, and activation succeed.
        </p>
      </header>

      {prompts.isLoading ? <p className="text-sm text-muted-foreground">Loading governed prompt policy…</p> : null}
      {prompts.error ? <p className="text-sm text-destructive">{prompts.error.message}</p> : null}
      {mutationError ? <p className="text-sm text-destructive">{mutationError.message}</p> : null}

      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <CardTitle>Active prompt program</CardTitle>
              <CardDescription>
                RuntimePolicy {prompts.data?.activeVersion ?? "has no active version"} · {prompts.data?.activePolicyDigest.slice(0, 22) ?? "digest unavailable"}
              </CardDescription>
            </div>
            <Badge variant="outline">Constitution locked by runtime</Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-3">
          {prompts.data?.rollbackBinding ? (
            <div className="space-y-2 rounded-lg border p-3">
              <p className="text-sm text-muted-foreground">Restore the previous policy when this version causes a regression. An authorized human must provide a reason.</p>
              <Textarea aria-label="Reason to restore previous policy" value={rollbackReason} onChange={(event) => setRollbackReason(event.target.value)} />
              <Button variant="outline" disabled={!rollbackReason.trim() || rollback.isPending} onClick={() => {
                const binding = prompts.data?.rollbackBinding;
                if (binding) rollback.mutate({ binding, reason: rollbackReason }, { onSuccess: () => setRollbackReason("") });
              }}>Restore previous policy</Button>
            </div>
          ) : null}
          {prompts.data?.activeLayers.length ? prompts.data.activeLayers.map((layer) => (
            <div key={layer.kind} className="rounded-lg border p-3">
              <div className="flex items-center justify-between gap-3">
                <strong className="text-sm">{label(layer.kind)}</strong>
                <span className="font-mono text-[10px] text-muted-foreground">{layer.version}</span>
              </div>
              <p className="mt-2 whitespace-pre-wrap text-sm text-muted-foreground">{layer.content}</p>
            </div>
          )) : <p className="text-sm text-muted-foreground">No typed prompt layers are active.</p>}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Propose a revision</CardTitle>
          <CardDescription>
            The editor clones the complete active RuntimePolicy and replaces only its prompt program. A baseline digest fence prevents overwriting concurrent policy changes.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <Input aria-label="Proposal title" placeholder="Proposal title" value={title} onChange={(event) => { beginEditing(); setTitle(event.target.value); }} />
            <Input aria-label="Proposal rationale" placeholder="Why this should improve the runtime" value={rationale} onChange={(event) => { beginEditing(); setRationale(event.target.value); }} />
          </div>
          {draft.map((layer, index) => (
            <div key={layer.kind} className="grid gap-3 rounded-lg border p-3 sm:grid-cols-[150px_180px_1fr_auto]">
              <div className="text-sm font-medium">{label(layer.kind)}</div>
              <Input
                aria-label={`${label(layer.kind)} version`}
                value={layer.version}
                onChange={(event) => {
                  beginEditing();
                  setDraft((current) => current.map((item, position) => position === index ? { ...item, version: event.target.value } : item));
                }}
              />
              <Textarea
                aria-label={`${label(layer.kind)} content`}
                value={layer.content}
                onChange={(event) => {
                  beginEditing();
                  setDraft((current) => current.map((item, position) => position === index ? { ...item, content: event.target.value } : item));
                }}
              />
              <Button variant="ghost" size="sm" onClick={() => { beginEditing(); setDraft((current) => current.filter((_, position) => position !== index)); }}>
                Remove
              </Button>
            </div>
          ))}
          <div className="flex flex-wrap gap-2">
            {availableKinds.map((kind) => (
              <Button key={kind} variant="outline" size="sm" onClick={() => {
                beginEditing();
                setDraft((current) => [...current, { kind, version: `${kind}-v1`, content: "" }]);
              }}>
                Add {label(kind)}
              </Button>
            ))}
          </div>
          <Button
            disabled={!prompts.data || !title.trim() || !rationale.trim() || !draft.length || draft.some((layer) => !layer.version.trim() || !layer.content.trim()) || propose.isPending}
            onClick={() => {
              if (!prompts.data) return;
              const frozen = draftBaseline ?? beginPromptDraft(prompts.data);
              propose.mutate({
                title: title.trim(),
                rationale: rationale.trim(),
                ...promptDraftSubmission(frozen, draft),
              }, { onSuccess: () => { setTitle(""); setRationale(""); setDraftBaseline(null); } });
            }}
          >
            {propose.isPending ? "Recording proposal…" : "Record inert proposal"}
          </Button>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Prompt proposal inbox</CardTitle>
          <CardDescription>Recurring optimizer, TTSR, and operator candidates share this governed review queue.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          {prompts.data?.proposals.length ? prompts.data.proposals.map((proposal) => (
            <article key={proposal.id} className="rounded-lg border p-3">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div>
                  <h2 className="text-sm font-semibold">{proposal.title}</h2>
                  <p className="text-xs text-muted-foreground">{proposal.rationale}</p>
                </div>
                <Badge variant="outline">{proposal.status.replace(/_/g, " ")}</Badge>
              </div>
              <p className="mt-2 font-mono text-[10px] text-muted-foreground">
                {proposal.source} · {proposal.candidateDigest?.slice(0, 22) ?? proposal.id}
              </p>
              <div className="mt-3 flex flex-wrap gap-2">
                {proposal.status === "pending_review" && !proposal.verifier ? (
                  <Button size="sm" variant="outline" disabled={verify.isPending} onClick={() => verify.mutate(proposal.id)}>Verify</Button>
                ) : null}
                {proposal.status === "pending_review" && proposal.verifier ? (
                  <Button size="sm" disabled={review.isPending} onClick={() => review.mutate({ deltaId: proposal.id, decision: "approve" })}>Approve review</Button>
                ) : null}
                {proposal.status === "pending_review" ? (
                  <Button size="sm" variant="ghost" disabled={review.isPending} onClick={() => review.mutate({ deltaId: proposal.id, decision: "reject" })}>Reject</Button>
                ) : null}
              </div>
              {proposal.status === "approved_review" ? (
                <p className="mt-3 text-xs text-muted-foreground">Approved but still inert. Activation remains locked until exact held-out evaluation, bounded canary, and rollback evidence are supplied.</p>
              ) : null}
            </article>
          )) : <p className="text-sm text-muted-foreground">No prompt proposals yet.</p>}
        </CardContent>
      </Card>
    </section>
  );
}
