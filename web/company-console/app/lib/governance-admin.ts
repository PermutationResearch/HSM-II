"use client";

import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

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
  const body = (await response.json().catch(() => ({}))) as Record<string, unknown>;
  if (!response.ok) {
    const message = typeof body.error === "string" ? body.error : `Governance request failed (${response.status})`;
    throw new Error(message);
  }
  return body as T;
}

function policyValue(value: unknown): boolean {
  if (typeof value === "boolean") return value;
  if (value && typeof value === "object" && "effective" in value) {
    return (value as { effective?: unknown }).effective === true;
  }
  return false;
}

function policySource(value: unknown): string | undefined {
  if (!value || typeof value !== "object" || !("source" in value)) return undefined;
  const source = (value as { source?: unknown }).source;
  return typeof source === "string" ? source : undefined;
}

export function useGovernancePolicy(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "governance-policy", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async () => {
      const body = await request<{ policy?: Record<string, unknown> }>(`${root(apiBase, companyId!)}/policy`);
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
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => {
      const params = new URLSearchParams({ limit: "200" });
      if (pageParam) params.set("cursor", pageParam);
      return request<{ tokens?: PrincipalToken[]; next_cursor?: string | null; usable_admin_token_count?: number }>(
        `${root(apiBase, companyId!)}/principal-tokens?${params}`,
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
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => {
      const params = new URLSearchParams({ limit: "200" });
      if (pageParam) params.set("cursor", pageParam);
      return request<{ delegations?: Delegation[]; next_cursor?: string | null }>(
        `${root(apiBase, companyId!)}/delegations?${params}`,
      );
    },
    getNextPageParam: (lastPage) => lastPage.next_cursor ?? undefined,
  });
  return { ...query, data: query.data?.pages.flatMap((page) => page.delegations ?? []) };
}

export function useGovernanceMutations(
  apiBase: string,
  companyId: string | null,
  auth?: { principal?: string },
) {
  const queryClient = useQueryClient();
  const base = companyId ? root(apiBase, companyId) : "";
  const invalidate = () => queryClient.invalidateQueries({ queryKey: ["hsm"] });
  const governedBody = (payload?: unknown) => ({
    ...(payload && typeof payload === "object" ? payload : {}),
    ...(auth?.principal ? { actor: auth.principal } : {}),
  });
  const post = <T,>(path: string, payload?: unknown) =>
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
  };
}
