"use client";

import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Check, Copy, HardDrive, RefreshCw } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";

type StorageEntry = {
  id: string;
  label: string;
  kind: "rebuildable" | "offline-cache" | "toolchains" | string;
  path_hint: string;
  exists: boolean;
  bytes: number;
  files: number;
  directories: number;
  visited_entries: number;
  unreadable_entries: number;
  complete: boolean;
  available_bytes: number | null;
};

type RustSpaceReport = {
  schema: "hsm.company_os.rust_space.v1";
  available: boolean;
  reason?: string;
  generated_at: string;
  workspace?: {
    label: string;
    path_hint: string;
    target_directory: string;
  };
  entries: StorageEntry[];
  running_rust_processes?: number | null;
  cleanup: {
    available: boolean;
    reason?: string | null;
    command?: string | null;
    estimated_bytes?: number;
    /** "lower_bound" when the scan stopped at its entry limit. */
    estimate?: "exact" | "lower_bound";
    target_directory?: string;
  };
};

const ENTRY_GUIDANCE: Record<string, string> = {
  "workspace-target": "Build outputs. Cargo can recreate these; the next build will take longer.",
  "cargo-registry": "Downloaded crates. Keeping these supports offline builds and avoids repeat downloads.",
  "cargo-git": "Git dependencies. Keeping these supports offline builds and avoids repeat clones.",
  "rustup-toolchains": "Installed compilers and components. Removing one can break workspaces pinned to it.",
};

