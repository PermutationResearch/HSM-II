"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { getApiBase, useCompanies, useCompanyHealth } from "@/app/lib/hsm-queries";
import type { HsmCompanyHealth, HsmCompanyRow } from "@/app/lib/hsm-api-types";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export type PropertiesSelection =
  | { kind: "task"; id: string; title?: string }
  | { kind: "agent"; id: string; name?: string }
  | null;

export type WorkspaceHealthStatus =
  | "loading"
  | "ok"
  | "api_unreachable"
  | "postgres_missing"
  | "postgres_down"
  | "model_key_missing"
  | "unknown";

type WorkspaceContextValue = {
  apiBase: string;
  companyId: string | null;
  setCompanyId: (id: string | null) => void;
  companies: HsmCompanyRow[];
  companiesLoading: boolean;
  companiesError: Error | null;
  /** Company OS DB URL is set (required to add workspaces from catalog). */
  postgresConfigured: boolean;
  /** DB reachable and healthy. */
  postgresOk: boolean;
  /** Browser could not load `/api/company/health` (wrong URL, API down, or network). */
  apiHealthError: string | null;
  healthStatus: WorkspaceHealthStatus;
  healthLabel: string | null;
  healthDetail: string | null;
  healthRecoveryCommand: string | null;
  refreshWorkspace: () => Promise<void>;
  propertiesSelection: PropertiesSelection;
  setPropertiesSelection: (s: PropertiesSelection) => void;
};

const WorkspaceContext = createContext<WorkspaceContextValue | null>(null);

type WorkspaceHealthClassification = {
  status: WorkspaceHealthStatus;
  label: string | null;
  detail: string | null;
};

type WorkspaceHealthError = Error & { health?: HsmCompanyHealth };

function healthFromError(error: WorkspaceHealthError | null): HsmCompanyHealth | null {
  return error?.health ?? null;
}

function classifyWorkspaceHealth(params: {
  health?: HsmCompanyHealth;
  error: WorkspaceHealthError | null;
  isError: boolean;
}) {
  const fallbackHealth = healthFromError(params.error);
  const health = params.health ?? fallbackHealth ?? undefined;
  const errorMessage = params.error?.message ?? "";
  const detailParts = [
    errorMessage,
    health?.upstream ? `upstream=${health.upstream}` : "",
    health?.detail,
  ].filter((part): part is string => Boolean(part?.trim()));
  const detail = detailParts.length > 0 ? detailParts.join(" · ") : null;

  if (params.isError) {
    return { status: "api_unreachable", label: "Rust API unreachable", detail } satisfies WorkspaceHealthClassification;
  }
  if (!health) {
    return { status: "loading", label: null, detail: null } satisfies WorkspaceHealthClassification;
  }
  if (health.postgres_configured === false) {
    return { status: "postgres_missing", label: "Postgres URL missing", detail } satisfies WorkspaceHealthClassification;
  }
  if (health.postgres_configured === true && health.postgres_ok === false) {
    return { status: "postgres_down", label: "Postgres not responding", detail } satisfies WorkspaceHealthClassification;
  }
  if (
    health.agent_runtime?.worker?.primary_provider === "openrouter" &&
    health.model_gateway?.openrouter_platform_key_configured === false
  ) {
    return { status: "model_key_missing", label: "OpenRouter key missing", detail } satisfies WorkspaceHealthClassification;
  }
  if (health.postgres_configured === true && health.postgres_ok === true) {
    return { status: "ok", label: null, detail } satisfies WorkspaceHealthClassification;
  }
  return { status: "unknown", label: "Health check unavailable", detail } satisfies WorkspaceHealthClassification;
}

function healthRecoveryCommand(status: WorkspaceHealthStatus): string | null {
  switch (status) {
    case "api_unreachable":
      return "bash scripts/company-os-up.sh";
    case "postgres_missing":
      return "bash scripts/company_os_postgres.sh up && export HSM_COMPANY_OS_DATABASE_URL=postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os";
    case "postgres_down":
      return "bash scripts/company_os_postgres.sh up";
    case "model_key_missing":
      return "export OPENROUTER_API_KEY=... && bash scripts/company-os-up.sh";
    default:
      return null;
  }
}

