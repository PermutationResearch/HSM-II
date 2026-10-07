"use client";

import Link from "next/link";
import { Suspense, useEffect, useMemo, useState } from "react";
import { useSearchParams } from "next/navigation";
import {
  ArrowRight,
  Check,
  CheckCircle2,
  Clipboard,
  Clock3,
  Loader2,
  MessageSquareText,
  Plus,
  Sparkles,
  UsersRound,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyAgents, useCompanyTasks } from "@/app/lib/hsm-queries";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { ownerDisplayName, type RosterAgentRef } from "@/app/lib/task-owner";
import { cn } from "@/app/lib/utils";

type WorkStage = "review" | "moving" | "next" | "finished";

const STAGES: Array<{ id: WorkStage; label: string; empty: string }> = [
  { id: "review", label: "Needs a look", empty: "Nothing is waiting for review." },
  { id: "moving", label: "In motion", empty: "Nobody is working on anything yet." },
  { id: "next", label: "Up next", empty: "The next step is clear." },
  { id: "finished", label: "Recently finished", empty: "Finished work will appear here." },
];

function stageForTask(task: HsmTaskRow): WorkStage {
  const status = `${task.state} ${task.decision_mode ?? ""}`.toLowerCase();
  if (task.requires_human || /review|approval|waiting_admin/.test(status)) return "review";
  if (/done|complete|closed|success/.test(status)) return "finished";
  if (task.checked_out_by || /progress|doing|active|running/.test(status)) return "moving";
  return "next";
}

