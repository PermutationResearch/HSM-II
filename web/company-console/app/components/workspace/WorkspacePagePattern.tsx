import Link from "next/link";
import type { ReactNode } from "react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { routeStateVariant, type WorkspaceRouteState } from "@/app/lib/workspace-page-contract";

export function WorkspacePagePattern({
  eyebrow,
  title,
  description,
  routeState,
  children,
}: {
  eyebrow: string;
  title: string;
  description: string;
  routeState: WorkspaceRouteState;
  children: ReactNode;
}) {
  const headingId = `workspace-page-${title.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
  const actionDisabled = !!routeState.primaryAction.disabledReason;
  const requirementCount = routeState.requirements.filter((item) => item.met).length;
  const evidenceCount = routeState.evidence.filter((item) => item.available).length;

  return (
    <section className="pc-page-pattern space-y-4" aria-labelledby={headingId}>
      <div className="pc-page-pattern__header">
        <div className="min-w-0">
          <p className="pc-page-eyebrow">{eyebrow}</p>
          <h1 id={headingId} className="pc-page-title">
            {title}
          </h1>
          <p className="pc-page-desc">{description}</p>
        </div>
        <div className="pc-page-pattern__action" aria-label="Primary action">
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">Primary action</p>
          <Button asChild={!actionDisabled} disabled={actionDisabled} size="sm" className="mt-1.5">
            {actionDisabled ? <span>{routeState.primaryAction.label}</span> : <Link href={routeState.primaryAction.href}>{routeState.primaryAction.label}</Link>}
          </Button>
          {routeState.primaryAction.disabledReason ? (
            <p className="mt-2 text-[11px] text-muted-foreground">{routeState.primaryAction.disabledReason}</p>
          ) : null}
        </div>
      </div>

      <div className="pc-page-pattern__summary" aria-label="Current operational state">
        <div className="pc-page-pattern__state">
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">Current state</p>
          <div className="flex flex-wrap items-center gap-2">
            <Badge variant={routeStateVariant(routeState.kind)} className="font-mono text-[10px]">
              {routeState.label}
            </Badge>
            <p className="text-sm text-muted-foreground">{routeState.detail}</p>
          </div>
        </div>

        <div className="pc-page-pattern__disclosures">
          <details className="pc-page-pattern__section">
            <summary>
              <span>Requirements</span>
              <small>{requirementCount}/{routeState.requirements.length} ready</small>
            </summary>
            <ul>
              {routeState.requirements.map((item) => (
                <li key={item.label}>
                  <span aria-hidden>{item.met ? "OK" : "Need"}</span>
                  <span>{item.label}</span>
                  {item.detail ? <small>{item.detail}</small> : null}
                </li>
              ))}
            </ul>
          </details>

          <details className="pc-page-pattern__section">
            <summary>
              <span>Evidence</span>
              <small>{evidenceCount}/{routeState.evidence.length} available</small>
            </summary>
            <ul>
              {routeState.evidence.map((item) => (
                <li key={item.label}>
                  <span aria-hidden>{item.available ? "OK" : "Missing"}</span>
                  <span>{item.label}</span>
                  {item.detail ? <small>{item.detail}</small> : null}
                </li>
              ))}
            </ul>
          </details>

          <details className="pc-page-pattern__section">
            <summary>
              <span>Recovery</span>
              <small>{routeState.recovery.length} path{routeState.recovery.length === 1 ? "" : "s"}</small>
            </summary>
            <ul>
              {routeState.recovery.map((item) => (
                <li key={item.label}>
                  {item.href ? <Link href={item.href}>{item.label}</Link> : <span>{item.label}</span>}
                  {item.detail ? <small>{item.detail}</small> : null}
                </li>
              ))}
            </ul>
          </details>
        </div>
      </div>

      {children}
    </section>
  );
}
