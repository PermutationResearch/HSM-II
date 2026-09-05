import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  ChevronDown,
  CircleDashed,
  ExternalLink,
  FileCheck2,
  LockKeyhole,
  ShieldAlert,
} from "lucide-react";

import {
  companyOsResultJson,
  companyOsResultNextAction,
  companyOsResultVerification,
  type CompanyOsResultEnvelope,
} from "@/app/lib/company-os-result-model";
import { cn } from "@/app/lib/utils";

type CompanyOsResultCardProps = {
  result: CompanyOsResultEnvelope;
  className?: string;
};

type Tone = {
  shell: string;
  border: string;
  icon: string;
  badge: string;
  banner: string;
};

function toneFor(result: CompanyOsResultEnvelope): Tone {
  switch (result.outcome.state) {
    case "succeeded":
      return {
        shell: "bg-[#0d1612]",
        border: "border-emerald-500/30",
        icon: "text-emerald-300",
        badge: "border-emerald-400/30 bg-emerald-400/10 text-emerald-200",
        banner: "border-emerald-400/20 bg-emerald-400/[0.06] text-emerald-100",
      };
    case "approval_required":
      return {
        shell: "bg-[#17130a]",
        border: "border-amber-400/35",
        icon: "text-amber-300",
        badge: "border-amber-400/35 bg-amber-400/10 text-amber-100",
        banner: "border-amber-400/25 bg-amber-400/[0.08] text-amber-100",
      };
    case "refused":
      return {
        shell: "bg-[#190f12]",
        border: "border-rose-400/35",
        icon: "text-rose-300",
        badge: "border-rose-400/35 bg-rose-400/10 text-rose-100",
        banner: "border-rose-400/25 bg-rose-400/[0.08] text-rose-100",
      };
    case "failed":
      return {
        shell: "bg-[#180f0d]",
        border: "border-red-400/35",
        icon: "text-red-300",
        badge: "border-red-400/35 bg-red-400/10 text-red-100",
        banner: "border-red-400/25 bg-red-400/[0.08] text-red-100",
      };
    case "partial":
      return {
        shell: "bg-[#11151b]",
        border: "border-sky-400/30",
        icon: "text-sky-300",
        badge: "border-sky-400/30 bg-sky-400/10 text-sky-100",
        banner: "border-sky-400/20 bg-sky-400/[0.06] text-sky-100",
      };
  }
}

function iconFor(result: CompanyOsResultEnvelope) {
  if (result.outcome.state === "succeeded") return CheckCircle2;
  if (result.outcome.state === "approval_required") return LockKeyhole;
  if (result.outcome.state === "refused") return ShieldAlert;
  if (result.outcome.state === "failed") return AlertTriangle;
  return CircleDashed;
}

function humanize(value: string): string {
  return value
    .replace(/^company_os_/, "")
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase())
    .replace(/\bOs\b/g, "OS");
}

function compactId(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  if (!trimmed) return null;
  return trimmed.length > 18 ? `${trimmed.slice(0, 8)}…${trimmed.slice(-6)}` : trimmed;
}

function governanceMessage(result: CompanyOsResultEnvelope): string | null {
  if (result.governance.approval?.required) return result.governance.approval.reason;
  if (result.governance.refusal) {
    return `${result.governance.refusal.reason_code}: ${result.governance.refusal.message}`;
  }
  if (result.governance.result_withheld) return "The canonical result is withheld by Company OS governance.";
  if (result.bounds.truncated) return "The canonical payload is bounded; open the Console surface for the full projection.";
  return null;
}

function isExternalHref(href: string): boolean {
  return /^https?:\/\//i.test(href);
}

