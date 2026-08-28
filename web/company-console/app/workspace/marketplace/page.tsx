"use client";

import { Suspense, useCallback, useState } from "react";
import { Skeleton } from "@/app/components/ui/skeleton";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { PackMarketplacePanel } from "@/app/components/PackMarketplacePanel";
import {
  findCompanyByPackFolder,
  findExistingCompanyForCatalogPack,
  isPaperclipPack,
  slugBaseFromCatalogItem,
  useCompaniesShCatalog,
  type CompaniesShItem,
} from "@/ui/src/hooks/useCompaniesShCatalog";

function MarketplaceContent() {
  const { apiBase, companies, postgresOk, refreshWorkspace } = useWorkspace();
  const catalog = useCompaniesShCatalog();
  const [err, setErr] = useState<string | null>(null);

  const catalogLookup = companies.map((c) => ({
    id: c.id,
    slug: c.slug,
    hsmii_home: c.hsmii_home,
  }));

  const createFromCatalog = useCallback(
    async (item: CompaniesShItem) => {
      if (!postgresOk) {
        setErr("Set HSM_COMPANY_OS_DATABASE_URL and restart hsm_console to add companies.");
        return;
      }
      setErr(null);

      const repo = (item.repo ?? "").trim();
      const packSlug = (item.slug ?? "").trim();
      const base = slugBaseFromCatalogItem(item);

      // 1. Check for existing company
      const existingRow =
        findExistingCompanyForCatalogPack(catalogLookup, base) ??
        findCompanyByPackFolder(catalogLookup, packSlug);

      // 2. Run install (downloads pack files if HSM_COMPANY_PACK_INSTALL_ROOT is set)
      let hsmiiHome: string | null = null;
      if (repo && packSlug) {
        try {
          const ir = await fetch("/api/companies-sh/install", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ repo, slug: packSlug }),
          });
          const raw = await ir.text();
          let ij = {} as { hsmii_home?: string | null; error?: string; warning?: string };
          if (raw.trim()) {
            try {
              ij = JSON.parse(raw);
            } catch {
              setErr(raw.slice(0, 400) || `Pack install HTTP ${ir.status}`);
              return;
            }
          }
          if (!ir.ok) {
            setErr(ij.error ?? `Pack install HTTP ${ir.status}`);
            return;
          }
          hsmiiHome = ij.hsmii_home ?? null;
        } catch (e) {
          setErr(e instanceof Error ? e.message : String(e));
          return;
        }
      }

      // 3. Create or patch company
      let companyId: string;
      if (existingRow) {
        companyId = existingRow.id;
        if (hsmiiHome) {
          await fetch(`${apiBase}/api/company/companies/${companyId}`, {
            method: "PATCH",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ hsmii_home: hsmiiHome }),
          });
        }
      } else {
        const body: Record<string, string> = {
          display_name: item.name,
          slug: base || packSlug,
        };
        if (hsmiiHome) body.hsmii_home = hsmiiHome;
        const cr = await fetch(`${apiBase}/api/company/companies`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        });
        const cj = (await cr.json().catch(() => ({}))) as { company?: { id: string }; error?: string };
        if (!cr.ok) {
          setErr(cj.error ?? `create company ${cr.status}`);
          return;
        }
        companyId = cj.company?.id ?? "";
        if (!companyId) {
          setErr("Company created but ID was missing in response.");
          return;
        }
      }

      // 4. Import agents/skills from disk if hsmii_home is set
      if (hsmiiHome || existingRow?.hsmii_home) {
        try {
          const ir = await fetch(`${apiBase}/api/company/companies/${companyId}/import-paperclip-home`, {
            method: "POST",
          });
          const ij = (await ir.json().catch(() => ({}))) as { error?: string };
          if (!ir.ok) {
            setErr(ij.error ?? `import failed (${ir.status})`);
          }
        } catch (e) {
          setErr(e instanceof Error ? e.message : String(e));
        }
      }

      await refreshWorkspace();
    },
    [apiBase, catalogLookup, postgresOk, refreshWorkspace],
  );

  return (
    <div className="space-y-4">
      <div>
        <p className="pc-page-eyebrow">Company OS</p>
        <h1 className="pc-page-title">Marketplace</h1>
        <p className="pc-page-desc">
          Browse and install company templates from{" "}
          <span className="font-mono text-xs">companies.sh</span>. YC-Bench scores update every 30 s.
        </p>
      </div>
      {err ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
          {err}
        </div>
      ) : null}
      <PackMarketplacePanel
        items={catalog.items}
        loading={catalog.loading}
        error={catalog.error}
        postgresConfigured={postgresOk}
        companies={catalogLookup}
        onCreateFromCatalog={createFromCatalog}
        setCoErr={setErr}
      />
    </div>
  );
}

function MarketplaceFallback() {
  return (
    <div className="space-y-4">
      <Skeleton className="h-8 w-40" />
      <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        {Array.from({ length: 6 }).map((_, i) => (
          <Skeleton key={i} className="h-48 rounded-xl" />
        ))}
      </div>
    </div>
  );
}

export default function WorkspaceMarketplacePage() {
  return (
    <Suspense fallback={<MarketplaceFallback />}>
      <MarketplaceContent />
    </Suspense>
  );
}
