"use client";

import { useEffect, useState } from "react";
import {
  DEFAULT_CODE_FONT_PREFERENCES,
  readCodeFontPreferences,
  saveCodeFontPreferences,
  type CodeFontPreferences,
  type CodeFontSurface,
} from "@/app/lib/code-font-preferences";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";

const SURFACES: Array<{ id: CodeFontSurface; label: string; detail: string }> = [
  { id: "terminal", label: "Terminal", detail: "Native PTY tabs and splits" },
  { id: "source", label: "Source code", detail: "Workspace file editors and source previews" },
  { id: "diff", label: "Diff", detail: "Review and change comparisons" },
];

export function CodeFontPreferencesPanel() {
  const [preferences, setPreferences] = useState<CodeFontPreferences>(DEFAULT_CODE_FONT_PREFERENCES);
  const [hydrated, setHydrated] = useState(false);

  useEffect(() => {
    setPreferences(readCodeFontPreferences());
    setHydrated(true);
  }, []);

  const update = (surface: CodeFontSurface, value: string) => {
    setPreferences((current) => {
      const next = { ...current, [surface]: value };
      saveCodeFontPreferences(next);
      return next;
    });
  };

  const reset = () => {
    setPreferences(DEFAULT_CODE_FONT_PREFERENCES);
    saveCodeFontPreferences(DEFAULT_CODE_FONT_PREFERENCES);
  };

  return (
    <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4" aria-labelledby="code-fonts-heading">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <p className="text-[13px] font-semibold text-gray-100" id="code-fonts-heading">Code-surface fonts</p>
          <p className="mt-1 max-w-2xl text-[12px] text-[#8e8e93]">These are device-local appearance preferences. They never change repository content or leave this desktop.</p>
        </div>
        <Button type="button" size="sm" variant="outline" onClick={reset} disabled={!hydrated}>Reset defaults</Button>
      </div>
      <div className="mt-4 space-y-3">
        {SURFACES.map((surface) => (
          <label key={surface.id} className="block">
            <span className="flex items-baseline justify-between gap-3"><span className="text-[12px] font-medium text-gray-200">{surface.label}</span><span className="text-[10px] text-[#636366]">{surface.detail}</span></span>
            <Input
              aria-label={`${surface.label} font family`}
              className="mt-1.5 border-[#2a2a2a] bg-[#111] font-mono text-[11px] text-gray-200"
              value={preferences[surface.id]}
              onChange={(event) => update(surface.id, event.target.value)}
              disabled={!hydrated}
            />
          </label>
        ))}
      </div>
    </section>
  );
}
