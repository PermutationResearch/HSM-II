"use client";

import { Suspense } from "react";
import { useParams, useSearchParams } from "next/navigation";
import { VerifiedRunTimeline } from "@/app/components/console/VerifiedRunTimeline";
import { RunLiveAttachPane } from "@/app/components/console/RunLiveAttachPane";
import { RunSurfacesPanel } from "@/app/components/console/RunSurfacesPanel";
import { CompanyScopeChooser, useCompanyScope } from "@/app/components/console/CompanyScopedRoute";

function WorkspaceVerifiedRunPageContent() {
  const params = useParams<{ companySlug?: string; runId?: string }>();
  const searchParams = useSearchParams();
  const companySlug = params.companySlug ?? "";
  const runId = params.runId ?? "";
  const { company } = useCompanyScope(companySlug || null);

  if (!company) {
    return <CompanyScopeChooser companySlug={companySlug} resource="runs" resourceId={runId} query={searchParams} />;
  }

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Evidence</p>
        <h1 className="pc-page-title">Verified run</h1>
        <p className="pc-page-desc">
          Follow canonical node state, evidence, spend, approvals, snapshots, rewind points, forks, and legal actions as one server-authored story.
        </p>
      </div>
      <RunLiveAttachPane companyId={company.id} runId={runId} />
      <RunSurfacesPanel companyId={company.id} runId={runId} />
      <VerifiedRunTimeline runId={runId} companyId={company.id} />
    </div>
  );
}

export default function WorkspaceVerifiedRunPage() {
  return (
    <Suspense fallback={<div className="space-y-3"><div className="h-10 w-64 animate-pulse rounded bg-muted" /><div className="h-72 w-full animate-pulse rounded-lg bg-muted" /></div>}>
      <WorkspaceVerifiedRunPageContent />
    </Suspense>
  );
}
