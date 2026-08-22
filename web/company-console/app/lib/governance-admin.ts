"use client";

import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { asObject } from "@/app/lib/runtime-contract";
import { isBooleanValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue, JsonObject } from "@/app/lib/json-value";

export type GovernancePolicy = {
  enforce_delegation: boolean;
  require_principal_token: boolean;
  delegation_source?: string;
  principal_token_source?: string;
};

export type PrincipalToken = {
  id: string;
  principal: string;
  status: string;
  created_by?: string;
  created_at?: string;
  expires_at?: string | null;
  last_used_at?: string | null;
};

export type Delegation = {
  id: string;
  grantor: string;
  grantee: string;
  action_scope: string;
  status: string;
  effective: boolean;
  created_at?: string;
  expires_at?: string | null;
};

export type DelegationExpiryAlert = {
  id: string;
  delegation_id: string;
  grantor: string;
  grantee: string;
  action_scope: string;
  expires_at: string;
  threshold_seconds: number;
  remaining_seconds: number;
  as_of: string;
  created_at: string;
  actionable: boolean;
};

export type DelegationExpiryWarningWindow = {
  threshold_seconds: number;
  created_at?: string;
};

export type IssuedToken = PrincipalToken & {
  token: string;
  rotated_authenticated_token?: boolean;
  authenticated_token_id?: string | null;
};

function root(apiBase: string, companyId: string) {
  void apiBase;
  // Governance always traverses the same-origin proxy so Rust transport
  // credentials and the HttpOnly principal session stay out of browser JS.
  return `/api/company/companies/${encodeURIComponent(companyId)}/work-packages`;
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, {
    ...init,
    headers: { "content-type": "application/json", ...init?.headers },
  });
  const body = asObject(await response.json().catch(() => ({}))) ?? {};
  if (!response.ok) {
    const message = isStringValue(body.error) ? body.error : `Governance request failed (${response.status})`;
    throw new Error(message);
  }
  // SAFETY: each request caller supplies the endpoint-owned response type for this parsed JSON object.
  return body as T;
}

function policyValue(value: JsonValue): boolean {
  if (isBooleanValue(value)) return value;
  if (isRecordValue(value)) {
    return value.effective === true;
  }
  return false;
}

function policySource(value: JsonValue): string | undefined {
  if (!isRecordValue(value)) return undefined;
  const source = value.source;
  return isStringValue(source) ? source : undefined;
}

export function useGovernancePolicy(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "governance-policy", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async () => {
      const id = companyId;
      if (!id) throw new Error("Company is required to load governance policy");
      const body = await request<{ policy?: JsonObject }>(`${root(apiBase, id)}/policy`);
      const policy = body.policy ?? {};
      return {
        enforce_delegation: policyValue(policy.enforce_delegation),
        require_principal_token: policyValue(policy.require_principal_token),
        delegation_source: policySource(policy.enforce_delegation),
        principal_token_source: policySource(policy.require_principal_token),
      } satisfies GovernancePolicy;
    },
  });
}

export function usePrincipalTokens(apiBase: string, companyId: string | null) {
  const query = useInfiniteQuery({
    queryKey: ["hsm", "principal-tokens", apiBase, companyId],
    enabled: !!companyId,
    // SAFETY: React Query uses a nullable cursor for the first and subsequent pages.
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => {
      const id = companyId;
      if (!id) throw new Error("Company is required to load principal tokens");
      const params = new URLSearchParams({ limit: "200" });
      if (pageParam) params.set("cursor", pageParam);
      return request<{ tokens?: PrincipalToken[]; next_cursor?: string | null; usable_admin_token_count?: number }>(
        `${root(apiBase, id)}/principal-tokens?${params}`,
      );
    },
    getNextPageParam: (lastPage) => lastPage.next_cursor ?? undefined,
  });
  return {
    ...query,
    data: query.data?.pages.flatMap((page) => page.tokens ?? []),
    usableAdminTokenCount: query.data?.pages[0]?.usable_admin_token_count ?? 0,
  };
}

export function useDelegations(apiBase: string, companyId: string | null) {
  const query = useInfiniteQuery({
    queryKey: ["hsm", "delegations", apiBase, companyId],
    enabled: !!companyId,
    // SAFETY: React Query uses a nullable cursor for the first and subsequent pages.
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => {
      const id = companyId;
      if (!id) throw new Error("Company is required to load delegations");
      const params = new URLSearchParams({ limit: "200" });
      if (pageParam) params.set("cursor", pageParam);
      return request<{ delegations?: Delegation[]; next_cursor?: string | null }>(
        `${root(apiBase, id)}/delegations?${params}`,
      );
    },
    getNextPageParam: (lastPage) => lastPage.next_cursor ?? undefined,
  });
  return { ...query, data: query.data?.pages.flatMap((page) => page.delegations ?? []) };
}