function friendlyOwner(task: HsmTaskRow, agents: readonly RosterAgentRef[]): string {
  // owner_persona may be a roster agent ID; show that agent's name instead.
  const owner = ownerDisplayName(task.checked_out_by ?? task.owner_persona, agents) ?? "";
  if (!owner) return "Unassigned";
  return owner
    .replaceAll("_", " ")
    .replaceAll("-", " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function emptyTaskList(): HsmTaskRow[] {
  return [];
}

function TaskRow({
  task,
  agents,
  onOpen,
}: {
  task: HsmTaskRow;
  agents: readonly RosterAgentRef[];
  onOpen: () => void;
}) {
  const stage = stageForTask(task);
  return (
    <button
      type="button"
      onClick={onOpen}
      className="group flex w-full items-center gap-3 border-t border-[color:var(--apple-separator)] px-1 py-4 text-left outline-none first:border-t-0 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[color:var(--ring)]/30"
    >
      <span
        className={cn(
          "flex size-8 shrink-0 items-center justify-center rounded-full",
          stage === "review" && "bg-amber-500/12 text-amber-600 dark:text-amber-300",
          stage === "moving" && "bg-blue-500/12 text-blue-600 dark:text-blue-300",
          stage === "next" && "bg-[color:var(--apple-fill-secondary)] text-[color:var(--apple-secondary-label)]",
          stage === "finished" && "bg-emerald-500/12 text-emerald-600 dark:text-emerald-300",
        )}
        aria-hidden
      >
        {stage === "review" ? <Clock3 className="size-4" /> : null}
        {stage === "moving" ? <Sparkles className="size-4" /> : null}
        {stage === "next" ? <ArrowRight className="size-4" /> : null}
        {stage === "finished" ? <Check className="size-4" /> : null}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[14px] font-medium text-[color:var(--apple-label)]">
          {task.title}
        </span>
        <span className="mt-0.5 block truncate text-[12px] text-[color:var(--apple-tertiary-label)]">
          {stage === "next" ? "Ready when you are" : friendlyOwner(task, agents)}
        </span>
      </span>
      <span className="shrink-0 text-[12px] font-medium text-[color:var(--apple-tertiary-label)] opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
        Open
      </span>
    </button>
  );
}

type AccessRequest = {
  id: string;
  displayName: string;
  deviceName: string;
};

function PartnerAccessQueue() {
  const { companyId, companySession } = useWorkspace();
  const canApprove = Boolean(companyId && ["owner", "admin"].includes((companySession?.role ?? "").toLowerCase()));
  const [requests, setRequests] = useState<AccessRequest[]>([]);
  const [approving, setApproving] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!canApprove || !companyId) {
      setRequests([]);
      return;
    }
    let cancelled = false;
    async function load() {
      const response = await fetch(`/api/company/companies/${companyId}/human-access/requests`, {
        cache: "no-store",
        credentials: "include",
      });
      const raw: unknown = await response.json().catch(() => null);
      const body = isRecordValue(raw) ? raw : {};
      if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Join requests are unavailable.");
      const rows = Array.isArray(body.requests) ? body.requests : [];
      const parsed = rows.flatMap((value): AccessRequest[] => {
        if (!isRecordValue(value) || !isStringValue(value.id) || !isStringValue(value.displayName)) return [];
        return [{
          id: value.id,
          displayName: value.displayName,
          deviceName: isStringValue(value.deviceName) ? value.deviceName : "their device",
        }];
      });
      if (!cancelled) {
        setRequests(parsed);
        setError(null);
      }
    }
    void load().catch((cause) => {
      if (!cancelled) setError(cause instanceof Error ? cause.message : "Join requests are unavailable.");
    });
    const interval = window.setInterval(() => {
      void load().catch(() => undefined);
    }, 15_000);
    return () => {
      cancelled = true;
      window.clearInterval(interval);
    };
  }, [canApprove, companyId]);

  async function approve(request: AccessRequest) {
    if (!companyId) return;
    setApproving(request.id);
    setError(null);
    try {
      const response = await fetch(`/api/company/companies/${companyId}/human-access/requests/${request.id}/decision`, {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ decision: "approve", role: "member" }),
      });
      const raw: unknown = await response.json().catch(() => null);
      const body = isRecordValue(raw) ? raw : {};
      if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "This person could not be approved.");
      setRequests((current) => current.filter((candidate) => candidate.id !== request.id));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "This person could not be approved.");
    } finally {
      setApproving(null);
    }
  }

  if (!canApprove || (requests.length === 0 && !error)) return null;
  return (
    <section className="mb-8 border-y border-[color:var(--apple-separator)] py-5" aria-labelledby="join-requests-heading">
      <div className="flex items-center justify-between">
        <div>
          <p className="text-[12px] font-medium uppercase tracking-[0.14em] text-amber-600 dark:text-amber-300">Waiting at the door</p>
          <h2 id="join-requests-heading" className="mt-1 font-serif text-2xl font-normal text-[color:var(--apple-label)]">People asking to join</h2>
        </div>
        <span className="text-[12px] text-[color:var(--apple-tertiary-label)]">{requests.length}</span>
      </div>
      <div className="mt-3">
        {requests.map((request) => (
          <div key={request.id} className="flex flex-col gap-3 border-t border-[color:var(--apple-separator)] py-4 first:border-t-0 sm:flex-row sm:items-center">
            <div className="min-w-0 flex-1">
              <p className="text-[14px] font-medium text-[color:var(--apple-label)]">{request.displayName}</p>
              <p className="mt-0.5 text-[12px] text-[color:var(--apple-tertiary-label)]">Joining from {request.deviceName}</p>
            </div>
            <Button type="button" className="rounded-xl" disabled={approving === request.id} onClick={() => void approve(request)}>
              {approving === request.id ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
              {approving === request.id ? "Approving…" : "Let them in"}
            </Button>
          </div>
        ))}
      </div>
      {error ? <p className="mt-2 text-[13px] text-destructive" role="alert">{error}</p> : null}
    </section>
  );
}

