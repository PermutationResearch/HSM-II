"use client";

import { useEffect, useMemo, useState } from "react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { handoffAgentSession } from "@/app/lib/agent-session-handoff";
import { useCompanyAgents } from "@/app/lib/hsm-queries";
import type { JsonValue } from "@/app/lib/json-value";
import {
  effectLabel,
  parseArgsText,
  parseCallOutcome,
  parseCheckReport,
  repairRequestText,
  requestedTaskId,
  useCallWorld,
  useDecideWorldDefinition,
  useRequestWorldCapability,
  useRetireWorldHead,
  useRollbackWorldHead,
  useWorldEvents,
  useWorldOverview,
  useWorldState,
  useWorldVersions,
  worldEventLabel,
  WorldRequestError,
  type WorldCallOutcome,
  type WorldCheckReport,
  type WorldDefinition,
  type WorldEffect,
  type WorldVersion,
} from "@/app/lib/living-world";

type Builder = { id: string; name: string };

function EffectBadge({ effect }: { effect: WorldEffect }) {
  return (
    <Badge variant={effect === "writes_state" ? "destructive" : effect === "reads_state" ? "secondary" : "outline"}>
      {effectLabel(effect)}
    </Badge>
  );
}

function Code({ children }: { children: string }) {
  return (
    <pre className="max-h-80 overflow-auto rounded-md border bg-muted/40 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap">
      {children}
    </pre>
  );
}

function json(value: JsonValue | undefined): string {
  return value === undefined ? "nil" : JSON.stringify(value);
}

function CheckReportView({ report }: { report: WorldCheckReport }) {
  return (
    <div className="space-y-2 text-sm">
      {report.issues.length ? (
        <ul className="list-disc space-y-1 pl-5 text-destructive">
          {report.issues.map((issue, index) => (
            <li key={`${issue.code}-${index}`}>{issue.message}</li>
          ))}
        </ul>
      ) : (
        <p className="text-muted-foreground">
          All {report.examples.length} example{report.examples.length === 1 ? "" : "s"} pass
          {report.dependents.length ? `, and so do the examples of ${report.dependents.join(", ")}` : ""}.
        </p>
      )}
      {report.replacesExisting ? (
        <p className="text-muted-foreground">Accepting it replaces the current version.</p>
      ) : null}
    </div>
  );
}

function refusalReport(error: Error | null): WorldCheckReport | null {
  if (!(error instanceof WorldRequestError) || !error.body.check_report) return null;
  return parseCheckReport(error.body.check_report);
}

/** Starts an agent on a world request and opens its chat on the right. */
function useStartBuilder(apiBase: string, companyId: string, builder: Builder | null) {
  const { setPropertiesSelection } = useWorkspace();
  const request = useRequestWorldCapability(apiBase, companyId);
  const [started, setStarted] = useState<string | null>(null);
  const start = (intent: string) => {
    if (!builder) return;
    request.mutate(
      { intent },
      {
        onSuccess: (body) => {
          const taskId = requestedTaskId(body);
          if (!taskId) return;
          handoffAgentSession({
            companyId,
            persona: builder.name,
            taskId,
            notes: [{ at: new Date().toISOString(), actor: "operator", text: intent }],
          });
          setPropertiesSelection({ kind: "agent", id: builder.id, name: builder.name });
          setStarted(taskId);
        },
      },
    );
  };
  return { start, started, request };
}