export function useDelegationExpiryAlerts(apiBase: string, companyId: string | null) {
  const query = useInfiniteQuery({
    queryKey: ["hsm", "delegation-expiry-alerts", apiBase, companyId],
    enabled: !!companyId,
    // SAFETY: React Query uses a nullable cursor for the first and subsequent pages.
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => {
      const id = companyId;
      if (!id) throw new Error("Company is required to load delegation expiry alerts");
      const params = new URLSearchParams({ limit: "200" });
      if (pageParam) params.set("cursor", pageParam);
      return request<{ alerts?: DelegationExpiryAlert[]; next_cursor?: string | null }>(
        `${root(apiBase, id)}/delegation-expiry-alerts?${params}`,
      );
    },
    getNextPageParam: (lastPage) => lastPage.next_cursor ?? undefined,
  });
  return { ...query, data: query.data?.pages.flatMap((page) => page.alerts ?? []) };
}

export function useDelegationExpiryWarningWindows(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "delegation-expiry-warning-windows", apiBase, companyId],
    enabled: !!companyId,
    queryFn: () => {
      const id = companyId;
      if (!id) throw new Error("Company is required to load delegation expiry windows");
      return request<{ windows?: DelegationExpiryWarningWindow[]; default_threshold_seconds?: number }>(
        `${root(apiBase, id)}/delegation-expiry-warning-windows`,
      );
    },
  });
}

export function useGovernanceMutations(
  apiBase: string,
  companyId: string | null,
  auth?: { principal?: string },
) {
  const queryClient = useQueryClient();
  const base = companyId ? root(apiBase, companyId) : "";
  const invalidate = () => queryClient.invalidateQueries({ queryKey: ["hsm"] });
  const governedBody = <Payload extends object>(payload?: Payload) => {
    const body = payload ? { ...payload } : {};
    if (auth?.principal) return { ...body, actor: auth.principal };
    return body;
  };
  const post = <T, Payload extends object = Record<never, never>>(path: string, payload?: Payload) =>
    request<T>(`${base}${path}`, { method: "POST", body: JSON.stringify(governedBody(payload)) });

  return {
    updatePolicy: useMutation({
      mutationFn: (policy: GovernancePolicy & { actor?: string }) =>
        request(`${base}/policy`, { method: "PATCH", body: JSON.stringify(governedBody(policy)) }),
      onSuccess: invalidate,
    }),
    issueToken: useMutation({
      gcTime: 0,
      mutationFn: (payload: { principal: string; expiresInHours?: number; actor?: string }) =>
        post<{ token: string; token_id: string; principal: string; expires_at?: string | null }>("/principal-tokens", payload),
      onSuccess: invalidate,
    }),
    revokeToken: useMutation({
      mutationFn: (tokenId: string) => post(`/principal-tokens/${encodeURIComponent(tokenId)}/revoke`),
      onSuccess: invalidate,
    }),
    rotateToken: useMutation({
      gcTime: 0,
      mutationFn: (tokenId: string) =>
        post<{ token: string; token_id: string; principal: string; expires_at?: string | null; rotated_authenticated_token?: boolean; authenticated_token_id?: string | null }>(
          `/principal-tokens/${encodeURIComponent(tokenId)}/rotate`,
        ),
      onSuccess: invalidate,
    }),
    grantDelegation: useMutation({
      mutationFn: (payload: { grantor: string; grantee: string; actionScope: string; expiresInHours?: number; actor?: string }) =>
        post<{ delegation?: Delegation }>("/delegations", payload),
      onSuccess: invalidate,
    }),
    revokeDelegation: useMutation({
      mutationFn: (delegationId: string) => post(`/delegations/${encodeURIComponent(delegationId)}/revoke`),
      onSuccess: invalidate,
    }),
    updateDelegationExpiryWarningWindow: useMutation({
      mutationFn: (payload: { thresholdSeconds: number; enabled: boolean; actor?: string }) =>
        request(`${base}/delegation-expiry-warning-windows`, {
          method: "PATCH",
          body: JSON.stringify(governedBody({
            threshold_seconds: payload.thresholdSeconds,
            enabled: payload.enabled,
          })),
        }),
      onSuccess: invalidate,
    }),
  };
}
