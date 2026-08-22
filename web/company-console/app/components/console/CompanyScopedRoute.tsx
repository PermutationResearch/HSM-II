"use client";

import { useEffect, useMemo } from "react";
import Link from "next/link";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  companyScopedAgentHref,
  companyScopedRunHref,
  companyScopedWorkflowHref,
  type CompanyScopedResource,
} from "@/app/lib/company-scoped-routes";

export function useCompanyScope(companySlug: string | null) {
  const { companies, companiesLoading, companiesError, setCompanyId } = useWorkspace();
  const company = useMemo(
    () => (companySlug ? companies.find((candidate) => candidate.slug === companySlug) ?? null : null),
    [companies, companySlug],
  );

  useEffect(() => {
    if (company) setCompanyId(company.id);
  }, [company, setCompanyId]);

  return { company, companiesLoading, companiesError };
}

type CompanyScopeChooserProps = {
  companySlug?: string | null;
  resource: CompanyScopedResource;
  resourceId: string;
  query?: URLSearchParams | string | null;
};

function detailHref(resource: CompanyScopedResource, companySlug: string, resourceId: string, query?: URLSearchParams | string | null): string {
  if (resource === "runs") return companyScopedRunHref(companySlug, resourceId, query);
  if (resource === "agents") return companyScopedAgentHref(companySlug, resourceId, query);
  return companyScopedWorkflowHref(companySlug, resourceId, query);
}

export function CompanyScopeChooser({ companySlug, resource, resourceId, query }: CompanyScopeChooserProps) {
  const { companies, companiesLoading, companiesError } = useWorkspace();

  if (companiesLoading) {
    return <Skeleton className="h-40 w-full rounded-xl border border-admin-border" />;
  }

  if (companiesError) {
    return (
      <div role="alert" className="pc-panel border-destructive/40 p-4 text-sm text-destructive">
        Company scope could not be loaded: {companiesError.message}
      </div>
    );
  }

  const heading = companySlug ? "Unknown company scope" : "Choose a company";
  const description = companySlug
    ? `The company slug “${companySlug}” is not available in this workspace. Choose the company that owns this ${resource.slice(0, -1)} link.`
    : `This legacy ${resource.slice(0, -1)} link has no durable company scope. Choose the company before opening it.`;

  return (
    <div className="pc-panel space-y-4 p-5" data-testid="company-scope-chooser">
      <div>
        <p className="pc-page-eyebrow">Tenant boundary</p>
        <h1 className="pc-page-title text-xl">{heading}</h1>
        <p className="pc-page-desc">{description}</p>
      </div>
      {companies.length === 0 ? (
        <p className="text-sm text-muted-foreground">No companies are available for this account.</p>
      ) : (
        <div className="grid gap-2 sm:grid-cols-2">
          {companies.map((company) => (
            <Link
              key={company.id}
              href={detailHref(resource, company.slug, resourceId, query)}
              className="rounded-lg border border-admin-border p-3 transition-colors hover:bg-muted/40"
            >
              <span className="block text-sm font-medium text-foreground">{company.display_name}</span>
              <span className="mt-1 block font-mono text-[10px] text-muted-foreground">{company.slug}</span>
            </Link>
          ))}
        </div>
      )}
    </div>
  );
}