function AskCard({ apiBase, companyId, builder, builders, onBuilder }: {
  apiBase: string;
  companyId: string;
  builder: Builder | null;
  builders: Builder[];
  onBuilder: (name: string) => void;
}) {
  const [intent, setIntent] = useState("");
  const { start, started, request } = useStartBuilder(apiBase, companyId, builder);
  return (
    <Card>
      <CardHeader>
        <CardTitle>Ask for a capability</CardTitle>
        <CardDescription>
          Say what the company needs in plain words. An agent writes it as small definitions with worked examples;
          you decide below before anything runs.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <Textarea
          aria-label="Capability request"
          placeholder="e.g. Keep a running total of sales per region, and tell me which region is behind its monthly target."
          value={intent}
          onChange={(event) => setIntent(event.target.value)}
          rows={3}
        />
        <div className="flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 text-sm text-muted-foreground">
            Agent
            <select
              aria-label="Agent that builds it"
              className="h-9 rounded-md border bg-background px-2 text-sm text-foreground"
              value={builder?.name ?? ""}
              onChange={(event) => onBuilder(event.target.value)}
            >
              {builders.map((agent) => (
                <option key={agent.id} value={agent.name}>{agent.name}</option>
              ))}
            </select>
          </label>
          <Button
            disabled={!intent.trim() || !builder || request.isPending}
            onClick={() => start(intent.trim())}
          >
            {request.isPending ? "Starting…" : "Ask"}
          </Button>
        </div>
        {!builders.length ? (
          <p className="text-sm text-muted-foreground">Hire an agent first; the world is built by your team.</p>
        ) : null}
        {request.error ? <p className="text-sm text-destructive">{request.error.message}</p> : null}
        {started ? (
          <p className="text-sm text-muted-foreground">
            {builder?.name} has the request in chat (task {started.slice(0, 8)}). Send it from the chat panel to start;
            proposals appear under “Awaiting your decision”.
          </p>
        ) : null}
      </CardContent>
    </Card>
  );
}

function ProposalCard({ apiBase, companyId, version }: { apiBase: string; companyId: string; version: WorldVersion }) {
  const decide = useDecideWorldDefinition(apiBase, companyId);
  const [note, setNote] = useState("");
  const refused = refusalReport(decide.error);
  return (
    <div className="space-y-3 rounded-lg border p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <strong className="font-mono text-sm">{version.name}</strong>
          <span className="text-xs text-muted-foreground">v{version.version}</span>
          <EffectBadge effect={version.effect} />
          {version.repairsVersionId ? <Badge variant="outline">Repair</Badge> : null}
        </div>
        <span className="text-xs text-muted-foreground">
          Proposed by {version.proposedBy} ({version.proposedByKind}) · {new Date(version.proposedAt).toLocaleString()}
        </span>
      </div>
      {version.intent ? <p className="text-sm">Asked for: “{version.intent}”</p> : null}
      {version.doc ? <p className="text-sm text-muted-foreground">{version.doc}</p> : null}
      <Code>{version.source}</Code>
      <details className="text-sm">
        <summary className="cursor-pointer text-muted-foreground">Examples ({version.examples.length})</summary>
        <Code>{version.examples.map((example) => JSON.stringify(example)).join("\n")}</Code>
      </details>
      <CheckReportView report={version.checkReport} />
      {version.effect === "writes_state" ? (
        <p className="text-sm text-muted-foreground">
          This changes saved company data whenever it runs. If you proposed it yourself, someone else must accept it.
        </p>
      ) : null}
      <div className="flex flex-wrap items-center gap-2">
        <Input
          aria-label={`Decision note for ${version.name}`}
          placeholder="Note (optional)"
          className="max-w-sm"
          value={note}
          onChange={(event) => setNote(event.target.value)}
        />
        <Button
          size="sm"
          disabled={decide.isPending}
          onClick={() => decide.mutate({ versionId: version.id, decision: "accept", note })}
        >
          Accept
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={decide.isPending}
          onClick={() => decide.mutate({ versionId: version.id, decision: "reject", note })}
        >
          Reject
        </Button>
      </div>
      {decide.error ? <p className="text-sm text-destructive">{decide.error.message}</p> : null}
      {refused ? <CheckReportView report={refused} /> : null}
    </div>
  );
}