function InvitationPanel() {
  const searchParams = useSearchParams();
  const {
    companyId,
    companySession,
    companySelectionError,
    companySelectionPending,
    acceptCompanyInvitation,
    requestCompanyAccess,
  } = useWorkspace();
  const invitationCode = searchParams.get("invite")?.trim() ?? "";
  const accessProject = searchParams.get("project")?.trim() ?? "";
  const canInvite = Boolean(companyId && ["owner", "admin"].includes((companySession?.role ?? "").toLowerCase()));
  const [inviteLink, setInviteLink] = useState("");
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  function createInvitation() {
    if (!companyId) return;
    if (["127.0.0.1", "localhost", "::1"].includes(window.location.hostname)) {
      setInviteLink("");
      setMessage(null);
      setError("This Company OS is only available on this computer. Open it at your shared web address before inviting your partner.");
      return;
    }
    setError(null);
    setInviteLink(`${window.location.origin}/workspace/together?project=${encodeURIComponent(companyId)}`);
    setMessage("Invitation ready. Your partner will ask to join, then you approve them here.");
  }

  async function copyInvitation() {
    try {
      await navigator.clipboard.writeText(inviteLink);
      setMessage("Invitation link copied. Send it to your partner.");
    } catch {
      setError("Copy did not work. Select the link and copy it manually.");
    }
  }

  if (invitationCode) {
    return (
      <section className="relative overflow-hidden rounded-[1.5rem] bg-[color:var(--apple-label)] px-6 py-7 text-[color:var(--apple-sidebar)] sm:px-8">
        <div className="pointer-events-none absolute -right-10 -top-16 size-48 rounded-full border border-current opacity-10" aria-hidden />
        <p className="text-[12px] font-medium uppercase tracking-[0.16em] opacity-60">You&apos;re invited</p>
        <h2 className="mt-3 max-w-lg font-serif text-3xl font-normal leading-tight sm:text-4xl">
          Join the project and start working together.
        </h2>
        <p className="mt-3 max-w-xl text-[14px] leading-relaxed opacity-70">
          Your work, conversations, and reviews will stay together in one shared place.
        </p>
        <Button
          type="button"
          className="mt-6 bg-[color:var(--apple-sidebar)] text-[color:var(--apple-label)] hover:bg-[color:var(--apple-sidebar)]/90"
          disabled={companySelectionPending}
          onClick={() => void acceptCompanyInvitation(invitationCode)}
        >
          {companySelectionPending ? <Loader2 className="size-4 animate-spin" /> : <UsersRound className="size-4" />}
          {companySelectionPending ? "Joining…" : "Join this project"}
        </Button>
        {companySelectionError ? <p className="mt-3 text-sm text-red-300" role="alert">{companySelectionError}</p> : null}
      </section>
    );
  }

  if (accessProject && accessProject !== companyId) {
    return (
      <section className="relative overflow-hidden rounded-[1.5rem] bg-[color:var(--apple-label)] px-6 py-7 text-[color:var(--apple-sidebar)] sm:px-8">
        <div className="pointer-events-none absolute -right-10 -top-16 size-48 rounded-full border border-current opacity-10" aria-hidden />
        <p className="text-[12px] font-medium uppercase tracking-[0.16em] opacity-60">You&apos;re invited</p>
        <h2 className="mt-3 max-w-lg font-serif text-3xl font-normal leading-tight sm:text-4xl">Ask to join this project.</h2>
        <p className="mt-3 max-w-xl text-[14px] leading-relaxed opacity-70">
          The project owner will approve your request. You won&apos;t need repository access or technical setup.
        </p>
        <Button
          type="button"
          className="mt-6 bg-[color:var(--apple-sidebar)] text-[color:var(--apple-label)] hover:bg-[color:var(--apple-sidebar)]/90"
          disabled={companySelectionPending || Boolean(message)}
          onClick={() => {
            setError(null);
            void requestCompanyAccess(accessProject, "Joined from a partner invitation link").then((submitted) => {
              if (submitted) setMessage("Request sent. The project owner can approve you now.");
            });
          }}
        >
          {companySelectionPending ? <Loader2 className="size-4 animate-spin" /> : <UsersRound className="size-4" />}
          {companySelectionPending ? "Sending…" : message ? "Request sent" : "Ask to join"}
        </Button>
        {message ? <p className="mt-3 text-sm text-emerald-300" role="status">{message}</p> : null}
        {companySelectionError ? <p className="mt-3 text-sm text-red-300" role="alert">{companySelectionError}</p> : null}
      </section>
    );
  }

  if (!canInvite) {
    return (
      <section className="border-t border-[color:var(--apple-separator)] pt-6">
        <p className="text-[13px] font-medium text-[color:var(--apple-label)]">Working with someone new?</p>
        <p className="mt-1 max-w-xl text-[13px] leading-relaxed text-[color:var(--apple-secondary-label)]">
          A project owner can invite them from this page. You never need to share a password or a repository checkout.
        </p>
      </section>
    );
  }

  return (
    <section className="border-t border-[color:var(--apple-separator)] pt-6">
      <div className="flex flex-col gap-5 lg:flex-row lg:items-end lg:justify-between">
        <div>
          <p className="text-[12px] font-medium uppercase tracking-[0.14em] text-[color:var(--apple-tertiary-label)]">Grow the table</p>
          <h2 className="mt-2 font-serif text-2xl font-normal text-[color:var(--apple-label)]">Invite your partner</h2>
          <p className="mt-1 max-w-lg text-[13px] leading-relaxed text-[color:var(--apple-secondary-label)]">
            Create a link, send it to your partner, then approve their request. No repository setup or shared passwords.
          </p>
        </div>
        <Button type="button" className="h-11 rounded-xl px-5" onClick={createInvitation}>
          <UsersRound className="size-4" /> Create invitation
        </Button>
      </div>

      {inviteLink ? (
        <div className="mt-4 flex flex-col gap-2 rounded-xl bg-[color:var(--apple-fill-secondary)] p-3 sm:flex-row sm:items-center">
          <input
            aria-label="Invitation link"
            value={inviteLink}
            readOnly
            onFocus={(event) => event.currentTarget.select()}
            className="min-w-0 flex-1 bg-transparent px-2 text-[13px] text-[color:var(--apple-label)] outline-none"
          />
          <Button type="button" variant="secondary" className="rounded-lg" onClick={() => void copyInvitation()}>
            <Clipboard className="size-4" /> Copy link
          </Button>
        </div>
      ) : null}
      {message ? <p className="mt-3 text-[13px] text-emerald-600 dark:text-emerald-300" role="status">{message}</p> : null}
      {error ? <p className="mt-3 text-[13px] text-destructive" role="alert">{error}</p> : null}
    </section>
  );
}

