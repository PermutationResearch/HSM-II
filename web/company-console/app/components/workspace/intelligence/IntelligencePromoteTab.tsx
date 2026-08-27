"use client";

import type { Dispatch, SetStateAction } from "react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { TabsContent } from "@/app/components/ui/tabs";
import type { HsmStorePromotion } from "@/app/lib/hsm-api-types";
import { isNumberValue, type JsonValue } from "@/app/lib/json-value";

export type IntelligenceSkillDraft = {
  skill_id: string;
  title: string;
  principle: string;
  role: string;
  task: string;
};

export type IntelligenceBeliefDraft = {
  title: string;
  content: string;
  confidence: string;
  tags: string;
};

export type IntelligenceBulkParseResult = { items: JsonValue[] | null; error: string | null };
type MutationData = { promoted?: number; imported?: number };
type MutationControl<TArg> = {
  isPending: boolean;
  isSuccess: boolean;
  isError: boolean;
  data?: MutationData;
  error: Error | null;
  mutate: (argument: TArg) => void;
};

type IntelligencePromoteTabProps = {
  skillDraft: IntelligenceSkillDraft;
  setSkillDraft: Dispatch<SetStateAction<IntelligenceSkillDraft>>;
  beliefDraft: IntelligenceBeliefDraft;
  setBeliefDraft: Dispatch<SetStateAction<IntelligenceBeliefDraft>>;
  roodbJsonInput: string;
  setRoodbJsonInput: Dispatch<SetStateAction<string>>;
  ladybugJsonInput: string;
  setLadybugJsonInput: Dispatch<SetStateAction<string>>;
  parsedSkillBulk: IntelligenceBulkParseResult;
  parsedBeliefBulk: IntelligenceBulkParseResult;
  skillDraftReady: string;
  beliefDraftReady: string;
  promoteRoodb: MutationControl<unknown[]>;
  importLadybug: MutationControl<unknown[]>;
  rollbackPromotion: MutationControl<string>;
  promotions: HsmStorePromotion[];
  promotionsLoading: boolean;
  confirmingRollback: string | null;
  setConfirmingRollback: Dispatch<SetStateAction<string | null>>;
};

function splitTagList(input: string): string[] {
  return input.split(",").map((tag) => tag.trim()).filter(Boolean);
}