function formatBytes(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return "Unknown";
  if (value < 1024) return `${value} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let amount = value;
  let unit = -1;
  do {
    amount /= 1024;
    unit += 1;
  } while (amount >= 1024 && unit < units.length - 1);
  return `${amount.toFixed(amount >= 10 ? 1 : 2)} ${units[unit]}`;
}

function useRustSpace(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "runtime", "rust-space", apiBase, companyId],
    queryFn: async () => {
      const response = await fetch(
        `${apiBase}/api/company/companies/${companyId}/runtime/rust-space`,
        { cache: "no-store" },
      );
      if (response.status === 401 || response.status === 403) {
        throw new Error("Only a company owner or admin, or the host operator, can view this host’s Rust storage.");
      }
      if (!response.ok) throw new Error(`Rust space inventory ${response.status}`);
      return response.json() as Promise<RustSpaceReport>;
    },
    enabled: !!companyId,
    refetchOnWindowFocus: false,
  });
}

export function RustSpacePanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const { data, error, isLoading, isError, refetch, isFetching } = useRustSpace(apiBase, companyId);
  const [reviewedAt, setReviewedAt] = useState<string | null>(null);
  const [copyStatus, setCopyStatus] = useState<string | null>(null);

  useEffect(() => {
    setReviewedAt(null);
    setCopyStatus(null);
  }, [companyId, data?.generated_at]);

  if (!companyId) {
    return <p className="py-5 text-sm text-muted-foreground">Select a company to inspect this host’s Rust storage.</p>;
  }

  if (isLoading) {
    return <p className="py-5 text-sm text-muted-foreground">Measuring Cargo and Rust storage…</p>;
  }

  if (isError || !data) {
    return (
      <section className="space-y-3 py-4">
        <p className="text-sm text-destructive">
          {error instanceof Error && error.message.startsWith("Only ")
            ? error.message
            : "Could not load the Rust storage inventory."}
        </p>
        <button type="button" onClick={() => void refetch()} className="text-sm underline underline-offset-4">
          Try again
        </button>
      </section>
    );
  }

  if (!data.available) {
    return (
      <section className="space-y-2 border-l-2 border-amber-500 pl-4 py-2">
        <h2 className="font-medium">Workspace inventory unavailable</h2>
        <p className="text-sm text-muted-foreground">{data.reason ?? "Cargo metadata is unavailable."}</p>
      </section>
    );
  }

  const target = data.entries.find((entry) => entry.id === "workspace-target");
  const isReviewed = reviewedAt === data.generated_at;
  const cleanupCommand = data.cleanup.command;

  async function copyCleanupCommand() {
    if (!cleanupCommand) return;
    try {
      await navigator.clipboard.writeText(cleanupCommand);
      setCopyStatus("Command copied");
    } catch {
      setCopyStatus("Clipboard access is unavailable. Select and copy the command above.");
    }
  }

  return (
    <div className="space-y-8">
      <section aria-labelledby="rust-workspace-heading" className="space-y-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <p className="text-xs uppercase tracking-[0.16em] text-muted-foreground">Current workspace</p>
            <h2 id="rust-workspace-heading" className="mt-1 text-lg font-semibold">
              {data.workspace?.label ?? "Cargo workspace"}
            </h2>
            <p className="mt-1 font-mono text-xs text-muted-foreground">{data.workspace?.target_directory}</p>
          </div>
          <button
            type="button"
            onClick={() => void refetch()}
            disabled={isFetching}
            className="inline-flex min-h-9 items-center gap-2 rounded-md border border-border px-3 text-sm transition-colors hover:bg-muted disabled:opacity-60"
          >
            <RefreshCw className={`size-3.5 ${isFetching ? "animate-spin" : ""}`} aria-hidden="true" />
            {isFetching ? "Measuring…" : "Refresh"}
          </button>
        </div>

        <div className="border-y border-border">
          {data.entries.map((entry) => (
            <div key={entry.id} className="grid gap-1 border-b border-border/70 py-3 last:border-b-0 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center sm:gap-5">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <h3 className="text-sm font-medium">{entry.label}</h3>
                  {entry.kind === "rebuildable" ? (
                    <span className="text-[10px] uppercase tracking-wide text-amber-500">Rebuildable</span>
                  ) : null}
                </div>
                <p className="mt-1 text-xs text-muted-foreground">{ENTRY_GUIDANCE[entry.id]}</p>
                <p className="mt-1 font-mono text-[11px] text-muted-foreground">{entry.path_hint}</p>
                {!entry.complete || entry.unreadable_entries > 0 ? (
                  <p className="mt-1 text-xs text-amber-500">
                    Partial estimate{entry.unreadable_entries > 0 ? ` · ${entry.unreadable_entries} unreadable locations` : " · scan limit reached"}
                  </p>
                ) : null}
              </div>
              <div className="flex items-baseline gap-3 sm:justify-end">
                <span className="font-mono text-sm tabular-nums">{entry.exists ? formatBytes(entry.bytes) : "Not present"}</span>
                {entry.id === "workspace-target" && entry.available_bytes != null ? (
                  <span className="text-xs text-muted-foreground">{formatBytes(entry.available_bytes)} free on volume</span>
                ) : null}
              </div>
            </div>
          ))}
        </div>
        <p className="text-xs text-muted-foreground">
          Sizes use allocated file space where the host reports it, skip symlinks and nested volumes, and may be partial when access is restricted.
        </p>
      </section>

      <section aria-labelledby="cleanup-heading" className="border-t border-border pt-5">
        <div className="flex items-center gap-2">
          <HardDrive className="size-4 text-amber-500" aria-hidden="true" />
          <h2 id="cleanup-heading" className="text-base font-semibold">Workspace build cleanup</h2>
        </div>
        {data.cleanup.available ? (
          <div className="mt-3 max-w-3xl space-y-3">
            <p className="text-sm text-muted-foreground">
              This workspace’s target directory uses {data.cleanup.estimate === "lower_bound" ? "at least " : "about "}
              <span className="font-mono text-foreground">{formatBytes(data.cleanup.estimated_bytes)}</span> by Company OS’s own scan.
              `cargo clean` removes generated build artifacts; it keeps source files, downloaded crates, and Rust toolchains.
            </p>
            {!isReviewed ? (
              <button
                type="button"
                onClick={() => setReviewedAt(data.generated_at)}
                className="min-h-9 rounded-md bg-amber-500 px-3 text-sm font-medium text-black transition-colors hover:bg-amber-400"
              >
                Review cleanup command
              </button>
            ) : (
              <div className="space-y-2 border-l-2 border-amber-500 pl-4">
                <p className="text-xs text-muted-foreground">
                  Check that no Cargo or Rust builds start before running this in a terminal from the workspace. Parallel sessions can share build artifacts.
                </p>
                <code className="block overflow-x-auto rounded bg-muted/50 p-3 text-xs">{data.cleanup.command}</code>
                <button
                  type="button"
                  onClick={() => void copyCleanupCommand()}
                  className="inline-flex min-h-9 items-center gap-2 rounded-md border border-border px-3 text-sm transition-colors hover:bg-muted"
                >
                  {copyStatus === "Command copied" ? <Check className="size-3.5" aria-hidden="true" /> : <Copy className="size-3.5" aria-hidden="true" />}
                  Copy command
                </button>
                {copyStatus ? <p role="status" className="text-xs text-muted-foreground">{copyStatus}</p> : null}
                <button type="button" onClick={() => setReviewedAt(null)} className="ml-3 text-sm text-muted-foreground underline underline-offset-4">
                  Cancel
                </button>
              </div>
            )}
          </div>
        ) : (
          <p className="mt-3 max-w-3xl text-sm text-muted-foreground">
            {data.cleanup.reason ?? "Cleanup is unavailable for the configured target directory."}
          </p>
        )}
      </section>

      <section aria-labelledby="disk-tree-heading" className="border-t border-border pt-5">
        <h2 id="disk-tree-heading" className="text-base font-semibold">Visual disk inspection</h2>
        <p className="mt-2 max-w-3xl text-sm text-muted-foreground">
          For a whole-home treemap, use disktree as an optional desktop app. From this workspace, run <code className="rounded bg-muted/50 px-1.5 py-0.5 text-xs">disktree ./target</code> to inspect build output.
        </p>
        <a
          href="https://github.com/tobi/disktree"
          target="_blank"
          rel="noreferrer"
          className="mt-2 inline-block text-sm text-primary underline underline-offset-4"
        >
          disktree project and installation guide
        </a>
        <p className="mt-4 max-w-3xl text-xs text-muted-foreground">
          To place reliable-wrapper build artifacts on another volume, set <code className="rounded bg-muted/50 px-1 py-0.5">HSM_CARGO_TARGET_DIR</code> before running <code className="rounded bg-muted/50 px-1 py-0.5">scripts/cargo-reliable.sh</code>.
          Cargo and Rustup caches stay available for offline builds unless you manage them separately.
        </p>
      </section>
    </div>
  );
}