function NoProjectState() {
  const searchParams = useSearchParams();
  const {
    companies,
    companiesError,
    companiesLoading,
    companySelectionError,
    companySelectionPending,
    setCompanyId,
    acceptCompanyInvitation,
    requestCompanyAccess,
  } = useWorkspace();
  const hasInvitation = Boolean(searchParams.get("invite")?.trim() || searchParams.get("project")?.trim());
  const [invitation, setInvitation] = useState("");
  const [joinMessage, setJoinMessage] = useState<string | null>(null);
  const [joinError, setJoinError] = useState<string | null>(null);

  async function joinFromInvitation() {
    const entered = invitation.trim();
    if (!entered) {
      setJoinError("Paste the invitation your partner sent you.");
      return;
    }

    setJoinError(null);
    setJoinMessage(null);

    let invitationCode = entered;
    let projectLocator = "";
    try {
      const url = new URL(entered, window.location.origin);
      invitationCode = url.searchParams.get("invite")?.trim() || entered;
      projectLocator = url.searchParams.get("project")?.trim() || "";
    } catch {
      // A plain invitation code is also valid.
    }

    if (projectLocator) {
      const submitted = await requestCompanyAccess(projectLocator, "Joined from a partner invitation link");
      if (submitted) setJoinMessage("Request sent. Your partner can let you in now.");
      return;
    }

    await acceptCompanyInvitation(invitationCode);
  }

  if (companiesLoading) {
    return (
      <div className="mx-auto max-w-4xl py-12" aria-label="Loading your projects">
        <Skeleton className="h-4 w-24" />
        <Skeleton className="mt-5 h-12 w-2/3" />
        <Skeleton className="mt-4 h-5 w-1/2" />
        <div className="mt-10 grid gap-4 sm:grid-cols-2">
          <Skeleton className="h-40 rounded-[1.5rem]" />
          <Skeleton className="h-40 rounded-[1.5rem]" />
        </div>
      </div>
    );
  }

  if (hasInvitation) {
    return (
      <div className="mx-auto max-w-3xl py-12">
        <InvitationPanel />
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-4xl py-12">
      <p className="text-[12px] font-medium uppercase tracking-[0.15em] text-[color:var(--apple-tertiary-label)]">Together</p>
      <h1 className="mt-3 max-w-2xl font-serif text-4xl font-normal leading-tight text-[color:var(--apple-label)] sm:text-5xl">
        {companies.length > 0 ? "Choose what you want to work on." : "Let’s start working together."}
      </h1>
      <p className="mt-3 max-w-xl text-[15px] leading-relaxed text-[color:var(--apple-secondary-label)]">
        {companies.length > 0
          ? "Open one of your projects, or join a new one with an invitation."
          : "Create the shared project, or paste the invitation your partner sent you."}
      </p>

      {companies.length > 0 ? (
        <section className="mt-9" aria-labelledby="your-projects-heading">
          <h2 id="your-projects-heading" className="text-[12px] font-medium uppercase tracking-[0.12em] text-[color:var(--apple-tertiary-label)]">
            Your projects
          </h2>
          <div className="mt-3 overflow-hidden rounded-[1.25rem] border border-[color:var(--apple-separator)] bg-[color:var(--apple-fill-quaternary)]">
            {companies.map((company) => (
              <button
                key={company.id}
                type="button"
                disabled={companySelectionPending}
                onClick={() => setCompanyId(company.id)}
                className="group flex min-h-16 w-full items-center gap-4 border-t border-[color:var(--apple-separator)] px-5 py-4 text-left outline-none transition-colors first:border-t-0 hover:bg-[color:var(--apple-fill-secondary)] focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[color:var(--ring)]/30 disabled:cursor-wait disabled:opacity-60"
              >
                <span className="flex size-9 shrink-0 items-center justify-center rounded-full bg-[color:var(--apple-label)] text-[color:var(--apple-sidebar)]" aria-hidden>
                  <UsersRound className="size-4" />
                </span>
                <span className="min-w-0 flex-1 truncate text-[15px] font-medium text-[color:var(--apple-label)]">{company.display_name}</span>
                <span className="flex items-center gap-1 text-[13px] font-medium text-[color:var(--apple-secondary-label)]">
                  Open <ArrowRight className="size-4 transition-transform group-hover:translate-x-0.5" />
                </span>
              </button>
            ))}
          </div>
        </section>
      ) : null}

      <div className={cn("grid gap-4", companies.length > 0 ? "mt-8 lg:grid-cols-[minmax(0,1fr)_auto] lg:items-end" : "mt-10 sm:grid-cols-2")}>
        <section className="rounded-[1.5rem] bg-[color:var(--apple-label)] p-6 text-[color:var(--apple-sidebar)] sm:p-7">
          <p className="text-[12px] font-medium uppercase tracking-[0.14em] opacity-60">Have an invitation?</p>
          <h2 className="mt-2 font-serif text-2xl font-normal">Join your partner</h2>
          <p className="mt-2 text-[13px] leading-relaxed opacity-70">Paste the link or invitation code they sent you.</p>
          <form
            className="mt-5"
            onSubmit={(event) => {
              event.preventDefault();
              void joinFromInvitation();
            }}
          >
            <label htmlFor="together-invitation" className="sr-only">Invitation link or code</label>
            <input
              id="together-invitation"
              value={invitation}
              onChange={(event) => setInvitation(event.target.value)}
              placeholder="Paste invitation here"
              autoComplete="off"
              className="h-11 w-full rounded-xl border border-white/15 bg-white/10 px-3 text-[14px] text-current outline-none placeholder:text-current/45 focus:border-white/35 focus:ring-2 focus:ring-white/15"
            />
            <Button
              type="submit"
              data-testid="no-project-join-action"
              className="mt-3 h-11 w-full rounded-xl bg-[color:var(--apple-sidebar)] text-[color:var(--apple-label)] hover:bg-[color:var(--apple-sidebar)]/90"
              disabled={companySelectionPending}
            >
              {companySelectionPending ? <Loader2 className="size-4 animate-spin" /> : <UsersRound className="size-4" />}
              {companySelectionPending ? "Joining…" : "Join project"}
            </Button>
          </form>
          {joinMessage ? <p className="mt-3 text-[13px] text-emerald-300" role="status">{joinMessage}</p> : null}
          {joinError || companySelectionError ? <p className="mt-3 text-[13px] text-red-300" role="alert">{joinError || companySelectionError}</p> : null}
        </section>

        <section className={cn("rounded-[1.5rem] border border-[color:var(--apple-separator)] p-6 sm:p-7", companies.length > 0 && "lg:w-72")}>
          <p className="text-[12px] font-medium uppercase tracking-[0.14em] text-[color:var(--apple-tertiary-label)]">
            {companies.length > 0 ? "Something new?" : "Starting the project?"}
          </p>
          <h2 className="mt-2 font-serif text-2xl font-normal text-[color:var(--apple-label)]">Create a project</h2>
          <p className="mt-2 text-[13px] leading-relaxed text-[color:var(--apple-secondary-label)]">Set up the shared place, then invite your partner.</p>
          <Button asChild variant="secondary" className="mt-5 h-11 w-full rounded-xl">
            <Link href="/workspace/companies/new" data-testid="no-project-create-action"><Plus className="size-4" /> Create project</Link>
          </Button>
        </section>
      </div>

      {companiesError ? <p className="mt-5 text-[13px] text-destructive" role="alert">Your projects could not be loaded. Try refreshing this page.</p> : null}
    </div>
  );
}

function TogetherWorkspace() {
  const { apiBase, companyId, companies, setPropertiesSelection } = useWorkspace();
  const { data: tasks = [], isLoading } = useCompanyTasks(apiBase, companyId);
  const { data: agents = [] } = useCompanyAgents(apiBase, companyId);
  const company = companies.find((item) => item.id === companyId);
  const grouped = useMemo(() => {
    const initial = {
      review: emptyTaskList(),
      moving: emptyTaskList(),
      next: emptyTaskList(),
      finished: emptyTaskList(),
    };
    for (const task of tasks) initial[stageForTask(task)].push(task);
    initial.finished = initial.finished.slice(0, 5);
    return initial;
  }, [tasks]);

  if (!companyId) {
    return <NoProjectState />;
  }

  return (
    <div className="mx-auto max-w-6xl pb-12">
      <header className="grid gap-6 pb-8 pt-2 lg:grid-cols-[minmax(0,1fr)_auto] lg:items-end">
        <div>
          <div className="flex items-center gap-2 text-[12px] font-medium uppercase tracking-[0.14em] text-[color:var(--apple-tertiary-label)]">
            <span className="size-2 rounded-full bg-emerald-500" aria-hidden /> Shared project
          </div>
          <h1 className="mt-4 max-w-3xl font-serif text-4xl font-normal leading-[1.03] tracking-[-0.025em] text-[color:var(--apple-label)] sm:text-5xl">
            {company?.display_name ?? "Your project"}, together.
          </h1>
          <p className="mt-4 max-w-2xl text-[15px] leading-relaxed text-[color:var(--apple-secondary-label)]">
            One place to decide what matters, see what&apos;s moving, and review each other&apos;s work. Company OS keeps the decisions and progress together.
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button asChild variant="secondary" className="h-10 rounded-xl"><Link href="/workspace/issues"><Plus className="size-4" /> Add work</Link></Button>
          <Button asChild className="h-10 rounded-xl"><Link href="/workspace/start"><MessageSquareText className="size-4" /> Talk it through</Link></Button>
        </div>
      </header>

      <PartnerAccessQueue />

      <section aria-labelledby="shared-work-heading">
        <div className="flex items-center justify-between border-b border-[color:var(--apple-separator)] pb-3">
          <h2 id="shared-work-heading" className="text-[13px] font-semibold text-[color:var(--apple-label)]">Shared work</h2>
          <span className="text-[12px] text-[color:var(--apple-tertiary-label)]">{tasks.length} total</span>
        </div>
        <div className="grid gap-x-10 gap-y-8 pt-2 md:grid-cols-2">
          {STAGES.map((stage) => (
            <div key={stage.id} className="min-w-0">
              <div className="flex items-center justify-between py-3">
                <h3 className="text-[12px] font-medium uppercase tracking-[0.12em] text-[color:var(--apple-secondary-label)]">{stage.label}</h3>
                <span className="text-[11px] tabular-nums text-[color:var(--apple-tertiary-label)]">{grouped[stage.id].length}</span>
              </div>
              {isLoading ? (
                <div className="space-y-3 py-2"><Skeleton className="h-14 w-full" /><Skeleton className="h-14 w-4/5" /></div>
              ) : grouped[stage.id].length ? (
                grouped[stage.id].map((task) => (
                  <TaskRow key={task.id} task={task} agents={agents} onOpen={() => setPropertiesSelection({ kind: "task", id: task.id, title: task.title })} />
                ))
              ) : (
                <p className="border-t border-[color:var(--apple-separator)] py-5 text-[13px] text-[color:var(--apple-tertiary-label)]">{stage.empty}</p>
              )}
            </div>
          ))}
        </div>
      </section>

      <div className="mt-10"><InvitationPanel /></div>
      <footer className="mt-8 flex items-start gap-3 rounded-xl bg-emerald-500/8 px-4 py-3 text-[13px] text-[color:var(--apple-secondary-label)]">
        <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-emerald-500" aria-hidden />
        <p><span className="font-medium text-[color:var(--apple-label)]">One owner for each task.</span> Everyone can see who has it, what needs a look, and what is ready next.</p>
      </footer>
    </div>
  );
}

export default function TogetherPage() {
  return (
    <Suspense fallback={<div className="mx-auto max-w-6xl py-12"><Skeleton className="h-12 w-2/3" /></div>}>
      <TogetherWorkspace />
    </Suspense>
  );
}
