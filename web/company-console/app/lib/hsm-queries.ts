import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { getConsoleApiBase } from "./console-api-base";
import type { HsmCompanyAgentRow, HsmCompanyRow, HsmSpendSummaryRow, HsmTaskRow } from "./hsm-api-types";

export function getApiBase(): string {
  return getConsoleApiBase();
}

export function useCompanyHealth(apiBase: string) {
  return useQuery({
    queryKey: ["hsm", "health", apiBase],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/health`);
      return (await r.json()) as {
        postgres_configured?: boolean;
        postgres_ok?: boolean;
      };
    },
  });
}

export function useCompanies(apiBase: string) {
  return useQuery({
    queryKey: ["hsm", "companies", apiBase],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies`);
      const j = (await r.json().catch(() => ({}))) as {
        companies?: HsmCompanyRow[];
        error?: string;
      };
      if (!r.ok) {
        throw new Error(j.error ?? `companies ${r.status}`);
      }
      return j.companies ?? [];
    },
  });
}

export function useCompanyTasks(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "tasks", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`);
      const j = (await r.json().catch(() => ({}))) as { tasks?: HsmTaskRow[]; error?: string };
      if (!r.ok) {
        throw new Error(j.error ?? `tasks ${r.status}`);
      }
      return j.tasks ?? [];
    },
    enabled: !!companyId,
  });
}

export function useCompanyAgents(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "agents", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agents`);
      const j = (await r.json().catch(() => ({}))) as {
        agents?: HsmCompanyAgentRow[];
        error?: string;
      };
      if (!r.ok) {
        throw new Error(j.error ?? `agents ${r.status}`);
      }
      return j.agents ?? [];
    },
    enabled: !!companyId,
  });
}

export function useCreateTask(apiBase: string, companyId: string | null) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (body: {
      title: string;
      specification?: string | null;
      task_kind?: string;
      priority?: number;
      owner_persona?: string;
      parent_task_id?: string;
      reviewer_persona?: string;
      approver_persona?: string;
    }) => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const j = (await r.json().catch(() => ({}))) as { task?: HsmTaskRow; error?: string };
      if (!r.ok) throw new Error(j.error ?? `create task ${r.status}`);
      return j.task;
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    },
  });
}

export function useUpdateAgent(apiBase: string, companyId: string | null) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      agentId,
      patch,
    }: {
      agentId: string;
      patch: Partial<{
        name: string;
        role: string;
        title: string | null;
        briefing: string | null;
        capabilities: string | null;
        reports_to: string | null;
        adapter_type: string | null;
        adapter_config: unknown;
        budget_monthly_cents: number | null;
        status: string;
      }>;
    }) => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agents/${agentId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(patch),
      });
      const j = (await r.json().catch(() => ({}))) as { agent?: HsmCompanyAgentRow; error?: string };
      if (!r.ok) throw new Error(j.error ?? `update agent ${r.status}`);
      return j.agent;
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
    },
  });
}

export function useDeleteAgent(apiBase: string, companyId: string | null) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (agentId: string) => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agents/${agentId}`, {
        method: "DELETE",
      });
      if (!r.ok) {
        const j = (await r.json().catch(() => ({}))) as { error?: string };
        throw new Error(j.error ?? `delete agent ${r.status}`);
      }
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
    },
  });
}

export function usePatchTask(apiBase: string, companyId: string | null) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      taskId,
      patch,
    }: {
      taskId: string;
      patch: {
        title?: string;
        specification?: string | null;
        state?: string;
        owner_persona?: string | null;
        reviewer_persona?: string | null;
        approver_persona?: string | null;
        review_state?: string;
        parent_task_id?: string | null;
      };
    }) => {
      const r = await fetch(`${apiBase}/api/company/tasks/${taskId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(patch),
      });
      const j = (await r.json().catch(() => ({}))) as { task?: HsmTaskRow; error?: string };
      if (!r.ok) throw new Error(j.error ?? `patch task ${r.status}`);
      return j.task!;
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    },
  });
}

export function useCompanySpendSummary(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "spend", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/spend/summary`);
      const j = (await r.json().catch(() => ({}))) as HsmSpendSummaryRow & { error?: string };
      if (!r.ok) {
        throw new Error(j.error ?? `spend ${r.status}`);
      }
      return j;
    },
    enabled: !!companyId,
  });
}
