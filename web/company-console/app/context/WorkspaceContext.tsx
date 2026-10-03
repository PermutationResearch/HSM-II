"use client";

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { getApiBase, useCompanyHealth } from "@/app/lib/hsm-queries";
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
  companySession: {
    companyId: string;
    principal: string;
    role: string | null;
  } | null;
  companySelectionPending: boolean;
  companySelectionError: string | null;
  requestCompanyAccess: (companyLocator: string, note?: string) => Promise<boolean>;
  acceptCompanyInvitation: (code: string) => Promise<boolean>;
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
  const [companies, setCompanies] = useState<HsmCompanyRow[]>([]);
  const [companiesLoading, setCompaniesLoading] = useState(true);
  const [companiesError, setCompaniesError] = useState<Error | null>(null);
  const [companyId, setCompanyId] = useState<string | null>(null);
  const [companySession, setCompanySession] = useState<WorkspaceContextValue["companySession"]>(null);
  const [companySelectionPending, setCompanySelectionPending] = useState(false);
  const [companySelectionError, setCompanySelectionError] = useState<string | null>(null);
  const selectionRequest = useRef(0);
  const selectCompanyRef = useRef<(id: string | null) => void>(() => {});
  const [propertiesSelection, setPropertiesSelection] = useState<PropertiesSelection>(null);

  useEffect(() => {
    let cancelled = false;
    setCompaniesLoading(true);
    async function loadMemberships() {
      let response = await fetch("/api/human-access/memberships", { cache: "no-store", credentials: "include" });
      let raw: unknown = await response.json().catch(() => null);
      let body = isRecordValue(raw) ? raw : {};

      if (response.status === 401 && body.error === "This device needs authorization") {
        const sessionResponse = await fetch("/api/human-session", {
          method: "POST",
          cache: "no-store",
          credentials: "include",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({}),
        });
        const sessionRaw: unknown = await sessionResponse.json().catch(() => null);
        const sessionBody = isRecordValue(sessionRaw) ? sessionRaw : {};
        if (!sessionResponse.ok) {
          throw new Error(isStringValue(sessionBody.error) ? sessionBody.error : `human session ${sessionResponse.status}`);
        }
        response = await fetch("/api/human-access/memberships", { cache: "no-store", credentials: "include" });
        raw = await response.json().catch(() => null);
        body = isRecordValue(raw) ? raw : {};
      }

      if (!response.ok) {
        throw new Error(isStringValue(body.error) ? body.error : `memberships ${response.status}`);
      }
      const rows: unknown[] = Array.isArray(body.companies) ? body.companies : [];
      return rows.flatMap((value): HsmCompanyRow[] => {
        if (!isRecordValue(value) || !isStringValue(value.id) || !isStringValue(value.display_name)) return [];
        return [{
          id: value.id,
          slug: isStringValue(value.slug) ? value.slug : value.id,
          display_name: value.display_name,
          created_at: isStringValue(value.created_at) ? value.created_at : "",
        }];
      });
    }

    void loadMemberships()
      .then((rows) => {
        if (cancelled) return;
        setCompanies(rows);
        setCompaniesError(null);
      })
      .catch((error) => {
        if (cancelled) return;
        setCompanies([]);
        setCompaniesError(error instanceof Error ? error : new Error(String(error)));
      })
      .finally(() => {
        if (!cancelled) setCompaniesLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!companiesError) return;
    if (!/unauthorized|operator token|\b401\b/i.test(companiesError.message)) return;
    if (window.location.pathname === "/operator-login") return;
    const next = `${window.location.pathname}${window.location.search}`;
    window.location.assign(`/operator-login?next=${encodeURIComponent(next)}`);
  }, [companiesError]);

  useEffect(() => {
    if (companies.length === 0) return;

    let cancelled = false;
    // The verified principal session is the tenant-selection authority. If
    // this device has exactly one verified membership, establish that session
    // automatically; multiple memberships still require an explicit choice.
    void fetch("/api/company-session", { cache: "no-store", credentials: "include" })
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
        if (!authorisedCompanyId) {
          if (companies.length === 1) {
            // A device with exactly one verified membership has an unambiguous
            // tenant. Establish its server-verified session automatically so
            // the operator does not have to pick the same company on every
            // launch. Never infer a tenant from project, catalog, or URL state.
            selectCompanyRef.current(companies[0].id);
            return;
          }
          setCompanyId(null);
          setCompanySession(null);
          return;
        }
        setCompanyId(authorisedCompanyId);
        setCompanySelectionError(null);
        setCompanySession({
          companyId: authorisedCompanyId,
          principal: isStringValue(session?.principal) ? session.principal : "verified principal",
          role: isStringValue(session?.role) ? session.role : null,
        });
      });

    return () => {
      cancelled = true;
    };
  }, [companies]);

  const selectCompany = useCallback((requestedCompanyId: string | null) => {
    if (requestedCompanyId === null) {
      const requestId = selectionRequest.current + 1;
      selectionRequest.current = requestId;
      setCompanySelectionPending(true);
      setCompanySelectionError(null);
      void fetch("/api/company-session", {
        method: "DELETE",
        cache: "no-store",
        credentials: "include",
      })
        .then(async (response) => {
          const raw = await response.json().catch(() => null);
          const body = isRecordValue(raw) ? raw : {};
          if (!response.ok) {
            throw new Error(isStringValue(body.error) ? body.error : "Company OS rejected session deactivation");
          }
          if (selectionRequest.current !== requestId) return;
          setCompanyId(null);
          setCompanySession(null);
          await qc.invalidateQueries({ queryKey: ["hsm"] });
        })
        .catch((error) => {
          if (selectionRequest.current !== requestId) return;
          setCompanySelectionError(error instanceof Error ? error.message : String(error));
        })
        .finally(() => {
          if (selectionRequest.current === requestId) setCompanySelectionPending(false);
        });
      return;
    }
    if (requestedCompanyId === companySession?.companyId) {
      setCompanyId(requestedCompanyId);
      setCompanySelectionError(null);
      return;
    }

    const requestId = selectionRequest.current + 1;
    selectionRequest.current = requestId;
    setCompanySelectionPending(true);
    setCompanySelectionError(null);
    void fetch("/api/company-session", {
      method: "POST",
      cache: "no-store",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ companyId: requestedCompanyId }),
    })
      .then(async (response) => {
        const raw = await response.json().catch(() => null);
        const body = isRecordValue(raw) ? raw : {};
        if (!response.ok) {
          throw new Error(isStringValue(body.error) ? body.error : "Company OS rejected the company selection");
        }
        const verifiedCompanyId = isStringValue(body.company_id) ? body.company_id.trim() : "";
        const principal = isStringValue(body.principal) ? body.principal.trim() : "";
        if (verifiedCompanyId !== requestedCompanyId || !principal) {
          throw new Error("Company OS returned a mismatched active-company session");
        }
        if (selectionRequest.current !== requestId) return;
        setCompanyId(verifiedCompanyId);
        setCompanySession({
          companyId: verifiedCompanyId,
          principal,
          role: isStringValue(body.role) ? body.role : null,
        });
        await qc.invalidateQueries({ queryKey: ["hsm"] });
      })
      .catch((error) => {
        if (selectionRequest.current !== requestId) return;
        setCompanySelectionError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (selectionRequest.current === requestId) setCompanySelectionPending(false);
      });
  }, [companySession?.companyId, qc]);

  selectCompanyRef.current = selectCompany;

  const requestCompanyAccess = useCallback(async (companyLocator: string, note?: string) => {
    setCompanySelectionPending(true);
    setCompanySelectionError(null);
    try {
      const response = await fetch("/api/human-access/access-requests", {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ companyLocator, note }),
      });
      const raw = await response.json().catch(() => null);
      const body = isRecordValue(raw) ? raw : {};
      if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Access request could not be submitted");
      return true;
    } catch (error) {
      setCompanySelectionError(error instanceof Error ? error.message : String(error));
      return false;
    } finally {
      setCompanySelectionPending(false);
    }
  }, []);

  const acceptCompanyInvitation = useCallback(async (code: string) => {
    setCompanySelectionPending(true);
    setCompanySelectionError(null);
    try {
      const response = await fetch("/api/human-access/invitations/accept", {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code }),
      });
      const raw = await response.json().catch(() => null);
      const body = isRecordValue(raw) ? raw : {};
      if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "This invitation cannot be used");
      window.location.reload();
      return true;
    } catch (error) {
      setCompanySelectionError(error instanceof Error ? error.message : String(error));
      return false;
    } finally {
      setCompanySelectionPending(false);
    }
  }, []);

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
      setCompanyId: selectCompany,
      companySession,
      companySelectionPending,
      companySelectionError,
      requestCompanyAccess,
      acceptCompanyInvitation,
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
      selectCompany,
      companySession,
      companySelectionPending,
      companySelectionError,
      requestCompanyAccess,
      acceptCompanyInvitation,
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
