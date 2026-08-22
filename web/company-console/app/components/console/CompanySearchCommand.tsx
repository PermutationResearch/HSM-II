"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import {
  Activity,
  Bot,
  Clock,
  FileText,
  FolderKanban,
  GitBranch,
  Landmark,
  MessageSquare,
  Network,
  PlugZap,
  Search,
  Settings,
  ShieldCheck,
  Sparkles,
  type LucideIcon,
} from "lucide-react";
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
} from "@/app/components/ui/command";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { COMPANY_SEARCH_ROUTES, type CompanySearchKind, type CompanySearchResult } from "@/app/lib/company-search";
import { cn } from "@/app/lib/utils";

const RECENT_SEARCHES_KEY = "company-os-recent-searches";

const KIND_ICON = {
  task: FolderKanban,
  agent: Bot,
  project: GitBranch,
  goal: Sparkles,
  memory: Network,
  workspace_file: FileText,
  document: FileText,
  agent_run: Activity,
  activity: Clock,
  comment: MessageSquare,
  connector: PlugZap,
  route: Search,
  recent: Clock,
} satisfies Record<CompanySearchKind, LucideIcon>;

function readRecentSearches(): string[] {
  const storage = globalThis.window?.localStorage;
  if (!storage) return [];
  try {
    const parsed = JSON.parse(storage.getItem(RECENT_SEARCHES_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string").slice(0, 6) : [];
  } catch {
    return [];
  }
}

function writeRecentSearch(query: string) {
  const q = query.trim();
  const storage = globalThis.window?.localStorage;
  if (!q || !storage) return;
  const next = [q, ...readRecentSearches().filter((item) => item.toLowerCase() !== q.toLowerCase())].slice(0, 6);
  storage.setItem(RECENT_SEARCHES_KEY, JSON.stringify(next));
}

function resultSubtitle(result: CompanySearchResult): string {
  return [result.kind.replace(/_/g, " "), result.subtitle, result.source].filter(Boolean).join(" · ");
}

export function CompanySearchCommand({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const router = useRouter();
  const { companyId, companies, setCompanyId } = useWorkspace();
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<CompanySearchResult[]>([]);
  const [loading, setLoading] = useState(false);
  const [recent, setRecent] = useState<string[]>([]);

  useEffect(() => {
    if (open) setRecent(readRecentSearches());
  }, [open]);

  useEffect(() => {
    if (!open || !companyId) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      setLoading(true);
      try {
        const params = new URLSearchParams({ companyId, q: query, limit: "30" });
        const res = await fetch(`/api/company-search?${params.toString()}`, { signal: controller.signal });
        // SAFETY: the company-search route owns the optional results array consumed by this command palette.
        const json = (await res.json().catch(() => ({}))) as { results?: CompanySearchResult[] };
        setResults(Array.isArray(json.results) ? json.results : []);
      } catch {
        if (!controller.signal.aborted) setResults([]);
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    }, query.trim() ? 120 : 0);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [companyId, open, query]);

  const visibleRoutes = useMemo(() => COMPANY_SEARCH_ROUTES.slice(0, 8), []);
  const grouped = useMemo(() => {
    const map = new Map<CompanySearchKind, CompanySearchResult[]>();
    for (const result of results) {
      const list = map.get(result.kind) ?? [];
      list.push(result);
      map.set(result.kind, list);
    }
    return map;
  }, [results]);

  const closeAndRun = useCallback(
    (fn: () => void, searchTerm?: string) => {
      if (searchTerm) {
        writeRecentSearch(searchTerm);
        setRecent(readRecentSearches());
      }
      onOpenChange(false);
      fn();
    },
    [onOpenChange],
  );

  function openResult(result: CompanySearchResult) {
    closeAndRun(
      () => {
        if (result.href) router.push(result.href);
      },
      query || result.title,
    );
  }

  return (
    <CommandDialog open={open} onOpenChange={onOpenChange} title="Company search" description="Search work, memory, agents, activity, and routes">
      <CommandInput
        value={query}
        onValueChange={setQuery}
        placeholder="Search company, tasks, docs, agents..."
        className="font-mono text-sm"
      />
      <CommandList className="max-h-[460px]">
        <CommandEmpty>{loading ? "Searching..." : companyId ? "No results." : "Select a company first."}</CommandEmpty>

        {recent.length > 0 && !query.trim() ? (
          <CommandGroup heading="Recent searches">
            {recent.map((item) => (
              <CommandItem key={item} value={`recent-${item}`} onSelect={() => setQuery(item)}>
                <Clock className="size-4 opacity-60" strokeWidth={1.6} />
                <span>{item}</span>
              </CommandItem>
            ))}
          </CommandGroup>
        ) : null}

        {!query.trim() ? (
          <>
            <CommandGroup heading="Jump to">
              {visibleRoutes.map((route) => {
                const Icon = route.href?.includes("approval")
                  ? ShieldCheck
                  : route.href?.includes("credential")
                    ? PlugZap
                    : route.href?.includes("sync")
                      ? Landmark
                      : route.href?.includes("settings")
                        ? Settings
                        : KIND_ICON[route.kind];
                return (
                  <CommandItem key={route.id} value={route.title} onSelect={() => openResult(route)}>
                    <Icon className="size-4 opacity-70" strokeWidth={1.6} />
                    <div className="min-w-0">
                      <p className="truncate">{route.title}</p>
                      <p className="truncate text-xs text-muted-foreground">{route.subtitle}</p>
                    </div>
                  </CommandItem>
                );
              })}
            </CommandGroup>
            <CommandSeparator />
            <CommandGroup heading="Companies">
              {companies.map((c) => (
                <CommandItem
                  key={c.id}
                  value={`company-${c.display_name}`}
                  onSelect={() =>
                    closeAndRun(() => {
                      setCompanyId(c.id);
                      router.push("/workspace/dashboard");
                    })
                  }
                >
                  <Landmark className="size-4 opacity-70" strokeWidth={1.6} />
                  {c.display_name}
                </CommandItem>
              ))}
            </CommandGroup>
          </>
        ) : null}

        {[...grouped.entries()].map(([kind, items], groupIndex) => {
          const Icon = KIND_ICON[kind] ?? Search;
          return (
            <div key={kind}>
              {groupIndex > 0 || recent.length > 0 ? <CommandSeparator /> : null}
              <CommandGroup heading={kind.replace(/_/g, " ")}>
                {items.map((result) => (
                  <CommandItem
                    key={`${result.kind}-${result.id}`}
                    value={`${result.title} ${result.subtitle ?? ""} ${result.snippet ?? ""}`}
                    onSelect={() => openResult(result)}
                    className="items-start"
                  >
                    <Icon className="mt-0.5 size-4 opacity-70" strokeWidth={1.6} />
                    <div className="min-w-0 flex-1">
                      <div className="flex min-w-0 items-center gap-2">
                        <p className="truncate font-medium">{result.title}</p>
                        <span className="shrink-0 rounded-md border border-admin-border px-1.5 py-0.5 text-[10px] uppercase text-muted-foreground">
                          {result.source}
                        </span>
                      </div>
                      <p className="truncate text-xs text-muted-foreground">{resultSubtitle(result)}</p>
                      {result.snippet ? (
                        <p className={cn("mt-1 line-clamp-2 text-xs leading-relaxed text-muted-foreground/90")}>
                          {result.snippet}
                        </p>
                      ) : null}
                    </div>
                  </CommandItem>
                ))}
              </CommandGroup>
            </div>
          );
        })}
      </CommandList>
    </CommandDialog>
  );
}
