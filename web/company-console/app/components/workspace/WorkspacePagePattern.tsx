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
        <div className="pc-page-pattern__action" aria-label="One obvious next action">
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">One obvious next action</p>
          <Button asChild={!actionDisabled} disabled={actionDisabled} size="sm" className="mt-2">
            {actionDisabled ? <span>{routeState.primaryAction.label}</span> : <Link href={routeState.primaryAction.href}>{routeState.primaryAction.label}</Link>}
          </Button>
          {routeState.primaryAction.disabledReason ? (
            <p className="mt-2 text-[11px] text-muted-foreground">{routeState.primaryAction.disabledReason}</p>
          ) : null}
        </div>
      </div>

      <div className="pc-page-pattern__summary" role="status" aria-label="Current state">
        <div className="pc-page-pattern__state">
          <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">Current state</p>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <Badge variant={routeStateVariant(routeState.kind)} className="font-mono text-[10px]">
              {routeState.label}
            </Badge>
            <p className="text-sm text-muted-foreground">{routeState.detail}</p>
          </div>
        </div>

        <div className="pc-page-pattern__section" aria-label="Requirements">
          <h2>Requirements</h2>
          <ul>
            {routeState.requirements.map((item) => (
              <li key={item.label}>
                <span aria-hidden>{item.met ? "OK" : "Need"}</span>
                <span>{item.label}</span>
                {item.detail ? <small>{item.detail}</small> : null}
              </li>
            ))}
          </ul>
        </div>

        <div className="pc-page-pattern__section" aria-label="Evidence">
          <h2>Evidence</h2>
          <ul>
            {routeState.evidence.map((item) => (
              <li key={item.label}>
                <span aria-hidden>{item.available ? "OK" : "Missing"}</span>
                <span>{item.label}</span>
                {item.detail ? <small>{item.detail}</small> : null}
              </li>
            ))}
          </ul>
        </div>

        <div className="pc-page-pattern__section" aria-label="Recovery">
          <h2>Recovery</h2>
          <ul>
            {routeState.recovery.map((item) => (
              <li key={item.label}>
                {item.href ? <Link href={item.href}>{item.label}</Link> : <span>{item.label}</span>}
                {item.detail ? <small>{item.detail}</small> : null}
              </li>
            ))}
          </ul>
        </div>
      </div>

      {children}
    </section>
  );
}
