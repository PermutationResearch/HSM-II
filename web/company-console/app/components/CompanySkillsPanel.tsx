"use client";

import { ChevronRight } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

type CompanySkillTemplate = {
  id: string;
  slug: string;
  name: string;
  description: string;
  body: string;
  skill_path: string;
  source: string;
  updated_at: string;
};

type Props = {
  api: string;
  companyId: string;
  setCoErr: (msg: string | null) => void;
  focusSkillSlug?: string | null;
  focusSkillNonce?: number;
};

function normalizeSkillRef(raw: string): string {
  const value = raw.trim();
  if (!value) return "";
  const pathMatch = value.match(/skills\/([^/]+)\/SKILL\.md$/i);
  if (pathMatch) return pathMatch[1].trim();
  return value.replace(/^skills\//i, "").replace(/\/SKILL\.md$/i, "").replace(/\/+$/g, "").trim();
}

function formatUtcTimestamp(input: string | number): string {
  const numeric = Number(input);
  const millis = Number.isFinite(numeric) ? numeric : Date.parse(String(input));
  if (!Number.isFinite(millis)) return "unknown";
  return new Date(millis).toISOString().replace("T", " ").replace(/\.\d{3}Z$/, " UTC");
}

export function CompanySkillsPanel({
  api,
  companyId,
  setCoErr,
  focusSkillSlug = null,
  focusSkillNonce,
}: Props) {
  const [skills, setSkills] = useState<CompanySkillTemplate[]>([]);
  const [loading, setLoading] = useState(false);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const itemRefs = useRef<Record<string, HTMLLIElement | null>>({});

  useEffect(() => {
    let cancelled = false;

    const load = async () => {
      setLoading(true);
      try {
        const r = await fetch(`${api}/api/company/companies/${companyId}/skills`);
        // SAFETY: the company skills route owns this optional skills/error envelope for the selected company.
        const j = (await r.json()) as { skills?: CompanySkillTemplate[]; error?: string };
        if (!r.ok) {
          throw new Error(j.error ?? r.statusText);
        }
        if (cancelled) return;
        setSkills(Array.isArray(j.skills) ? j.skills : []);
        setExpandedId((cur) =>
          cur && (j.skills ?? []).some((skill) => skill.id === cur) ? cur : null
        );
      } catch (e) {
        if (!cancelled) {
          setSkills([]);
          setExpandedId(null);
          setCoErr(e instanceof Error ? e.message : String(e));
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    void load();
    return () => {
      cancelled = true;
    };
  }, [api, companyId, setCoErr]);

  const updatedLabel = useMemo(() => {
    if (skills.length === 0) return null;
    const latest = [...skills]
      .map((skill) => Date.parse(skill.updated_at))
      .filter((value) => Number.isFinite(value))
      .sort((a, b) => b - a)[0];
    if (!latest) return null;
    return formatUtcTimestamp(latest);
  }, [skills]);

  useEffect(() => {
    const targetSlug = normalizeSkillRef(focusSkillSlug ?? "");
    if (!targetSlug || skills.length === 0) return;
    const match = skills.find((skill) => normalizeSkillRef(skill.slug) === targetSlug);
    if (!match) return;
    setExpandedId(match.id);
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        itemRefs.current[match.id]?.scrollIntoView({ behavior: "smooth", block: "center" });
      });
    });
  }, [focusSkillNonce, focusSkillSlug, skills]);

  return (
    <details className="group mb-6 rounded-xl border border-[#30363D] bg-[#0d1117]">
      <summary className="flex cursor-pointer list-none items-start gap-2 px-4 py-3.5 marker:content-none [&::-webkit-details-marker]:hidden">
        <ChevronRight
          className="mt-0.5 h-4 w-4 shrink-0 text-[#8B949E] transition-transform duration-200 group-open:rotate-90"
          aria-hidden
        />
        <div className="min-w-0 flex-1">
          <span className="text-sm font-medium text-white">Imported skill templates</span>
          <p className="mt-1 text-xs leading-relaxed text-[#8B949E]">
            From pack <code className="text-[11px] text-[#79b8ff]">skills/&lt;slug&gt;/SKILL.md</code> — what the
            directory install indexed for this workspace.
          </p>
        </div>
      </summary>
      <div className="space-y-4 border-t border-[#30363D] px-4 py-4">
        <p className="text-sm leading-relaxed text-[#8B949E]">
          Use this list to see what a Paperclip or <strong className="text-[#c9d1d9]">companies.sh</strong> import
          brought in, then wire skills to agents in the map below or in each agent&apos;s adapter config.
        </p>

        <div className="flex flex-wrap items-center gap-2 text-xs text-gray-600">
          <span>{loading ? "Refreshing templates…" : `${skills.length} template${skills.length === 1 ? "" : "s"}`}</span>
          {updatedLabel ? <span>Latest import {updatedLabel}</span> : null}
        </div>

        {skills.length === 0 ? (
          <div className="rounded-lg border border-dashed border-line/80 bg-black/20 px-4 py-3 text-sm text-gray-500">
            {loading
              ? "Loading imported skills…"
              : "No imported skill templates yet. Pick a companies.sh or Paperclip pack to populate this workspace."}
          </div>
        ) : (
          <ul className="space-y-3">
            {skills.map((skill) => {
              const open = expandedId === skill.id;
              const focused = normalizeSkillRef(skill.slug) === normalizeSkillRef(focusSkillSlug ?? "");
              return (
                <li
                  key={skill.id}
                  ref={(node) => {
                    itemRefs.current[skill.id] = node;
                  }}
                  className={`rounded-lg border bg-ink/30 ${focused ? "border-accent/70 ring-1 ring-accent/40" : "border-line"}`}
                >
                  <button
                    type="button"
                    className="flex w-full items-start justify-between gap-3 px-3 py-3 text-left"
                    onClick={() => setExpandedId((cur) => (cur === skill.id ? null : skill.id))}
                  >
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-white">{skill.name || skill.slug}</span>
                        <span className="rounded border border-line/80 px-1.5 py-px font-mono text-[10px] uppercase tracking-wide text-accent">
                          {skill.slug}
                        </span>
                      </div>
                      <p className="mt-1 text-xs text-gray-500">
                        {skill.skill_path} · {skill.source}
                      </p>
                      {skill.description ? (
                        <p className="mt-2 text-sm leading-relaxed text-gray-400">{skill.description}</p>
                      ) : null}
                    </div>
                    <span className="shrink-0 text-xs text-gray-500">{open ? "Hide" : "Open"}</span>
                  </button>
                  {open ? (
                    <div className="border-t border-line/60 px-3 py-3">
                      <div className="mb-2 flex flex-wrap items-center gap-2 text-[11px] text-gray-500">
                        <span className="rounded bg-white/5 px-1.5 py-0.5 font-mono">{skill.skill_path}</span>
                        <span>Imported {formatUtcTimestamp(skill.updated_at)}</span>
                      </div>
                      <pre className="max-h-[320px] overflow-auto rounded-lg border border-line bg-black/30 px-3 py-3 font-mono text-xs leading-relaxed text-gray-300">
                        <code>{skill.body || "_No body content in SKILL.md_"}</code>
                      </pre>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </details>
  );
}
