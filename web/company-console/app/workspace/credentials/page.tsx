"use client";

import { Suspense } from "react";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useSearchParams } from "next/navigation";
import { CompanyCredentialsPanel } from "@/app/components/workspace/CompanyCredentialsPanel";
import { CompanyConnectorIntegrationsPanel } from "@/app/components/workspace/CompanyConnectorIntegrationsPanel";
import { CompanyIntegrationDiscoveryPanel } from "@/app/components/workspace/CompanyIntegrationDiscoveryPanel";
import { PluginConnectorConfigPanel } from "@/app/components/workspace/PluginConnectorConfigPanel";
import { ExecutorCatalogPanel } from "@/app/components/workspace/ExecutorCatalogPanel";
import { McpRegistryTrustPanel } from "@/app/components/workspace/McpRegistryTrustPanel";
import { useCompanyCredentials } from "@/app/lib/hsm-queries";

export default function WorkspaceCredentialsPage() {
  const { apiBase, companyId } = useWorkspace();
  return (
    <Suspense fallback={<Skeleton className="h-80 rounded-3xl" />}>
      <CredentialsContent apiBase={apiBase} companyId={companyId} />
    </Suspense>
  );
}

function CredentialsContent({ apiBase, companyId }: { apiBase: string; companyId: string | null }) {
  const searchParams = useSearchParams();
  const focusConnector = searchParams.get("connector")?.trim() || undefined;
  const requestedTab = searchParams.get("tab");
  const initialTab = ["secrets", "integrations", "mcp", "executor", "discovery", "plugins"].includes(requestedTab ?? "")
    ? requestedTab ?? "secrets"
    : "secrets";
  const { data: credentials = [], isLoading, error } = useCompanyCredentials(apiBase, companyId);

  if (!companyId) {
    return <p className="pc-page-desc">Select a company in the header.</p>;
  }

  if (error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">
        {error instanceof Error ? error.message : String(error)}
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Workspace</p>
        <h1 className="pc-page-title">Connectors</h1>
        <p className="max-w-2xl text-sm leading-relaxed text-muted-foreground">
          API secrets, OAuth-linked accounts, session templates, triggers, and discovery — one place
          for integration control.
        </p>
      </div>

      <Tabs defaultValue={initialTab} className="w-full">
        <TabsList className="mb-4">
          <TabsTrigger value="secrets">API secrets</TabsTrigger>
          <TabsTrigger value="integrations">Accounts &amp; automations</TabsTrigger>
          <TabsTrigger value="mcp">MCP servers</TabsTrigger>
          <TabsTrigger value="executor">Executor catalog</TabsTrigger>
          <TabsTrigger value="discovery">Discovery</TabsTrigger>
          <TabsTrigger value="plugins">Plugin config</TabsTrigger>
        </TabsList>
        <TabsContent value="secrets">
          {isLoading ? (
            <Skeleton className="h-80 rounded-3xl" />
          ) : (
            <CompanyCredentialsPanel apiBase={apiBase} companyId={companyId} credentials={credentials} />
          )}
        </TabsContent>
        <TabsContent value="integrations">
          <CompanyConnectorIntegrationsPanel
            apiBase={apiBase}
            companyId={companyId}
            focusConnector={focusConnector}
          />
        </TabsContent>
        <TabsContent value="mcp">
          <McpRegistryTrustPanel apiBase={apiBase} companyId={companyId} />
        </TabsContent>
        <TabsContent value="executor">
          <ExecutorCatalogPanel apiBase={apiBase} />
        </TabsContent>
        <TabsContent value="discovery">
          <CompanyIntegrationDiscoveryPanel companyId={companyId} />
        </TabsContent>
        <TabsContent value="plugins">
          <PluginConnectorConfigPanel />
        </TabsContent>
      </Tabs>
    </div>
  );
}