export function WorkspaceProvider({ children }: { children: ReactNode }) {
  const apiBase = useMemo(() => getApiBase(), []);
  const qc = useQueryClient();
  const {
    data: health,
    isError: healthQueryError,
    error: healthQueryErr,
  } = useCompanyHealth(apiBase);
  const {
    data: companies = [],
    isLoading: companiesLoading,
    error: companiesError,
  } = useCompanies(apiBase);

  const [companyId, setCompanyId] = useState<string | null>(null);
  const [propertiesSelection, setPropertiesSelection] = useState<PropertiesSelection>(null);

  useEffect(() => {
    if (companies.length === 0) return;

    let cancelled = false;
    const fallbackCompanyId = companies[0]?.id ?? null;

    // A principal session is the strongest signal for the company the
    // operator is currently authorised to work in.  The old first-company
    // default selected a demo tenant (often Acme Launch Works) even after the
    // operator had completed the governed bootstrap flow, so the next send
    // immediately hit the authorization gate again after a refresh.
    void fetch("/api/governance-session", { cache: "no-store", credentials: "include" })
      .then(async (response) => {
        if (!response.ok) return null;
        const raw = await response.json().catch(() => null);
        return isRecordValue(raw) ? raw : null;
      })
      .catch(() => null)
      .then((session) => {
        if (cancelled) return;
        const sessionCompanyId =
          session?.active === true && isStringValue(session.company_id)
            ? session.company_id.trim()
            : "";
        const authorisedCompanyId = companies.some((company) => company.id === sessionCompanyId)
          ? sessionCompanyId
          : null;

        setCompanyId((previous) => {
          // Preserve an intentional company choice once the catalog is loaded;
          // only replace the initial/invalid selection with the active session.
          if (previous && companies.some((company) => company.id === previous)) return previous;
          return authorisedCompanyId ?? fallbackCompanyId;
        });
      });

    return () => {
      cancelled = true;
    };
  }, [companies]);

  const refreshWorkspace = useCallback(async () => {
    await qc.invalidateQueries({ queryKey: ["hsm"] });
  }, [qc]);

  const healthState = classifyWorkspaceHealth({
    health,
    error: healthQueryErr,
    isError: healthQueryError,
  });
  const recoveryCommand = healthRecoveryCommand(healthState.status);
  const postgresConfigured = health?.postgres_configured === true;
  const postgresOk = !!(health?.postgres_configured && health?.postgres_ok);
  const apiHealthError = healthQueryError
    ? healthQueryErr instanceof Error
      ? healthQueryErr.message
      : String(healthQueryErr)
    : null;

  const value = useMemo(
    (): WorkspaceContextValue => ({
      apiBase,
      companyId,
      setCompanyId,
      companies,
      companiesLoading,
      companiesError: companiesError instanceof Error ? companiesError : companiesError ? new Error(String(companiesError)) : null,
      postgresConfigured,
      postgresOk,
      apiHealthError,
      healthStatus: healthState.status,
      healthLabel: healthState.label,
      healthDetail: healthState.detail,
      healthRecoveryCommand: recoveryCommand,
      refreshWorkspace,
      propertiesSelection,
      setPropertiesSelection,
    }),
    [
      apiBase,
      companyId,
      companies,
      companiesLoading,
      companiesError,
      postgresConfigured,
      postgresOk,
      apiHealthError,
      healthState.status,
      healthState.label,
      healthState.detail,
      recoveryCommand,
      refreshWorkspace,
      propertiesSelection,
    ],
  );

  return <WorkspaceContext.Provider value={value}>{children}</WorkspaceContext.Provider>;
}

export function useWorkspace() {
  const ctx = useContext(WorkspaceContext);
  if (!ctx) throw new Error("useWorkspace must be used within WorkspaceProvider");
  return ctx;
}
