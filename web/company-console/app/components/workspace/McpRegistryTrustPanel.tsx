"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, ShieldCheck, ShieldAlert } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  fetchRegistryConnectors,
  launchLine,
  trustRegistryConnector,
  type RegistryConnector,
} from "@/app/lib/mcp-registry-trust";

type CardProps = {
  connector: RegistryConnector;
  pending: boolean;
  error: string | null;
  onTrust: (connector: RegistryConnector) => void;
};

/**
 * One registered MCP server and, while untrusted, the review a person gives
 * before it may reach this host. Trust stays disabled until the reviewer
 * confirms they read the exact launch line and digest that will be trusted.
 */
export function McpConnectorTrustCard({ connector, pending, error, onTrust }: CardProps) {
  const [reviewed, setReviewed] = useState(false);
  const trusted = connector.trustState === "trusted";
  const reviewId = `mcp-trust-review-${connector.key}`;

  return (
    <article className="space-y-3 rounded-lg border border-admin-border p-4" aria-label={connector.label}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="text-sm font-medium">{connector.label}</h3>
          <p className="text-xs text-muted-foreground">{connector.key}</p>
        </div>
        {trusted ? (
          <Badge variant="secondary">
            <ShieldCheck className="mr-1 h-3.5 w-3.5" aria-hidden />
            Trusted
          </Badge>
        ) : (
          <Badge variant="outline">
            <ShieldAlert className="mr-1 h-3.5 w-3.5" aria-hidden />
            Untrusted
          </Badge>
        )}
      </div>

      <dl className="grid gap-1 text-xs sm:grid-cols-[8rem_1fr]">
        <dt className="text-muted-foreground">Runs</dt>
        <dd>
          <code className="break-all">{launchLine(connector)}</code>
        </dd>
        <dt className="text-muted-foreground">Transport</dt>
        <dd>{connector.transport}</dd>
        <dt className="text-muted-foreground">Environment</dt>
        <dd>{connector.envRefs.length > 0 ? connector.envRefs.join(", ") : "none"}</dd>
        <dt className="text-muted-foreground">Registered by</dt>
        <dd>{connector.createdBy}</dd>
        <dt className="text-muted-foreground">Digest</dt>
        <dd>
          <code className="break-all">{connector.sourceDigest}</code>
        </dd>
      </dl>

      {trusted ? (
        <p className="text-xs text-muted-foreground">
          Trusted by {connector.trustedBy ?? "unknown"}
          {connector.trustedAt ? ` at ${connector.trustedAt}` : ""}.
        </p>
      ) : (
        <div className="space-y-2">
          <label htmlFor={reviewId} className="flex items-start gap-2 text-xs">
            <input
              id={reviewId}
              type="checkbox"
              className="mt-0.5"
              checked={reviewed}
              onChange={(event) => setReviewed(event.target.checked)}
            />
            <span>
              I reviewed what this server runs and the digest above, and I let it reach this host. The person who
              registered it cannot trust it.
            </span>
          </label>
          <Button type="button" size="sm" disabled={!reviewed || pending} onClick={() => onTrust(connector)}>
            {pending ? <Loader2 className="mr-1 h-4 w-4 animate-spin" aria-hidden /> : null}
            Trust
          </Button>
        </div>
      )}

      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}
    </article>
  );
}

export function McpRegistryTrustPanel({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const queryClient = useQueryClient();
  const queryKey = ["hsm", "mcp-registry", apiBase, companyId];
  const registry = useQuery({
    queryKey,
    queryFn: () => fetchRegistryConnectors(fetch, apiBase, companyId),
  });
  const [errors, setErrors] = useState<Record<string, string>>({});
  const trust = useMutation({
    mutationFn: (connector: RegistryConnector) => trustRegistryConnector(fetch, apiBase, companyId, connector),
    onSuccess: (result, connector) => {
      setErrors((current) => ({ ...current, [connector.key]: result.ok ? "" : result.message }));
      void queryClient.invalidateQueries({ queryKey });
    },
    onError: (cause, connector) => {
      setErrors((current) => ({
        ...current,
        [connector.key]: cause instanceof Error ? cause.message : "Trust request failed.",
      }));
    },
  });

  return (
    <section className="space-y-4">
      <div className="space-y-1">
        <h2 className="text-base font-medium">MCP servers</h2>
        <p className="max-w-2xl text-sm text-muted-foreground">
          Servers this company registered. A new server cannot connect or run tools until a person other than the one
          who registered it reviews and trusts it.
        </p>
      </div>
      {registry.isLoading ? <p className="text-sm text-muted-foreground">Loading MCP servers…</p> : null}
      {registry.error ? (
        <p role="alert" className="text-sm text-destructive">
          {registry.error instanceof Error ? registry.error.message : String(registry.error)}
        </p>
      ) : null}
      {registry.data && registry.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">No company MCP servers are registered.</p>
      ) : null}
      {registry.data?.map((connector) => (
        <McpConnectorTrustCard
          key={`${connector.key}:${connector.sourceDigest}`}
          connector={connector}
          pending={trust.isPending && trust.variables?.key === connector.key}
          error={errors[connector.key] || null}
          onTrust={(target) => trust.mutate(target)}
        />
      ))}
    </section>
  );
}