export function CompanyOsResultCard({ result, className }: CompanyOsResultCardProps) {
  const tone = toneFor(result);
  const Icon = iconFor(result);
  const verification = companyOsResultVerification(result);
  const nextAction = companyOsResultNextAction(result);
  const primaryLink = result.links.find((link) => link.rel === "console");
  const relatedLinks = result.links.filter((link) => link.rel !== "console").slice(0, 3);
  const subjectId = compactId(result.subject.id ?? result.subject.task_id ?? result.subject.run_id);
  const governance = governanceMessage(result);

  return (
    <article className={cn("company-os-result-card overflow-hidden rounded-xl border text-[#d8dee9] shadow-[0_14px_38px_rgba(0,0,0,0.18)]", tone.shell, tone.border, className)}>
      <div className={cn("flex items-center justify-between gap-3 border-b px-3.5 py-2.5", tone.border)}>
        <div className="flex min-w-0 items-center gap-2">
          <Icon className={cn("size-4 shrink-0", tone.icon)} aria-hidden />
          <span className={cn("rounded-full border px-2 py-0.5 font-mono text-[9px] font-semibold uppercase tracking-[0.12em]", tone.badge)}>
            {result.presentation.status_label}
          </span>
        </div>
        <span className="shrink-0 font-mono text-[9px] uppercase tracking-[0.12em] text-[#738095]">
          {humanize(result.kind)}
        </span>
      </div>

      <div className="space-y-3.5 px-3.5 py-3.5">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0">
            <h3 className="font-sans text-[14px] font-semibold leading-snug text-[#f1f5f9]">{result.presentation.title}</h3>
            <p className="mt-1 font-sans text-[12px] leading-relaxed text-[#aeb8c7]">{result.presentation.summary}</p>
          </div>
          {subjectId ? (
            <span className="shrink-0 rounded-md border border-white/[0.08] bg-black/20 px-2 py-1 font-mono text-[9px] text-[#8793a6]" title={result.subject.id ?? result.subject.task_id ?? result.subject.run_id ?? undefined}>
              {subjectId}
            </span>
          ) : null}
        </div>

        {governance ? (
          <div className={cn("flex items-start gap-2 rounded-lg border px-2.5 py-2", tone.banner)}>
            <LockKeyhole className="mt-0.5 size-3.5 shrink-0" aria-hidden />
            <p className="min-w-0 font-sans text-[11px] leading-relaxed">{governance}</p>
          </div>
        ) : null}

        <div className="flex items-start gap-2 rounded-lg border border-white/[0.07] bg-black/15 px-2.5 py-2">
          <ArrowRight className="mt-0.5 size-3.5 shrink-0 text-[#8ebeff]" aria-hidden />
          <div className="min-w-0">
            <p className="font-mono text-[9px] uppercase tracking-[0.1em] text-[#687589]">Next action</p>
            <p className="mt-0.5 font-sans text-[11px] leading-relaxed text-[#d0d8e5]">{nextAction}</p>
          </div>
        </div>

        {result.presentation.highlights.length > 0 ? (
          <dl className="grid grid-cols-2 gap-x-3 gap-y-2 border-y border-white/[0.07] py-3">
            {result.presentation.highlights.map((highlight) => (
              <div key={`${highlight.label}:${highlight.value}`} className="min-w-0">
                <dt className="font-mono text-[9px] uppercase tracking-[0.1em] text-[#687589]">{highlight.label}</dt>
                <dd className="mt-0.5 truncate font-sans text-[11px] text-[#d0d8e5]" title={highlight.value}>{highlight.value}</dd>
              </div>
            ))}
          </dl>
        ) : null}

        <div className="grid gap-2 sm:grid-cols-2">
          <div className="flex min-w-0 items-start gap-2 rounded-lg border border-white/[0.07] bg-black/15 px-2.5 py-2">
            <FileCheck2 className={cn("mt-0.5 size-3.5 shrink-0", verification.state === "verified" ? "text-emerald-300" : verification.state === "not_verified" ? "text-amber-300" : "text-[#7e8ca0]")} aria-hidden />
            <div className="min-w-0">
              <p className="font-mono text-[9px] uppercase tracking-[0.1em] text-[#687589]">Verification</p>
              <p className="mt-0.5 font-sans text-[11px] text-[#d0d8e5]">{verification.label}</p>
              <p className="mt-0.5 font-sans text-[10px] leading-relaxed text-[#8793a6]">{verification.note}</p>
            </div>
          </div>
          <div className="flex min-w-0 items-start gap-2 rounded-lg border border-white/[0.07] bg-black/15 px-2.5 py-2">
            <ShieldAlert className="mt-0.5 size-3.5 shrink-0 text-[#7e8ca0]" aria-hidden />
            <div className="min-w-0">
              <p className="font-mono text-[9px] uppercase tracking-[0.1em] text-[#687589]">Evidence</p>
              <p className="mt-0.5 font-sans text-[11px] text-[#d0d8e5]">
                {result.authority.evidence_refs.length} explicit reference{result.authority.evidence_refs.length === 1 ? "" : "s"}
              </p>
              <p className="mt-0.5 truncate font-mono text-[10px] text-[#8793a6]" title={result.authority.payload_schema ?? undefined}>
                {result.authority.payload_schema ?? "No payload schema"}
              </p>
            </div>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {primaryLink ? (
            <a
              href={primaryLink.href}
              {...(isExternalHref(primaryLink.href) ? { target: "_blank", rel: "noreferrer" } : {})}
              className="inline-flex min-h-8 items-center gap-1.5 rounded-md bg-[#d8e7ff] px-2.5 py-1.5 font-sans text-[11px] font-semibold text-[#162235] transition-colors hover:bg-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#8ebeff]"
            >
              {primaryLink.label}
              <ExternalLink className="size-3" aria-hidden />
            </a>
          ) : null}
          <span className="font-mono text-[9px] text-[#687589]">
            {result.governance.disposition.replace(/_/g, " ")}
            {result.outcome.code ? ` · ${result.outcome.code}` : ""}
          </span>
        </div>

        <details className="group/result rounded-lg border border-white/[0.07] bg-black/15">
          <summary className="flex cursor-pointer list-none items-center gap-2 px-2.5 py-2 font-sans text-[11px] text-[#9aa8ba] transition-colors hover:text-[#e2e8f0] [&::-webkit-details-marker]:hidden">
            <ChevronDown className="size-3.5 transition-transform group-open/result:rotate-180" aria-hidden />
            <span>Canonical data</span>
            <span className="ml-auto font-mono text-[9px] text-[#687589]">{result.bounds.truncated ? "bounded" : "show"}</span>
          </summary>
          <pre className="max-h-64 overflow-auto border-t border-white/[0.07] px-2.5 py-2.5 font-mono text-[10px] leading-relaxed text-[#aeb8c7] whitespace-pre-wrap break-words">
            {companyOsResultJson(result)}
          </pre>
          {relatedLinks.length > 0 ? (
            <div className="flex flex-wrap gap-x-3 gap-y-1 border-t border-white/[0.07] px-2.5 py-2">
              {relatedLinks.map((link) => (
                <a
                  key={`${link.rel}:${link.href}`}
                  href={link.href}
                  {...(isExternalHref(link.href) ? { target: "_blank", rel: "noreferrer" } : {})}
                  className="font-sans text-[10px] text-[#8ebeff] underline-offset-2 hover:underline"
                >
                  {link.label} →
                </a>
              ))}
            </div>
          ) : null}
        </details>
      </div>
    </article>
  );
}