function RunPanel({ apiBase, companyId, definition, onRepair }: {
  apiBase: string;
  companyId: string;
  definition: WorldDefinition;
  onRepair: (outcome: WorldCallOutcome, args: JsonValue[]) => void;
}) {
  const call = useCallWorld(apiBase, companyId);
  const [argsText, setArgsText] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const [lastArgs, setLastArgs] = useState<JsonValue[]>([]);
  const outcome = call.data ? parseCallOutcome(call.data) : null;
  const signature = [...definition.params, ...(definition.restParam ? [`& ${definition.restParam}`] : [])].join(" ");
  return (
    <div className="space-y-2 rounded-md border p-3">
      <p className="text-xs text-muted-foreground">
        Run it now — no model involved. Arguments as a JSON list, one per parameter: [{signature}]
      </p>
      <div className="flex flex-wrap gap-2">
        <Input
          aria-label={`Arguments for ${definition.name}`}
          className="max-w-xl font-mono text-xs"
          placeholder={definition.params.length ? "[ … ]" : "[]"}
          value={argsText}
          onChange={(event) => setArgsText(event.target.value)}
        />
        <Button
          size="sm"
          variant="secondary"
          disabled={call.isPending}
          onClick={() => {
            const parsed = parseArgsText(argsText);
            if (!parsed.ok) {
              setInputError(parsed.error);
              return;
            }
            setInputError(null);
            setLastArgs(parsed.args);
            call.mutate({ name: definition.name, args: parsed.args });
          }}
        >
          Run
        </Button>
      </div>
      {inputError ? <p className="text-sm text-destructive">{inputError}</p> : null}
      {call.error ? <p className="text-sm text-destructive">{call.error.message}</p> : null}
      {outcome?.ok ? (
        <div className="space-y-1 text-sm">
          <Code>{json(outcome.value)}</Code>
          <p className="text-xs text-muted-foreground">
            {outcome.fuelUsed} steps
            {outcome.writes.length ? ` · saved ${outcome.writes.map((write) => write.key).join(", ")}` : ""}
          </p>
        </div>
      ) : null}
      {outcome && !outcome.ok ? (
        <div className="space-y-2 text-sm">
          <p className="text-destructive">
            {outcome.errorKind ? `${outcome.errorKind}: ` : ""}{outcome.errorMessage}
            {outcome.errorStack.length ? ` (in ${outcome.errorStack.join(" ← ")})` : ""}
          </p>
          <p className="text-xs text-muted-foreground">Nothing was saved. The failure is recorded so it can be repaired.</p>
          <Button size="sm" variant="outline" onClick={() => onRepair(outcome, lastArgs)}>
            Ask an agent to repair it
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function HistoryPanel({ apiBase, companyId, definition }: { apiBase: string; companyId: string; definition: WorldDefinition }) {
  const versions = useWorldVersions(apiBase, companyId, { name: definition.name });
  const rollback = useRollbackWorldHead(apiBase, companyId);
  const retire = useRetireWorldHead(apiBase, companyId);
  const refused = refusalReport(rollback.error);
  return (
    <div className="space-y-2 text-sm">
      <ul className="space-y-1">
        {(versions.data ?? []).map((version) => (
          <li key={version.id} className="flex flex-wrap items-center gap-2">
            <span className="font-mono text-xs">v{version.version}</span>
            <Badge variant="outline">{version.status.replace("_", " ")}</Badge>
            <span className="text-xs text-muted-foreground">
              {version.proposedBy}
              {version.decidedBy ? ` · decided by ${version.decidedBy}` : ""}
            </span>
            {version.id === definition.versionId ? <Badge>current</Badge> : null}
            {version.status === "accepted" && version.id !== definition.versionId ? (
              <Button
                size="xs"
                variant="outline"
                disabled={rollback.isPending}
                onClick={() => rollback.mutate({ name: definition.name, versionId: version.id })}
              >
                Go back to this version
              </Button>
            ) : null}
          </li>
        ))}
      </ul>
      {rollback.error ? <p className="text-destructive">{rollback.error.message}</p> : null}
      {refused ? <CheckReportView report={refused} /> : null}
      <Button
        size="xs"
        variant="ghost"
        disabled={retire.isPending || definition.calledBy.length > 0}
        title={definition.calledBy.length ? `Used by ${definition.calledBy.join(", ")}` : undefined}
        onClick={() => retire.mutate({ name: definition.name })}
      >
        Retire {definition.name}
      </Button>
      {retire.error ? <p className="text-destructive">{retire.error.message}</p> : null}
    </div>
  );
}

function DefinitionRow({ apiBase, companyId, definition, onRepair }: {
  apiBase: string;
  companyId: string;
  definition: WorldDefinition;
  onRepair: (outcome: WorldCallOutcome, args: JsonValue[]) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details className="rounded-lg border p-3" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary className="flex cursor-pointer flex-wrap items-center gap-2">
        <strong className="font-mono text-sm">{definition.name}</strong>
        <span className="font-mono text-xs text-muted-foreground">
          [{[...definition.params, ...(definition.restParam ? [`& ${definition.restParam}`] : [])].join(" ")}]
        </span>
        <EffectBadge effect={definition.effect} />
        <span className="text-xs text-muted-foreground">v{definition.version}</span>
        {definition.doc ? <span className="text-sm text-muted-foreground">— {definition.doc}</span> : null}
      </summary>
      {open ? (
        <div className="mt-3 space-y-3">
          <Code>{definition.source}</Code>
          <p className="text-xs text-muted-foreground">
            {definition.calls.length ? `Uses ${definition.calls.join(", ")}. ` : ""}
            {definition.calledBy.length ? `Used by ${definition.calledBy.join(", ")}.` : "Nothing else uses it yet."}
          </p>
          <RunPanel apiBase={apiBase} companyId={companyId} definition={definition} onRepair={onRepair} />
          <HistoryPanel apiBase={apiBase} companyId={companyId} definition={definition} />
        </div>
      ) : null}
    </details>
  );
}

function StateCard({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const [prefix, setPrefix] = useState("");
  const state = useWorldState(apiBase, companyId, prefix);
  return (
    <Card>
      <CardHeader>
        <CardTitle>Saved data</CardTitle>
        <CardDescription>What definitions have stored. Only accepted definitions change it.</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <Input
          aria-label="Filter saved data by key prefix"
          placeholder="Key starts with…"
          className="max-w-xs"
          value={prefix}
          onChange={(event) => setPrefix(event.target.value)}
        />
        {state.error ? <p className="text-sm text-destructive">{state.error.message}</p> : null}
        {state.data?.length ? (
          <table className="w-full text-left text-sm">
            <thead className="text-xs text-muted-foreground">
              <tr><th className="py-1 pr-3">Key</th><th className="py-1 pr-3">Value</th><th className="py-1">Changed</th></tr>
            </thead>
            <tbody>
              {state.data.map((entry) => (
                <tr key={entry.key} className="border-t align-top">
                  <td className="py-1 pr-3 font-mono text-xs">{entry.key}</td>
                  <td className="max-w-md truncate py-1 pr-3 font-mono text-xs" title={JSON.stringify(entry.value)}>
                    {JSON.stringify(entry.value)}
                  </td>
                  <td className="py-1 text-xs text-muted-foreground">
                    {entry.updatedBy} · {new Date(entry.updatedAt).toLocaleString()}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="text-sm text-muted-foreground">{state.isLoading ? "Loading…" : "Nothing saved yet."}</p>
        )}
      </CardContent>
    </Card>
  );
}

function LedgerCard({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const events = useWorldEvents(apiBase, companyId);
  return (
    <Card>
      <CardHeader>
        <CardTitle>Ledger</CardTitle>
        <CardDescription>Every request, proposal, decision and run. Append-only.</CardDescription>
      </CardHeader>
      <CardContent>
        {events.error ? <p className="text-sm text-destructive">{events.error.message}</p> : null}
        <ul className="space-y-1 text-sm">
          {(events.data ?? []).map((event) => (
            <li key={event.id} className="flex flex-wrap gap-2">
              <span className="text-xs text-muted-foreground">{new Date(event.createdAt).toLocaleString()}</span>
              <span>{event.actor}</span>
              <span className={event.kind === "call_failed" ? "text-destructive" : "text-muted-foreground"}>
                {worldEventLabel(event.kind)}
              </span>
              <span className="font-mono text-xs">{event.name}</span>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  );
}

export default function LivingWorldPage() {
  const { apiBase, companyId } = useWorkspace();
  const overview = useWorldOverview(apiBase, companyId);
  const pending = useWorldVersions(apiBase, companyId, { status: "pending_review" });
  const agents = useCompanyAgents(apiBase, companyId);
  const builders = useMemo<Builder[]>(
    () => (agents.data ?? [])
      .filter((agent) => agent.status.toLowerCase() !== "terminated")
      .sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.name.localeCompare(b.name))
      .map((agent) => ({ id: agent.id, name: agent.name })),
    [agents.data],
  );
  const [builderName, setBuilderName] = useState("");
  useEffect(() => {
    if (builders.length && !builders.some((agent) => agent.name === builderName)) setBuilderName(builders[0].name);
  }, [builders, builderName]);
  const builder = builders.find((agent) => agent.name === builderName) ?? null;
  const repair = useStartBuilder(apiBase, companyId ?? "", builder);

  if (!companyId) {
    return <p className="p-6 text-sm text-muted-foreground">Select a company to see its world.</p>;
  }
  const definitions = overview.data?.definitions ?? [];

  return (
    <section className="space-y-5 p-4 sm:p-6" aria-labelledby="living-world-title">
      <header className="space-y-1">
        <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-muted-foreground">Build the product in the product</p>
        <h1 id="living-world-title" className="text-2xl font-semibold tracking-tight">World</h1>
        <p className="max-w-3xl text-sm text-muted-foreground">
          The behaviour your company has added by asking. Agents propose; you decide; accepted definitions and their
          data stay here and run with no model in the loop. Each new request builds on what exists.
        </p>
      </header>

      <AskCard
        apiBase={apiBase}
        companyId={companyId}
        builder={builder}
        builders={builders}
        onBuilder={setBuilderName}
      />
      {repair.request.error ? <p className="text-sm text-destructive">{repair.request.error.message}</p> : null}
      {repair.started ? (
        <p className="text-sm text-muted-foreground">
          {builder?.name} has the repair in chat. Send it from the chat panel to start.
        </p>
      ) : null}

      <Card>
        <CardHeader>
          <CardTitle>Awaiting your decision</CardTitle>
          <CardDescription>
            Each proposal has already passed its own examples and every example of what depends on it. Accepting it
            is checked again against the world as it is now.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          {pending.error ? <p className="text-sm text-destructive">{pending.error.message}</p> : null}
          {pending.data?.length ? (
            pending.data.map((version) => (
              <ProposalCard key={version.id} apiBase={apiBase} companyId={companyId} version={version} />
            ))
          ) : (
            <p className="text-sm text-muted-foreground">{pending.isLoading ? "Loading…" : "Nothing to decide."}</p>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Definitions</CardTitle>
          <CardDescription>
            {overview.data
              ? `${definitions.length} accepted · ${overview.data.stateKeys} saved value${overview.data.stateKeys === 1 ? "" : "s"}`
              : "What the world can do now."}
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-2">
          {overview.error ? <p className="text-sm text-destructive">{overview.error.message}</p> : null}
          {definitions.length ? (
            definitions.map((definition) => (
              <DefinitionRow
                key={definition.name}
                apiBase={apiBase}
                companyId={companyId}
                definition={definition}
                onRepair={(outcome, args) => repair.start(repairRequestText(definition.name, outcome, args))}
              />
            ))
          ) : (
            <p className="text-sm text-muted-foreground">
              {overview.isLoading ? "Loading…" : "Nothing yet. Ask for a capability above."}
            </p>
          )}
        </CardContent>
      </Card>

      <StateCard apiBase={apiBase} companyId={companyId} />
      <LedgerCard apiBase={apiBase} companyId={companyId} />
    </section>
  );
}
