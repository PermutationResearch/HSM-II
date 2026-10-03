"use client";

import { Suspense, useEffect, useMemo } from "react";
import Link from "next/link";
import { useParams, useRouter, useSearchParams } from "next/navigation";
import { MessageSquare } from "lucide-react";
import { AgentInstructionsSkillsPanel } from "@/app/components/console/AgentInstructionsSkillsPanel";
import { AgentScopedMemoryPanel } from "@/app/components/console/AgentScopedMemoryPanel";
import { AgentOperatorChatPanel } from "@/app/components/console/AgentOperatorChatPanel";
import { AgentWorkspacePanel } from "@/app/components/console/AgentWorkspacePanel";
import { AgentRunsPanel } from "@/app/components/console/AgentRunsPanel";
import { AgentComputerPanel } from "@/app/components/console/AgentComputerPanel";
import { CompanyScopeChooser, useCompanyScope } from "@/app/components/console/CompanyScopedRoute";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents } from "@/app/lib/hsm-queries";
import { companyScopedAgentHref } from "@/app/lib/company-scoped-routes";

const UUID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

const TAB_VALUES = [
  "workspace",
  "memory",
  "instructions",
  "dashboard",
  "chat",
  "runs",
  "computer",
] as const;
type AgentTab = (typeof TAB_VALUES)[number];

function routeParam(value: string | string[] | undefined): string {
  return Array.isArray(value) ? value[0] ?? "" : value ?? "";
}

function parseAgentTab(value: string | null): AgentTab {
  if (value === "configuration") return "dashboard";
  return TAB_VALUES.find((tab) => tab === value) ?? "workspace";
}

function humanizeAgentName(name: string): string {
  return name
    .replace(/_/g, " ")
    .split(/\s+/)
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase())
    .join(" ");
}

function AgentDetailFallback() {
  return (
    <div className="space-y-4">
      <Skeleton className="h-10 w-64" />
      <Skeleton className="h-10 w-full max-w-md" />
      <Skeleton className="h-96 w-full rounded-lg" />
    </div>
  );
}

export type ScopedAgentDetailProps = {
  scopedCompanyId?: string;
  scopedCompanySlug?: string;
};

