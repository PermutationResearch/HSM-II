"use client";

import { useState } from "react";
import { Loader2, Radar } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import type { IntegrationDiscoveryDocument } from "@/app/lib/integration-discovery";
import type { IntegrationImportReceipt } from "@/app/lib/integration-import";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { ConnectorBrandMark } from "@/app/components/workspace/ConnectorBrandMark";

type Props = {
  companyId: string;
};

type DiscoveryResponse = {
  schema: string;
  results: IntegrationDiscoveryDocument[];
};

type ImportState = {
  providerKey: string;
  pending: boolean;
  dryRun: boolean;
  receipts: IntegrationImportReceipt[];
  error?: string;
};

export function CompanyIntegrationDiscoveryPanel({ companyId }: Props) {
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [results, setResults] = useState<IntegrationDiscoveryDocument[] | null>(null);
  const [importState, setImportState] = useState<ImportState | null>(null);

  async function runDiscovery(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = query.trim();
    if (!trimmed) return;
    setLoading(true);
    setError(null);
    setImportState(null);
    try {
      const response = await fetch(
        `/api/integrations-discovery?q=${encodeURIComponent(trimmed)}&limit=6`,
        { cache: "no-store" },
      );
      if (!response.ok) throw new Error(`discovery failed (HTTP ${response.status})`);
      // SAFETY: the discovery endpoint returns the versioned DiscoveryResponse envelope after the successful status check.
      const body = (await response.json()) as DiscoveryResponse;
      setResults(body.results ?? []);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "discovery request failed");
      setResults(null);
    } finally {
      setLoading(false);
    }
  }

  async function runImport(providerKey: string, dryRun: boolean) {
    setImportState({ providerKey, pending: true, dryRun, receipts: [] });
    try {
      const response = await fetch("/api/integrations-discovery/import", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ providerKey, reviewed: true, companyId, dryRun }),
      });
      const raw = await response.json();
      const body = isRecordValue(raw) ? raw : {};
      const result = isRecordValue(body.result) ? body.result : {};
      const receipts = Array.isArray(result.receipts) ? result.receipts.filter(isRecordValue) : [];
      if (!response.ok) {
        setImportState({
          providerKey,
          pending: false,
          dryRun,
          receipts,
          error: isStringValue(body.error) ? body.error : `import failed (HTTP ${response.status})`,
        });
        return;
      }
      setImportState({
        providerKey,
        pending: false,
        dryRun,
        receipts,
      });
    } catch (cause) {
      setImportState({
        providerKey,
        pending: false,
        dryRun,
        receipts: [],
        error: cause instanceof Error ? cause.message : "import request failed",
      });
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Radar className="h-4 w-4" aria-hidden />
          Integration discovery
        </CardTitle>
        <CardDescription>
          Search the governed catalog for a service, review its surfaces and credential expectations,
          then import it as a secret-free connector draft plus a health-check bead. Importing never
          stores credentials — connect those in API secrets afterwards.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <form onSubmit={runDiscovery} className="flex flex-wrap items-end gap-2">
          <div className="min-w-64 flex-1 space-y-1">
            <Label htmlFor="integration-discovery-query">Service or intent</Label>
            <Input
              id="integration-discovery-query"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="stripe billing refunds, github, slack alerts…"
            />
          </div>
          <Button type="submit" disabled={loading || !query.trim()}>
            {loading ? <Loader2 className="mr-2 h-4 w-4 animate-spin" aria-hidden /> : null}
            Discover
          </Button>
        </form>

        <div aria-live="polite" className="space-y-4">
          {error ? (
            <p className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm">{error}</p>
          ) : null}

          {results !== null && results.length === 0 && !error ? (
            <p className="text-sm text-muted-foreground">No integrations matched that query.</p>
          ) : null}

          {results?.map((document) => (
            <article
              key={document.providerKey}
              className="space-y-3 rounded-lg border border-admin-border p-4"
              aria-label={`${document.label} integration`}
            >
              <div className="flex flex-wrap items-center gap-3">
                <ConnectorBrandMark brandKey={document.providerKey} label={document.label} size="sm" />
                <h3 className="text-sm font-semibold">{document.label}</h3>
                <Badge variant="outline">{document.category}</Badge>
                <Badge variant={document.policy.riskLevel === "high" ? "destructive" : "secondary"}>
                  risk: {document.policy.riskLevel}
                </Badge>
                <span className="text-xs text-muted-foreground">
                  confidence {(document.confidence * 100).toFixed(0)}%
                </span>
              </div>
              <div className="flex flex-wrap gap-1">
                {document.surfaces.map((surface) => (
                  <Badge key={`${document.providerKey}-${surface.kind}-${surface.label}`} variant="outline">
                    {surface.kind}
                  </Badge>
                ))}
              </div>
              {document.credentials.length ? (
                <p className="text-xs text-muted-foreground">
                  Credentials via {document.credentials.map((cred) => cred.envVars.join(", ")).filter(Boolean).join("; ") || "connector account"} — never pasted into prompts.
                </p>
              ) : null}
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={importState?.pending === true}
                  onClick={() => runImport(document.providerKey, true)}
                >
                  Dry-run import
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={importState?.pending === true}
                  onClick={() => runImport(document.providerKey, false)}
                >
                  {importState?.pending && importState.providerKey === document.providerKey ? (
                    <Loader2 className="mr-2 h-4 w-4 animate-spin" aria-hidden />
                  ) : null}
                  Import draft + health-check bead
                </Button>
              </div>

              {importState && importState.providerKey === document.providerKey && !importState.pending ? (
                <div className="space-y-2 rounded-md border border-admin-border bg-muted/30 p-3">
                  <p className="text-xs font-medium">
                    {importState.error
                      ? `Import failed: ${importState.error}`
                      : importState.dryRun
                        ? "Dry-run receipts"
                        : "Import receipts"}
                  </p>
                  <ul className="space-y-1 text-xs text-muted-foreground">
                    {importState.receipts.map((receipt, index) => (
                      <li key={`${receipt.type}-${index}`} className="flex items-start gap-2">
                        <Badge
                          variant={
                            receipt.status === "created"
                              ? "default"
                              : receipt.status === "failed"
                                ? "destructive"
                                : "outline"
                          }
                        >
                          {receipt.status}
                        </Badge>
                        <span>{receipt.summary}</span>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
            </article>
          ))}
        </div>
      </CardContent>
    </Card>
  );
}