export function IntelligencePromoteTab({
  skillDraft,
  setSkillDraft,
  beliefDraft,
  setBeliefDraft,
  roodbJsonInput,
  setRoodbJsonInput,
  ladybugJsonInput,
  setLadybugJsonInput,
  parsedSkillBulk,
  parsedBeliefBulk,
  skillDraftReady,
  beliefDraftReady,
  promoteRoodb,
  importLadybug,
  rollbackPromotion,
  promotions,
  promotionsLoading,
  confirmingRollback,
  setConfirmingRollback,
}: IntelligencePromoteTabProps) {
  return (
        <TabsContent value="promote" className="space-y-4 pt-2">
          <Card className="pc-panel border-admin-border">
            <CardHeader className="pb-2">
              <CardTitle className="text-base">Publish skills & knowledge</CardTitle>
              <CardDescription>
                Add reusable skills and learned rules so agents can find and use them.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-4 pt-0">
              <div className="rounded border border-admin-border bg-black/10 p-3">
                <p className="text-[11px] font-medium text-foreground/90">Quick start</p>
                <ol className="mt-2 space-y-1 text-[10px] text-muted-foreground">
                  <li>1. Add one skill or belief below.</li>
                  <li>2. Review the preview card before publishing.</li>
                  <li>3. Use bulk JSON only for advanced imports or migrations.</li>
                </ol>
              </div>

              <div className="grid gap-4 lg:grid-cols-2">
                <div className="space-y-3 rounded border border-admin-border p-3">
                  <div>
                    <p className="text-[11px] font-medium text-foreground/90">
                      Add a skill
                    </p>
                    <p className="mt-1 text-[10px] text-muted-foreground">
                      Best for one skill at a time. Required fields are marked.
                    </p>
                  </div>

                  <div className="grid gap-2">
                    <Input
                      className="h-8 border-admin-border bg-black/20 font-mono text-xs"
                      placeholder="Skill ID*"
                      value={skillDraft.skill_id}
                      onChange={(e) => setSkillDraft((prev) => ({ ...prev, skill_id: e.target.value }))}
                    />
                    <Input
                      className="h-8 border-admin-border bg-black/20 text-xs"
                      placeholder="Title*"
                      value={skillDraft.title}
                      onChange={(e) => setSkillDraft((prev) => ({ ...prev, title: e.target.value }))}
                    />
                    <textarea
                      className="min-h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 text-xs text-foreground placeholder:text-muted-foreground"
                      placeholder="Principle*"
                      value={skillDraft.principle}
                      onChange={(e) => setSkillDraft((prev) => ({ ...prev, principle: e.target.value }))}
                    />
                    <div className="grid gap-2 sm:grid-cols-2">
                      <Input
                        className="h-8 border-admin-border bg-black/20 text-xs"
                        placeholder="Role (optional)"
                        value={skillDraft.role}
                        onChange={(e) => setSkillDraft((prev) => ({ ...prev, role: e.target.value }))}
                      />
                      <Input
                        className="h-8 border-admin-border bg-black/20 text-xs"
                        placeholder="Task (optional)"
                        value={skillDraft.task}
                        onChange={(e) => setSkillDraft((prev) => ({ ...prev, task: e.target.value }))}
                      />
                    </div>
                  </div>

                  <div className="rounded border border-admin-border bg-black/10 p-3">
                    <p className="text-[10px] font-medium text-foreground/90">Preview</p>
                    {skillDraftReady ? (
                      <div className="mt-2 space-y-1 text-[10px]">
                        <p className="font-medium text-foreground">{skillDraft.title}</p>
                        <p className="font-mono text-muted-foreground">{skillDraft.skill_id}</p>
                        <p className="line-clamp-3 text-muted-foreground">{skillDraft.principle}</p>
                      </div>
                    ) : (
                      <p className="mt-2 text-[10px] text-muted-foreground">
                        Add a skill ID, title, and principle to preview what will be published.
                      </p>
                    )}
                  </div>

                  <div className="flex items-center gap-2">
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={promoteRoodb.isPending || !skillDraftReady}
                      onClick={() =>
                        promoteRoodb.mutate([
                          {
                            skill_id: skillDraft.skill_id.trim(),
                            title: skillDraft.title.trim(),
                            principle: skillDraft.principle.trim(),
                            role: skillDraft.role.trim() || undefined,
                            task: skillDraft.task.trim() || undefined,
                          },
                        ])
                      }
                    >
                      {promoteRoodb.isPending ? "Publishing…" : "Publish skill"}
                    </Button>
                    {promoteRoodb.isSuccess && (
                      <p className="text-[10px] text-green-400">
                        Promoted {isNumberValue(promoteRoodb.data?.promoted) ? promoteRoodb.data.promoted : "?"} skill(s).
                      </p>
                    )}
                  </div>
                  {promoteRoodb.isError && (
                    <p className="text-[10px] text-destructive">
                      {promoteRoodb.error instanceof Error ? promoteRoodb.error.message : "Promotion failed"}
                    </p>
                  )}

                  <details className="rounded border border-admin-border bg-black/10 p-3">
                    <summary className="cursor-pointer text-[10px] font-medium text-foreground/90">
                      Advanced: bulk JSON import
                    </summary>
                    <div className="mt-3 space-y-2">
                      <textarea
                        className="h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 font-mono text-[10px] text-foreground/90 placeholder:text-muted-foreground"
                        placeholder={'[\n  { "skill_id": "retry-backoff", "title": "Retry with backoff", "principle": "When a tool call times out..." }\n]'}
                        value={roodbJsonInput}
                        onChange={(e) => {
                          setRoodbJsonInput(e.target.value);
                        }}
                      />
                      {parsedSkillBulk.error ? (
                        <p className="text-[10px] text-destructive">{parsedSkillBulk.error}</p>
                      ) : parsedSkillBulk.items ? (
                        <p className="text-[10px] text-muted-foreground">
                          Ready to import {parsedSkillBulk.items.length} item(s).
                        </p>
                      ) : null}
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-7 border-admin-border text-[10px]"
                        disabled={promoteRoodb.isPending || !parsedSkillBulk.items?.length}
                        onClick={() => promoteRoodb.mutate(parsedSkillBulk.items ?? [])}
                      >
                        {promoteRoodb.isPending ? "Publishing…" : "Publish bulk skills"}
                      </Button>
                    </div>
                  </details>
                </div>

                <div className="space-y-3 rounded border border-admin-border p-3">
                  <div>
                    <p className="text-[11px] font-medium text-foreground/90">
                      Add a learned rule
                    </p>
                    <p className="mt-1 text-[10px] text-muted-foreground">
                      An insight, policy, or rule agents should follow.
                    </p>
                  </div>

                  <div className="grid gap-2">
                    <Input
                      className="h-8 border-admin-border bg-black/20 text-xs"
                      placeholder="Title (optional)"
                      value={beliefDraft.title}
                      onChange={(e) => setBeliefDraft((prev) => ({ ...prev, title: e.target.value }))}
                    />
                    <textarea
                      className="min-h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 text-xs text-foreground placeholder:text-muted-foreground"
                      placeholder="Belief or learned rule*"
                      value={beliefDraft.content}
                      onChange={(e) => setBeliefDraft((prev) => ({ ...prev, content: e.target.value }))}
                    />
                    <div className="grid gap-2 sm:grid-cols-2">
                      <Input
                        className="h-8 border-admin-border bg-black/20 text-xs"
                        placeholder="Confidence"
                        value={beliefDraft.confidence}
                        onChange={(e) => setBeliefDraft((prev) => ({ ...prev, confidence: e.target.value }))}
                      />
                      <Input
                        className="h-8 border-admin-border bg-black/20 text-xs"
                        placeholder="Tags (comma-separated)"
                        value={beliefDraft.tags}
                        onChange={(e) => setBeliefDraft((prev) => ({ ...prev, tags: e.target.value }))}
                      />
                    </div>
                  </div>

                  <div className="rounded border border-admin-border bg-black/10 p-3">
                    <p className="text-[10px] font-medium text-foreground/90">Preview</p>
                    {beliefDraftReady ? (
                      <div className="mt-2 space-y-1 text-[10px]">
                        <p className="font-medium text-foreground">
                          {beliefDraft.title.trim() || "Untitled belief"}
                        </p>
                        <p className="line-clamp-3 text-muted-foreground">{beliefDraft.content}</p>
                        <p className="font-mono text-muted-foreground">
                          tags: {splitTagList(beliefDraft.tags).join(", ") || "none"}
                        </p>
                      </div>
                    ) : (
                      <p className="mt-2 text-[10px] text-muted-foreground">
                        Add belief content to preview what will be published.
                      </p>
                    )}
                  </div>

                  <div className="flex items-center gap-2">
                    <Button
                      size="sm"
                      variant="outline"
                      className="h-7 border-admin-border text-[10px]"
                      disabled={importLadybug.isPending || !beliefDraftReady}
                      onClick={() =>
                        importLadybug.mutate([
                          {
                            title: beliefDraft.title.trim() || undefined,
                            content: beliefDraft.content.trim(),
                            confidence: Number.parseFloat(beliefDraft.confidence) || 0.8,
                            tags: splitTagList(beliefDraft.tags),
                          },
                        ])
                      }
                    >
                      {importLadybug.isPending ? "Publishing…" : "Publish belief"}
                    </Button>
                    {importLadybug.isSuccess && (
                      <p className="text-[10px] text-green-400">
                        Imported {isNumberValue(importLadybug.data?.imported) ? importLadybug.data.imported : "?"} belief(s).
                      </p>
                    )}
                  </div>
                  {importLadybug.isError && (
                    <p className="text-[10px] text-destructive">
                      {importLadybug.error instanceof Error ? importLadybug.error.message : "Import failed"}
                    </p>
                  )}

                  <details className="rounded border border-admin-border bg-black/10 p-3">
                    <summary className="cursor-pointer text-[10px] font-medium text-foreground/90">
                      Advanced: bulk JSON import
                    </summary>
                    <div className="mt-3 space-y-2">
                      <textarea
                        className="h-24 w-full resize-y rounded border border-admin-border bg-black/20 p-2 font-mono text-[10px] text-foreground/90 placeholder:text-muted-foreground"
                        placeholder={'[\n  { "content": "When formatting fails, validate XML before retry.", "confidence": 0.85, "tags": ["skill"] }\n]'}
                        value={ladybugJsonInput}
                        onChange={(e) => {
                          setLadybugJsonInput(e.target.value);
                        }}
                      />
                      {parsedBeliefBulk.error ? (
                        <p className="text-[10px] text-destructive">{parsedBeliefBulk.error}</p>
                      ) : parsedBeliefBulk.items ? (
                        <p className="text-[10px] text-muted-foreground">
                          Ready to import {parsedBeliefBulk.items.length} item(s).
                        </p>
                      ) : null}
                      <Button
                        size="sm"
                        variant="outline"
                        className="h-7 border-admin-border text-[10px]"
                        disabled={importLadybug.isPending || !parsedBeliefBulk.items?.length}
                        onClick={() => importLadybug.mutate(parsedBeliefBulk.items ?? [])}
                      >
                        {importLadybug.isPending ? "Publishing…" : "Publish bulk beliefs"}
                      </Button>
                    </div>
                  </details>
                </div>
              </div>

              <div>
                <p className="mb-1 text-[11px] font-medium text-foreground/90">Published items</p>
                <ScrollArea className="h-[min(28vh,240px)]">
                  <div className="min-w-[600px]">
                    <div className="pc-table-header grid-cols-[100px_80px_1fr_80px_100px_80px]">
                      <span>When</span><span>Source</span><span>Source ID</span><span>Status</span><span>By</span><span />
                    </div>
                    {promotionsLoading ? (
                      Array.from({ length: 3 }).map((_, i) => (
                        <div key={i} className="flex gap-2 border-b border-admin-border px-3 py-3"><Skeleton className="h-4 w-24" /><Skeleton className="h-4 flex-1" /></div>
                      ))
                    ) : promotions.length === 0 ? (
                      <div className="px-4 py-4">
                        <p className="text-[11px] text-muted-foreground">No published items yet.</p>
                        <p className="mt-1 text-[10px] text-muted-foreground/70">
                          Publish a skill or rule above to make it available to agents.
                        </p>
                      </div>
                    ) : (
                      promotions.map((p) => (
                        <div key={p.id} className="pc-table-row grid grid-cols-[100px_80px_1fr_80px_100px_80px] gap-2 border-b border-admin-border">
                          <span className="truncate font-mono text-[10px] text-muted-foreground" title={p.created_at}>{p.created_at.slice(0, 10)}</span>
                          <span><Badge variant={p.source_store === "roodb" ? "secondary" : "outline"} className="text-[9px]">{p.source_store === "roodb" ? "vault" : "local"}</Badge></span>
                          <span className="truncate font-mono text-[10px] text-muted-foreground" title={p.source_id}>{p.source_id}</span>
                          <span><Badge variant={p.status === "promoted" ? "default" : "destructive"} className="text-[9px]">{p.status}</Badge></span>
                          <span className="truncate text-[10px] text-muted-foreground">{p.promoted_by}</span>
                          <span>
                            {p.status === "promoted" && (
                              confirmingRollback === p.id ? (
                                <span className="flex gap-1">
                                  <Button size="sm" variant="destructive" className="h-6 text-[9px]" disabled={rollbackPromotion.isPending} onClick={() => { rollbackPromotion.mutate(p.id); setConfirmingRollback(null); }}>
                                    Confirm
                                  </Button>
                                  <Button size="sm" variant="ghost" className="h-6 text-[9px]" onClick={() => setConfirmingRollback(null)}>No</Button>
                                </span>
                              ) : (
                                <Button size="sm" variant="outline" className="h-6 border-admin-border text-[9px]" disabled={rollbackPromotion.isPending} onClick={() => setConfirmingRollback(p.id)}>
                                  Rollback
                                </Button>
                              )
                            )}
                          </span>
                        </div>
                      ))
                    )}
                  </div>
                </ScrollArea>
              </div>
            </CardContent>
          </Card>
        </TabsContent>
  );
}