function AgentDetailContent({
  scopedCompanyId,
  scopedCompanySlug,
}: Required<ScopedAgentDetailProps>) {
  const params = useParams<{ agentId?: string | string[] }>();
  const searchParams = useSearchParams();
  const router = useRouter();
  const agentId = routeParam(params.agentId);
  const {
    apiBase,
    companies,
    setPropertiesSelection,
    postgresOk,
  } = useWorkspace();
  const companyId = scopedCompanyId;
  const { data: agents = [], isLoading, error } = useCompanyAgents(apiBase, companyId);

  const validId = useMemo(() => UUID_RE.test(agentId), [agentId]);
  const agent = useMemo(() => agents.find((a) => a.id === agentId), [agents, agentId]);

  const rawTab = searchParams.get("tab");
  const tab = parseAgentTab(rawTab);
  const requestedPath = searchParams.get("path");
  const artifactBefore = searchParams.get("artifact_before");
  const artifactAfter = searchParams.get("artifact_after");

  const setTab = (next: string) => {
    const nextTab = TAB_VALUES.find((candidate) => candidate === next);
    if (!nextTab) return;
    const nextQuery = new URLSearchParams(searchParams.toString());
    nextQuery.set("tab", nextTab);
    router.replace(companyScopedAgentHref(scopedCompanySlug, agentId, nextQuery), { scroll: false });
  };

  useEffect(() => {
    if (!agent) return;
    setPropertiesSelection({
      kind: "agent",
      id: agent.id,
      name: agent.name,
    });
  }, [agent, setPropertiesSelection]);

  useEffect(() => {
    if (searchParams.get("tab") === "configuration" && agentId) {
      const nextQuery = new URLSearchParams(searchParams.toString());
      nextQuery.set("tab", "dashboard");
      router.replace(companyScopedAgentHref(scopedCompanySlug, agentId, nextQuery), { scroll: false });
    }
  }, [agentId, router, searchParams]);

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  if (!validId) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
        Invalid agent id.
      </div>
    );
  }

  if (error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
        {error instanceof Error ? error.message : String(error)}
      </div>
    );
  }

  if (isLoading || !agent) {
    return <AgentDetailFallback />;
  }

  const displayName = humanizeAgentName(agent.name);
  const issueKeyPrefix = (companies.find((c) => c.id === companyId)?.issue_key_prefix ?? "HSM").toUpperCase();

  const statusTone =
    agent.status === "active" || agent.status === "idle"
      ? "secondary"
      : agent.status === "terminated"
        ? "outline"
        : "outline";

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-4 border-b border-admin-border pb-4 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-xl font-semibold tracking-tight text-foreground">{displayName}</h1>
            <MessageSquare className="h-4 w-4 text-muted-foreground" aria-hidden />
            <Badge variant={statusTone} className="font-mono text-[10px] uppercase">
              {agent.status}
            </Badge>
          </div>
          <p className="text-sm text-muted-foreground">
            <span className="font-medium text-foreground/80">{agent.role}</span>
            {agent.title ? (
              <>
                {" "}
                — {agent.title}
              </>
            ) : null}
          </p>
          <p className="font-mono text-[10px] text-muted-foreground">
            Pack folder <span className="text-foreground">{agent.name}</span> · id {agent.id}
          </p>
        </div>
        <div className="flex flex-col items-end gap-2 sm:flex-row sm:items-center">
          <Button type="button" size="sm" variant="secondary" asChild>
            <Link href="/workspace/issues">Assign task</Link>
          </Button>
          <p className="max-w-xs text-right text-xs text-muted-foreground">
            Chat with this agent from the <span className="text-foreground/90">workspace right rail</span> (toggle in the header).
          </p>
        </div>
      </div>

      <Tabs value={tab} onValueChange={setTab} className="w-full">
        <TabsList variant="line" className="w-full min-w-0 flex-wrap justify-start sm:w-auto">
          <TabsTrigger value="workspace">Workspace</TabsTrigger>
          <TabsTrigger value="memory">Memory</TabsTrigger>
          <TabsTrigger value="instructions">Skills</TabsTrigger>
          <TabsTrigger value="dashboard">Overview</TabsTrigger>
          <TabsTrigger value="chat">Chat</TabsTrigger>
          <TabsTrigger value="runs">Runs</TabsTrigger>
          <TabsTrigger value="computer">Computer</TabsTrigger>
        </TabsList>

        <TabsContent value="workspace" className="mt-6 scroll-mt-2 pt-2 sm:mt-8 sm:pt-3">
          <AgentWorkspacePanel
            apiBase={apiBase}
            companyId={companyId}
            agentPackName={agent.name}
            assigneeDisplayName={displayName}
            issueKeyPrefix={issueKeyPrefix}
            initialOpenPath={requestedPath}
            initialArtifactBefore={artifactBefore}
            initialArtifactAfter={artifactAfter}
          />
        </TabsContent>

        <TabsContent value="memory" className="mt-4">
          <AgentScopedMemoryPanel
            apiBase={apiBase}
            companyId={companyId}
            agentId={agent.id}
            postgresOk={postgresOk}
          />
        </TabsContent>

        <TabsContent value="instructions" className="mt-4">
          <AgentInstructionsSkillsPanel
            apiBase={apiBase}
            companyId={companyId}
            agentId={agent.id}
            agentPackName={agent.name}
            onGoWorkspace={() => setTab("workspace")}
          />
        </TabsContent>

        <TabsContent value="dashboard" className="mt-4 space-y-4">
          <Card className="border-admin-border">
            <CardHeader>
              <CardTitle className="text-base">Overview</CardTitle>
              <CardDescription>Status, roster fields, and where to do day-to-day work.</CardDescription>
            </CardHeader>
            <CardContent className="space-y-4 text-sm">
              <div className="grid gap-2 rounded-lg border border-border/80 bg-muted/20 p-3 font-mono text-xs text-muted-foreground sm:grid-cols-2">
                <p>
                  <span className="text-foreground">Role</span> {agent.role}
                </p>
                <p>
                  <span className="text-foreground">Title</span> {agent.title ?? "—"}
                </p>
                <p>
                  <span className="text-foreground">Status</span> {agent.status}
                </p>
                <p>
                  <span className="text-foreground">Monthly budget</span>{" "}
                  {agent.budget_monthly_cents != null ? `${agent.budget_monthly_cents}¢` : "—"}
                </p>
              </div>
              <p className="text-muted-foreground">
                <button
                  type="button"
                  className="text-primary underline-offset-4 hover:underline"
                  onClick={() => setTab("memory")}
                >
                  Memory
                </button>
                ,{" "}
                <button
                  type="button"
                  className="text-primary underline-offset-4 hover:underline"
                  onClick={() => setTab("instructions")}
                >
                  Skills
                </button>
                , and{" "}
                <button
                  type="button"
                  className="text-primary underline-offset-4 hover:underline"
                  onClick={() => setTab("workspace")}
                >
                  Workspace
                </button>{" "}
                cover recall, playbooks, and files.
              </p>
              <Button variant="outline" size="sm" asChild>
                <Link href="/workspace/issues">Open issues</Link>
              </Button>
            </CardContent>
          </Card>

          <Card className="border-admin-border">
            <CardHeader className="pb-2">
              <CardTitle className="text-base">Run policy</CardTitle>
              <CardDescription>Defaults that keep agents task-driven instead of polling forever.</CardDescription>
            </CardHeader>
            <CardContent className="rounded-md border border-admin-border bg-muted/30 p-3 text-sm text-muted-foreground">
              <p className="font-medium text-foreground">Heartbeat: default off</p>
              <p className="mt-2">
                Turn heartbeat on only for agents that must poll systems with no webhook. Prefer long intervals
                (hours). Scheduled work belongs in routines and assignments—not constant heartbeats.
              </p>
            </CardContent>
          </Card>
        </TabsContent>

        <TabsContent value="chat" className="mt-6 scroll-mt-2 pt-2 sm:mt-8 sm:pt-3">
          <AgentOperatorChatPanel
            apiBase={apiBase}
            companyId={companyId}
            agentId={agent.id}
            agentDisplayName={displayName}
          />
        </TabsContent>

        <TabsContent value="runs" className="mt-4">
          <AgentRunsPanel
            apiBase={apiBase}
            companyId={companyId}
            agentId={agent.id}
            companySlug={scopedCompanySlug}
          />
        </TabsContent>

        <TabsContent value="computer" className="mt-4">
          <AgentComputerPanel apiBase={apiBase} companyId={companyId} agentId={agent.id} />
        </TabsContent>
      </Tabs>
    </div>
  );
}

function AgentDetailRouteContent() {
  const params = useParams<{ companySlug?: string | string[]; agentId?: string | string[] }>();
  const searchParams = useSearchParams();
  const companySlug = routeParam(params.companySlug);
  const agentId = routeParam(params.agentId);
  const { company } = useCompanyScope(companySlug || null);
  if (!company) {
    return <CompanyScopeChooser companySlug={companySlug} resource="agents" resourceId={agentId} query={searchParams} />;
  }
  return <AgentDetailContent scopedCompanyId={company.id} scopedCompanySlug={company.slug} />;
}

export default function AgentDetailPage() {
  return (
    <Suspense fallback={<AgentDetailFallback />}>
      <AgentDetailRouteContent />
    </Suspense>
  );
}
