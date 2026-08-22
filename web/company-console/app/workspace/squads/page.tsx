"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import { Network, Plus, Route, Users } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { useCompanyAgents } from "@/app/lib/hsm-queries";

type SquadMember = {
  id: string;
  member_agent_id?: string | null;
  member_ref: string;
  role: string;
  routing_weight: number;
  status: string;
  agent_name?: string | null;
  agent_role?: string | null;
};

type Squad = {
  id: string;
  slug: string;
  name: string;
  description: string;
  leader_agent_id?: string | null;
  leader_name?: string | null;
  status: string;
  member_count: number;
  members: SquadMember[];
};

type SquadResponse = {
  squads?: Squad[];
  error?: string;
};

type RouteResponse = {
  decision?: {
    member_agent_id?: string | null;
    member_ref?: string;
    agent_name?: string | null;
    role?: string;
    routing_score?: number;
  };
  error?: string;
};

function slugify(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

export default function WorkspaceSquadsPage() {
  const { apiBase, companyId } = useWorkspace();
  const agentsQuery = useCompanyAgents(apiBase, companyId);
  const agents = agentsQuery.data ?? [];
  const [squads, setSquads] = useState<Squad[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [name, setName] = useState("Frontend Squad");
  const [description, setDescription] = useState("Routes UI, product, and integration work to the right agent.");
  const [leaderAgentId, setLeaderAgentId] = useState("");
  const [memberAgentId, setMemberAgentId] = useState("");
  const [memberRole, setMemberRole] = useState("implementer");
  const [routeText, setRouteText] = useState("Fix the workspace UI and verify the route with evidence.");

  const slug = useMemo(() => slugify(name) || "agent-squad", [name]);

  const loadSquads = useCallback(async () => {
    if (!companyId) return;
    setLoading(true);
    setError(null);
    try {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/squads`), {
        cache: "no-store",
      });
      // SAFETY: this GET response is owned by the squads route and is consumed only through SquadResponse fields below.
      const json = (await res.json().catch(() => ({}))) as SquadResponse;
      if (!res.ok) throw new Error(json.error ?? `squads ${res.status}`);
      setSquads(Array.isArray(json.squads) ? json.squads : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    void loadSquads();
  }, [loadSquads]);

  useEffect(() => {
    if (!leaderAgentId && agents[0]?.id) setLeaderAgentId(agents[0].id);
    if (!memberAgentId && agents[0]?.id) setMemberAgentId(agents[0].id);
  }, [agents, leaderAgentId, memberAgentId]);

  const createSquad = useCallback(async () => {
    if (!companyId) {
      setError("Select a company first.");
      return;
    }
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/squads`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          slug,
          name,
          description,
          leaderAgentId: leaderAgentId || undefined,
          routingPolicy: { mode: "stable-leader-routing", receipt: "squad_stable_routing" },
        }),
      });
      // SAFETY: the create-squad route returns the optional squad_id/error envelope used by this branch.
      const json = (await res.json().catch(() => ({}))) as { squad_id?: string; error?: string };
      if (!res.ok) throw new Error(json.error ?? `create squad ${res.status}`);
      if (json.squad_id && memberAgentId) {
        const memberRes = await fetch(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/squads/${json.squad_id}/members`),
          {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ memberAgentId, role: memberRole, routingWeight: 100 }),
          },
        );
        // SAFETY: the add-member route exposes only an optional error message for this response.
        const memberJson = (await memberRes.json().catch(() => ({}))) as { error?: string };
        if (!memberRes.ok) throw new Error(memberJson.error ?? `add member ${memberRes.status}`);
      }
      setMessage("Squad saved and routing receipt created.");
      await loadSquads();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [apiBase, companyId, description, leaderAgentId, loadSquads, memberAgentId, memberRole, name, slug]);

  const testRoute = useCallback(
    async (squadId: string) => {
      if (!companyId) return;
      setBusy(true);
      setError(null);
      setMessage(null);
      try {
        const res = await fetch(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/squads/${squadId}/route`),
          {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              title: routeText,
              requiredSkills: ["ui", "typescript", "verification"],
              riskLevel: "medium",
            }),
          },
        );
        // SAFETY: this route response is owned by the squad router and matches RouteResponse's decision envelope.
        const json = (await res.json().catch(() => ({}))) as RouteResponse;
        if (!res.ok) throw new Error(json.error ?? `route squad ${res.status}`);
        const picked = json.decision?.agent_name || json.decision?.member_ref || "leader";
        setMessage(`Routed to ${picked} with score ${json.decision?.routing_score ?? 0}.`);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [apiBase, companyId, routeText],
  );

  return (
    <div className="space-y-5">
      <div>
        <p className="pc-page-eyebrow">Routing</p>
        <h1 className="pc-page-title">Squads</h1>
        <p className="pc-page-desc">
          Group agents under a leader, keep routing stable, and create receipts when work is delegated.
        </p>
      </div>

      <section className="rounded-xl border border-admin-border bg-admin-card/70 p-4">
        <div className="flex items-center gap-2">
          <Users className="size-4 text-[#79b8ff]" aria-hidden />
          <h2 className="text-sm font-semibold text-foreground">Create squad</h2>
        </div>
        <div className="mt-4 grid gap-3 md:grid-cols-2">
          <label className="space-y-1 text-xs text-muted-foreground">
            Name
            <input
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <label className="space-y-1 text-xs text-muted-foreground">
            Slug
            <input
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 font-mono text-sm text-foreground outline-none"
              value={slug}
              readOnly
            />
          </label>
          <label className="space-y-1 text-xs text-muted-foreground md:col-span-2">
            Description
            <input
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
              value={description}
              onChange={(event) => setDescription(event.target.value)}
            />
          </label>
          <label className="space-y-1 text-xs text-muted-foreground">
            Leader
            <select
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
              value={leaderAgentId}
              onChange={(event) => setLeaderAgentId(event.target.value)}
            >
              <option value="">No leader</option>
              {agents.map((agent) => (
                <option key={agent.id} value={agent.id}>
                  {agent.name} · {agent.role}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-xs text-muted-foreground">
            First member
            <select
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
              value={memberAgentId}
              onChange={(event) => setMemberAgentId(event.target.value)}
            >
              <option value="">Skip member</option>
              {agents.map((agent) => (
                <option key={agent.id} value={agent.id}>
                  {agent.name} · {agent.role}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-xs text-muted-foreground">
            Member role
            <input
              className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
              value={memberRole}
              onChange={(event) => setMemberRole(event.target.value)}
            />
          </label>
          <div className="flex items-end">
            <Button type="button" onClick={createSquad} disabled={busy || !companyId || !name.trim()}>
              <Plus className="mr-2 size-4" aria-hidden />
              Save squad
            </Button>
          </div>
        </div>
      </section>

      <section className="rounded-xl border border-admin-border bg-admin-card/70 p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Route className="size-4 text-[#79b8ff]" aria-hidden />
            <h2 className="text-sm font-semibold text-foreground">Stable routing</h2>
          </div>
          <Button type="button" variant="outline" size="sm" onClick={loadSquads} disabled={loading || !companyId}>
            {loading ? "Refreshing..." : "Refresh"}
          </Button>
        </div>
        <label className="mt-4 block space-y-1 text-xs text-muted-foreground">
          Test task
          <input
            className="w-full rounded-md border border-admin-border bg-black/20 px-3 py-2 text-sm text-foreground outline-none"
            value={routeText}
            onChange={(event) => setRouteText(event.target.value)}
          />
        </label>
        <div className="mt-4 grid gap-3 md:grid-cols-2 xl:grid-cols-3">
          {squads.map((squad) => (
            <div key={squad.id} className="rounded-lg border border-admin-border bg-black/10 p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="truncate text-sm font-medium text-foreground">{squad.name}</p>
                  <p className="mt-1 truncate font-mono text-[10px] uppercase text-muted-foreground">/{squad.slug}</p>
                </div>
                <span className="rounded border border-admin-border px-2 py-0.5 font-mono text-[10px] uppercase text-muted-foreground">
                  {squad.status}
                </span>
              </div>
              <p className="mt-2 line-clamp-2 text-xs text-muted-foreground">{squad.description || "No description."}</p>
              <div className="mt-3 space-y-1 text-xs text-muted-foreground">
                <p>Leader: {squad.leader_name || "unassigned"}</p>
                <p>Members: {squad.member_count}</p>
              </div>
              <div className="mt-3 flex items-center justify-between gap-2">
                <span className="truncate text-xs text-muted-foreground">
                  {squad.members.slice(0, 2).map((m) => m.agent_name || m.member_ref).join(", ") || "No active members"}
                </span>
                <Button type="button" size="sm" variant="secondary" onClick={() => testRoute(squad.id)} disabled={busy}>
                  Route
                </Button>
              </div>
            </div>
          ))}
          {!loading && squads.length === 0 ? (
            <div className="rounded-lg border border-admin-border bg-black/10 p-3 text-sm text-muted-foreground">
              No squads yet. Create one to make agent-team routing visible.
            </div>
          ) : null}
        </div>
      </section>

      {message ? (
        <div className="rounded-lg border border-emerald-900/40 bg-emerald-950/25 px-3 py-2 text-sm text-emerald-100/95">
          {message}
        </div>
      ) : null}
      {error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive-foreground">
          {error}
        </div>
      ) : null}

      <div className="rounded-xl border border-admin-border bg-black/10 p-4">
        <div className="flex items-center gap-2">
          <Network className="size-4 text-[#79b8ff]" aria-hidden />
          <p className="text-sm font-medium text-foreground">What this closes</p>
        </div>
        <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
          Multica-style teams are now explicit Company OS objects: leader, members, routing policy, routing decision,
          and an audit receipt for every delegation test.
        </p>
      </div>
    </div>
  );
}
