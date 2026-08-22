"use client";

import { useCallback, useEffect, useState } from "react";
import { Sparkles, Store, Wand2 } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { PackMarketplacePanel } from "@/app/components/PackMarketplacePanel";
import { DshAdaptationCatalog } from "@/app/components/workspace/DshAdaptationCatalog";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { createFromCatalogItem } from "@/app/lib/create-from-catalog";
import { useCompaniesShCatalog, type CompaniesShItem } from "@/ui/src/hooks/useCompaniesShCatalog";
import { isNumberValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

type SkillStoreRow = {
  slug: string;
  name?: string;
  description?: string;
  source?: string;
  install_count?: number;
  install_status?: string | null;
};

type MarketplaceResponse = {
  error?: string;
  imported?: number;
  attempted?: number;
  install_count?: number;
};

function isSkillStoreRow(value: JsonValue): value is SkillStoreRow {
  return isRecordValue(value) && isStringValue(value.slug);
}

function parseMarketplaceResponse(value: JsonValue): MarketplaceResponse {
  if (!isRecordValue(value)) return {};
  return {
    error: isStringValue(value.error) ? value.error : undefined,
    imported: isNumberValue(value.imported) ? value.imported : undefined,
    attempted: isNumberValue(value.attempted) ? value.attempted : undefined,
    install_count: isNumberValue(value.install_count) ? value.install_count : undefined,
  };
}

export default function WorkspaceMarketplacePage() {
  const companiesSh = useCompaniesShCatalog();
  const { apiBase, companyId, setCompanyId, companies, postgresConfigured, refreshWorkspace } = useWorkspace();
  const [coErr, setCoErr] = useState<string | null>(null);
  const [packOk, setPackOk] = useState<string | null>(null);
  const [bootstrapSecret, setBootstrapSecret] = useState<{ principal: string; principalToken: string } | null>(null);
  const [importingHermes, setImportingHermes] = useState(false);
  const [skillsStore, setSkillsStore] = useState<SkillStoreRow[]>([]);
  const [skillsLoading, setSkillsLoading] = useState(false);

  const refreshSkillsStore = useCallback(async () => {
    if (!companyId || !postgresConfigured) {
      setSkillsStore([]);
      return;
    }
    setSkillsLoading(true);
    try {
      const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/skills-store`), {
        cache: "no-store",
      });
      const payload = await r.json().catch(() => ({}));
      const j = isRecordValue(payload)
        ? {
            skills: Array.isArray(payload.skills) ? payload.skills.filter(isSkillStoreRow) : [],
            error: isStringValue(payload.error) ? payload.error : undefined,
          }
        : { skills: [], error: undefined };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      setSkillsStore(Array.isArray(j.skills) ? j.skills : []);
    } catch (e) {
      setCoErr(e instanceof Error ? e.message : String(e));
    } finally {
      setSkillsLoading(false);
    }
  }, [apiBase, companyId, postgresConfigured]);

  useEffect(() => {
    void refreshSkillsStore();
  }, [refreshSkillsStore]);

  const createFromCatalog = useCallback(
    async (item: CompaniesShItem) => {
      setPackOk(null);
      await createFromCatalogItem({
        apiBase,
        postgresConfigured,
        item,
        setError: setCoErr,
        setPackImportOk: setPackOk,
        selectCompany: async (id) => {
          setCompanyId(id);
          await refreshWorkspace();
        },
        onBootstrapToken: setBootstrapSecret,
      });
    },
    [apiBase, postgresConfigured, refreshWorkspace, setCompanyId],
  );

  const importHermesSkills = useCallback(async () => {
    if (!companyId) {
      setCoErr("Select a company first to import Hermes skills.");
      return;
    }
    setCoErr(null);
    setPackOk(null);
    setImportingHermes(true);
    try {
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/skills/import-hermes`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ include_optional: true, dry_run: false }),
        },
      );
      const j = parseMarketplaceResponse(await r.json().catch(() => ({})));
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      setPackOk(`Imported Hermes skills: ${j.imported ?? 0}/${j.attempted ?? 0} into company skill bank.`);
      await refreshSkillsStore();
    } catch (e) {
      setCoErr(e instanceof Error ? e.message : String(e));
    } finally {
      setImportingHermes(false);
    }
  }, [apiBase, companyId, refreshSkillsStore]);

  const installSkill = useCallback(
    async (skillSlug: string) => {
      if (!companyId) {
        setCoErr("Select a company first to install a skill.");
        return;
      }
      setCoErr(null);
      try {
        const r = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/skills-store/install`), {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ skillSlug, source: "company_skills", installedBy: "operator" }),
        });
        const j = parseMarketplaceResponse(await r.json().catch(() => ({})));
        if (!r.ok) throw new Error(j.error ?? `${r.status}`);
        setPackOk(`Installed ${skillSlug}. Install count: ${j.install_count ?? 1}.`);
        await refreshSkillsStore();
      } catch (e) {
        setCoErr(e instanceof Error ? e.message : String(e));
      }
    },
    [apiBase, companyId, refreshSkillsStore],
  );

  return (
    <div className="space-y-4">
      {bootstrapSecret ? <div className="border border-amber-500/50 bg-amber-500/10 p-4 text-sm text-amber-100"><div className="font-semibold">Store this one-time owner token now</div><code className="mt-2 block select-all overflow-x-auto bg-black/30 p-2 font-mono text-xs">{bootstrapSecret.principalToken}</code><Button className="mt-2" variant="outline" onClick={async () => navigator.clipboard.writeText(bootstrapSecret.principalToken)}>Copy {bootstrapSecret.principal} token</Button></div> : null}
      <div>
        <p className="pc-page-eyebrow">Directory</p>
        <h1 className="pc-page-title">Marketplace</h1>
        <p className="pc-page-desc">
          Browse company packs, compare them quickly, and add the right one as a workspace.
        </p>
        <div className="mt-4 grid gap-3 md:grid-cols-[1.2fr_0.8fr]">
          <div className="rounded-xl border border-admin-border bg-black/10 p-4">
            <div className="flex items-center gap-2">
              <Sparkles className="size-4 text-[#79b8ff]" aria-hidden />
              <p className="text-sm font-medium text-foreground">Best when you know the outcome you want</p>
            </div>
            <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
              Pick a pack for the workflow shape you need, create the workspace, then customize agents and playbooks after install.
            </p>
          </div>
          <div className="rounded-xl border border-admin-border bg-black/10 p-4">
            <div className="flex items-center gap-2">
              <Wand2 className="size-4 text-[#79b8ff]" aria-hidden />
              <p className="text-sm font-medium text-foreground">Optional skill import</p>
            </div>
            <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
              Pull shared Hermes skills into the selected company when you want a broader starting toolbox.
            </p>
            <div className="mt-3">
              <Button size="sm" variant="outline" onClick={importHermesSkills} disabled={importingHermes || !companyId}>
                {importingHermes ? "Importing skills..." : "Import available skills"}
              </Button>
            </div>
          </div>
        </div>
      </div>
      <section className="rounded-xl border border-admin-border bg-admin-card/70 p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Store className="size-4 text-[#79b8ff]" aria-hidden />
            <div>
              <h2 className="text-sm font-semibold text-foreground">Skills Store</h2>
              <p className="text-xs text-muted-foreground">
                Company-scoped skill installs with install counts and reusable agent capability receipts.
              </p>
            </div>
          </div>
          <Button size="sm" variant="outline" onClick={refreshSkillsStore} disabled={skillsLoading || !companyId}>
            {skillsLoading ? "Refreshing..." : "Refresh"}
          </Button>
        </div>
        <div className="mt-4 grid gap-2 md:grid-cols-2 xl:grid-cols-3">
          {skillsStore.slice(0, 9).map((skill) => (
            <div key={skill.slug} className="rounded-lg border border-admin-border bg-black/10 p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="truncate text-sm font-medium text-foreground">{skill.name || skill.slug}</p>
                  <p className="mt-1 line-clamp-2 text-xs text-muted-foreground">{skill.description || "No description recorded."}</p>
                </div>
                <span className="shrink-0 rounded border border-admin-border px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                  {skill.install_count ?? 0}
                </span>
              </div>
              <div className="mt-3 flex items-center justify-between gap-2">
                <span className="truncate font-mono text-[10px] uppercase text-muted-foreground">
                  {skill.install_status || skill.source || "available"}
                </span>
                <Button size="sm" variant="secondary" onClick={() => installSkill(skill.slug)} disabled={!companyId}>
                  Install
                </Button>
              </div>
            </div>
          ))}
          {!skillsLoading && skillsStore.length === 0 ? (
            <div className="rounded-lg border border-admin-border bg-black/10 p-3 text-sm text-muted-foreground">
              Import skills to populate the company catalog.
            </div>
          ) : null}
        </div>
      </section>
      {coErr ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive-foreground">
          {coErr}
        </div>
      ) : null}
      {packOk ? (
        <div className="rounded-lg border border-emerald-900/40 bg-emerald-950/25 px-3 py-2 text-sm text-emerald-100/95">
          {packOk}
        </div>
      ) : null}
      <DshAdaptationCatalog apiBase={apiBase} companyId={companyId} />
      <PackMarketplacePanel
        items={companiesSh.items}
        loading={companiesSh.loading}
        error={companiesSh.error}
        postgresConfigured={postgresConfigured}
        companies={companies.map((c) => ({
          id: c.id,
          slug: c.slug,
          hsmii_home: c.hsmii_home,
        }))}
        onCreateFromCatalog={createFromCatalog}
        setCoErr={setCoErr}
      />
    </div>
  );
}
