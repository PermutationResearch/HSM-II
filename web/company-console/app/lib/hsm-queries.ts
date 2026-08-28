import { useQuery } from "@tanstack/react-query";
import { getConsoleApiBase } from "./console-api-base";
import type {
  HsmAgentInventory,
  HsmCompanyAgentRow,
  HsmCompanyRow,
  HsmGoalRow,
  HsmIntelligenceSummary,
  HsmSpendSummaryRow,
  HsmTaskRow,
} from "./hsm-api-types";

export function getApiBase(): string {
  return getConsoleApiBase();
}

export type HsmCompanyHealth = {
  postgres_configured?: boolean;
  postgres_ok?: boolean;
};

export function useCompanyHealth(apiBase: string) {
  const url =
    apiBase.length > 0
      ? `${apiBase}/api/company/health`
      : "/api/company/health";
  return useQuery({
    queryKey: ["hsm", "health", apiBase],
    queryFn: async () => {
      const r = await fetch(url);
      const body = (await r.json().catch(() => ({}))) as HsmCompanyHealth;
      if (!r.ok) {
        throw new Error(`health ${r.status}`);
      }
      return body;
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

export function useAgentInventory(apiBase: string, companyId: string | null, agentId: string | null) {
  return useQuery({
    queryKey: ["hsm", "agent-inventory", apiBase, companyId, agentId],
    queryFn: async () => {
      if (!companyId || !agentId) throw new Error("missing company or agent");
      const rel = `/api/company/companies/${companyId}/agents/${agentId}/inventory`;
      const root = apiBase.trim().replace(/\/+$/, "");
      const url = root.length > 0 ? `${root}${rel}` : rel;
      const r = await fetch(url);
      const j = (await r.json().catch(() => ({}))) as HsmAgentInventory & { error?: string };
      if (!r.ok) {
        throw new Error(j.error ?? `inventory ${r.status}`);
      }
      return j;
    },
    enabled: !!companyId && !!agentId,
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

export function useCompanyGoals(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "goals", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/goals`);
      const j = (await r.json().catch(() => ({}))) as { goals?: HsmGoalRow[]; error?: string };
      if (!r.ok) {
        throw new Error(j.error ?? `goals ${r.status}`);
      }
      return j.goals ?? [];
    },
    enabled: !!companyId,
  });
}

export function useCompanyIntelligenceSummary(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "intelligence", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/intelligence/summary`);
      const j = (await r.json().catch(() => ({}))) as HsmIntelligenceSummary;
      if (!r.ok) {
        throw new Error(j.error ?? `intelligence ${r.status}`);
      }
      return j;
    },
    enabled: !!companyId,
    refetchInterval: 15_000,
  });
}
