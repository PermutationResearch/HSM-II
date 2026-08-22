"use client";

import { useQuery } from "@tanstack/react-query";
import { Box, CheckCircle2, ExternalLink, ShieldAlert, TerminalSquare } from "lucide-react";

type SandboxRow = {
  id: string;
  image: string;
  task_id: string | null;
  agent: string | null;
  status: string;
  exit_status: string | null;
  logs: string;
};

type SandboxPayload = {
  provider: string;
  selected: boolean;
  active_sandboxes: SandboxRow[];
  error?: string;
  install: string[];
};

function useSandboxes() {
  return useQuery({
    queryKey: ["hsm", "apple-container-sandboxes"],
    queryFn: async () => {
      const response = await fetch("/api/apple-container-sandboxes", { cache: "no-store" });
      if (!response.ok) throw new Error(`apple container sandboxes ${response.status}`);
      // SAFETY: the sandbox route is versioned with the panel's SandboxPayload contract.
      return response.json() as Promise<SandboxPayload>;
    },
    refetchInterval: 5_000,
  });
}

function statusTone(status: string) {
  const s = status.toLowerCase();
  if (s.includes("run") || s.includes("active")) return "text-emerald-400";
  if (s.includes("exit") || s.includes("stop")) return "text-gray-400";
  if (s.includes("fail") || s.includes("error")) return "text-red-400";
  return "text-amber-300";
}

export function AppleContainerSandboxPanel() {
  const { data, isLoading, isError } = useSandboxes();
  const sandboxes = data?.active_sandboxes ?? [];

  return (
    <section className="border border-[#1e1e1e] bg-[#0e0e0e] p-4">
      <div className="mb-4 flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <Box className="h-4 w-4 text-cyan-300" />
            <h2 className="text-[13px] font-semibold text-gray-100">Active sandboxes</h2>
          </div>
          <p className="mt-1 max-w-3xl text-[11px] leading-5 text-gray-500">
            Apple Container execution lane for risky tools, low-reputation agents, local adapters,
            and reproducible eval runs.
          </p>
        </div>
        <div className="flex items-center gap-2 text-[11px]">
          {data?.selected ? (
            <span className="inline-flex items-center gap-1.5 text-emerald-400">
              <CheckCircle2 className="h-3.5 w-3.5" />
              HSM_SANDBOX_PROVIDER=apple_container
            </span>
          ) : (
            <span className="inline-flex items-center gap-1.5 text-amber-300">
              <ShieldAlert className="h-3.5 w-3.5" />
              provider {data?.provider ?? "unset"}
            </span>
          )}
        </div>
      </div>

      <div className="mb-4 grid gap-2 md:grid-cols-2">
        {(data?.install ?? ["brew install container", "brew install lazycontainer"]).map((cmd) => (
          <code
            key={cmd}
            className="border border-[#242424] bg-black/30 px-3 py-2 font-mono text-[11px] text-gray-300"
          >
            {cmd}
          </code>
        ))}
      </div>

      {isLoading ? (
        <p className="py-4 text-[12px] text-gray-500">Loading sandbox lane...</p>
      ) : isError ? (
        <p className="py-4 text-[12px] text-red-400">Could not load Apple Container state.</p>
      ) : data?.error ? (
        <div className="border border-amber-500/20 bg-amber-500/5 p-3 text-[11px] leading-5 text-amber-200">
          <p className="font-medium text-amber-100">Apple Container CLI not ready</p>
          <p className="mt-1 text-amber-200/80">{data.error}</p>
        </div>
      ) : sandboxes.length === 0 ? (
        <div className="border border-[#202020] bg-black/20 p-4 text-[12px] text-gray-500">
          No active Apple Container sandboxes. The next risky or low-reputation tool run should use
          <code className="mx-1 font-mono text-gray-300">company_sandbox_exec</code>.
        </div>
      ) : (
        <div className="overflow-hidden border border-[#202020]">
          <div className="grid grid-cols-[1.2fr_1fr_1fr_0.8fr] border-b border-[#202020] bg-black/30 px-3 py-2 text-[10px] uppercase tracking-wide text-gray-500">
            <span>Image</span>
            <span>Task</span>
            <span>Agent</span>
            <span>Exit status</span>
          </div>
          <div className="divide-y divide-[#1a1a1a]">
            {sandboxes.map((sandbox) => (
              <div key={sandbox.id} className="px-3 py-3">
                <div className="grid grid-cols-[1.2fr_1fr_1fr_0.8fr] gap-3 text-[11px]">
                  <span className="truncate font-mono text-gray-200" title={sandbox.image}>
                    {sandbox.image}
                  </span>
                  <span className="truncate text-gray-400">{sandbox.task_id ?? "unassigned"}</span>
                  <span className="truncate text-gray-400">{sandbox.agent ?? "unknown"}</span>
                  <span className={statusTone(sandbox.status)}>
                    {sandbox.exit_status ?? sandbox.status}
                  </span>
                </div>
                <div className="mt-2 flex items-center gap-1.5 text-[10px] text-gray-600">
                  <TerminalSquare className="h-3 w-3" />
                  <span className="font-mono">{sandbox.id}</span>
                  <ExternalLink className="h-3 w-3" />
                </div>
                {sandbox.logs ? (
                  <>
                    <p className="mt-3 text-[10px] uppercase tracking-wide text-gray-600">Logs</p>
                  <pre className="mt-2 max-h-28 overflow-auto whitespace-pre-wrap border border-[#1f1f1f] bg-black/30 p-2 font-mono text-[10px] leading-4 text-gray-400">
                    {sandbox.logs}
                  </pre>
                  </>
                ) : null}
              </div>
            ))}
          </div>
        </div>
      )}
    </section>
  );
}
