import {
  findCompanyByPackFolder,
  findExistingCompanyForCatalogPack,
  isPaperclipPack,
  slugBaseFromCatalogItem,
  type CompaniesShItem,
} from "@/ui/src/hooks/useCompaniesShCatalog";
import { isJsonValue, isNumberValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

export type CatalogCompanyLookup = {
  id: string;
  slug: string;
  display_name: string;
  hsmii_home?: string | null;
};

export type CreateFromCatalogParams = {
  apiBase: string;
  postgresConfigured: boolean;
  item: CompaniesShItem;
  setError: (msg: string | null) => void;
  setPackImportOk: (msg: string | null) => void;
  /** Select workspace and reload company-scoped data */
  selectCompany: (id: string) => Promise<void>;
  /** Legacy console: jump to Company → Team after Paperclip import */
  afterPaperclipTeamOpen?: () => void;
  onBootstrapToken?: (secret: { principal: string; principalToken: string; companyId: string }) => void;
};

type InstallResponse = {
  skipped?: boolean;
  hsmii_home?: string | null;
  warning?: string;
  error?: string;
};

type ImportResponse = {
  error?: string;
  agents_inserted?: number;
  agents_skipped_existing?: number;
  skills_saved?: number;
};
type ErrorResponse = { error?: string };

type CreateCompanyResponse = {
  company?: { id: string; hsmii_home?: string | null };
  bootstrap?: { governance?: { owner_principal?: string; principal_token?: string } };
  error?: string;
};

function parseString(value: JsonValue | undefined): string | undefined {
  return isStringValue(value) ? value : undefined;
}

function parseCompanyLookup(value: JsonValue): CatalogCompanyLookup | null {
  const object = isRecordValue(value) ? value : null;
  const id = parseString(object?.id);
  const slug = parseString(object?.slug);
  const displayName = parseString(object?.display_name);
  if (!id || !slug || !displayName) return null;
  return {
    id,
    slug,
    display_name: displayName,
    hsmii_home: isStringValue(object?.hsmii_home) || object?.hsmii_home === null ? object.hsmii_home : undefined,
  };
}

function parseCompanyList(value: JsonValue): CatalogCompanyLookup[] {
  const object = isRecordValue(value) ? value : null;
  const companies = object?.companies;
  if (!Array.isArray(companies)) return [];
  return companies.flatMap((item) => {
    const company = parseCompanyLookup(item);
    return company ? [company] : [];
  });
}

function parseInstallResponse(value: JsonValue): InstallResponse {
  const object = isRecordValue(value) ? value : {};
  return {
    skipped: object.skipped === true ? true : undefined,
    hsmii_home: isStringValue(object.hsmii_home) || object.hsmii_home === null ? object.hsmii_home : undefined,
    warning: parseString(object.warning),
    error: parseString(object.error),
  };
}

function parseImportResponse(value: JsonValue): ImportResponse {
  const object = isRecordValue(value) ? value : {};
  return {
    error: parseString(object.error),
    agents_inserted: isNumberValue(object.agents_inserted) ? object.agents_inserted : undefined,
    agents_skipped_existing: isNumberValue(object.agents_skipped_existing) ? object.agents_skipped_existing : undefined,
    skills_saved: isNumberValue(object.skills_saved) ? object.skills_saved : undefined,
  };
}

function parseErrorResponse(value: JsonValue): ErrorResponse {
  const object = isRecordValue(value) ? value : {};
  return { error: parseString(object.error) };
}

function parseCreateCompanyResponse(value: JsonValue): CreateCompanyResponse {
  const object = isRecordValue(value) ? value : {};
  const company = isRecordValue(object.company) ? object.company : null;
  const governanceRoot = isRecordValue(object.bootstrap) ? object.bootstrap : null;
  const governance = governanceRoot && isRecordValue(governanceRoot.governance) ? governanceRoot.governance : null;
  const id = parseString(company?.id);
  return {
    company: id
      ? {
          id,
          hsmii_home:
            isStringValue(company?.hsmii_home) || company?.hsmii_home === null ? company.hsmii_home : undefined,
        }
      : undefined,
    bootstrap: governance
      ? {
          governance: {
            owner_principal: parseString(governance.owner_principal),
            principal_token: parseString(governance.principal_token),
          },
        }
      : undefined,
    error: parseString(object.error),
  };
}

/**
 * Install / link a companies.sh catalog pack — shared by legacy `/` and `/workspace/marketplace`.
 */
export async function createFromCatalogItem(p: CreateFromCatalogParams): Promise<void> {
  const { apiBase, postgresConfigured, item, setError, setPackImportOk, selectCompany, afterPaperclipTeamOpen, onBootstrapToken } = p;

  if (!postgresConfigured) {
    setError("Set HSM_COMPANY_OS_DATABASE_URL and restart hsm_console to add companies.");
    return;
  }
  setError(null);
  setPackImportOk(null);

  const paperclip = isPaperclipPack(item);
  const repo = (item.repo ?? "").trim();
  const packSlug = (item.slug ?? "").trim();
  const base = slugBaseFromCatalogItem(item);

  let freshCompanies: CatalogCompanyLookup[] = [];
  try {
    const lr = await fetch(`${apiBase}/api/company/companies`);
    if (!lr.ok) throw new Error(`companies ${lr.status}`);
    const lj = await lr.json().catch(() => null);
    freshCompanies = isJsonValue(lj) ? parseCompanyList(lj) : [];
  } catch (e) {
    setError(e instanceof Error ? e.message : String(e));
    return;
  }

  const existingRow =
    findExistingCompanyForCatalogPack(freshCompanies, base) ??
    findCompanyByPackFolder(freshCompanies, packSlug);

  const runInstall = async (): Promise<{ home: string | null; warning: string | null }> => {
    if (!repo || !packSlug) return { home: null, warning: null };
    try {
      const ir = await fetch("/api/companies-sh/install", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ repo, slug: packSlug }),
      });
      const raw = await ir.text();
      let ij: InstallResponse = {};
      if (raw.trim()) {
        try {
          const parsed = JSON.parse(raw);
          if (!isJsonValue(parsed)) throw new Error("non-json");
          ij = parseInstallResponse(parsed);
        } catch {
          return { home: null, warning: raw.slice(0, 400) || `Pack install HTTP ${ir.status}` };
        }
      }
      if (!ir.ok) {
        return { home: null, warning: ij.error ?? `Pack install HTTP ${ir.status}` };
      }
      if (isStringValue(ij.hsmii_home) && ij.hsmii_home.length > 0) {
        return { home: ij.hsmii_home, warning: null };
      }
      return { home: null, warning: ij.warning ?? null };
    } catch (e) {
      return { home: null, warning: e instanceof Error ? e.message : String(e) };
    }
  };

  const runImport = async (cid: string): Promise<boolean> => {
    const title = paperclip ? "Paperclip template" : "Pack";
    try {
      const ir = await fetch(`${apiBase}/api/company/companies/${cid}/import-paperclip-home`, {
        method: "POST",
      });
      const raw = await ir.text();
      let ij: ImportResponse = {};
      if (raw.trim()) {
        try {
          const parsed = JSON.parse(raw);
          if (!isJsonValue(parsed)) throw new Error("non-json");
          ij = parseImportResponse(parsed);
        } catch {
          setPackImportOk(null);
          setError(
            !ir.ok
              ? `${raw.slice(0, 400)} (${title})`
              : `${title}: import returned non-JSON (proxy or server error).`,
          );
          return false;
        }
      }
      if (!ir.ok) {
        setPackImportOk(null);
        setError(
          isStringValue(ij.error)
            ? `${ij.error} (${title}: hsm_console must be running; pack files must exist at hsmii_home on that host.)`
            : `${title} import failed (${ir.status})`,
        );
        return false;
      }
      setError(null);
      const inserted = ij.agents_inserted ?? 0;
      const skipped = ij.agents_skipped_existing ?? 0;
      const skills = ij.skills_saved ?? 0;
      const bits: string[] = [];
      if (inserted > 0) {
        bits.push(`${inserted} new agent${inserted === 1 ? "" : "s"} added to Team & setup`);
      }
      if (skipped > 0) {
        bits.push(`${skipped} agent${skipped === 1 ? "" : "s"} already in roster`);
      }
      if (skills > 0) {
        bits.push(`${skills} skill${skills === 1 ? "" : "s"} saved as importable templates`);
      }
      if (bits.length === 0) {
        setPackImportOk(
          paperclip
            ? `${title}: roster up to date. Skills are saved as importable templates.`
            : `${title}: synced from disk (no new agents).`,
        );
      } else {
        setPackImportOk(`${title}: ${bits.join(". ")}.`);
      }
      return true;
    } catch (e) {
      setPackImportOk(null);
      setError(e instanceof Error ? e.message : String(e));
      return false;
    }
  };

  if (existingRow) {
    let home = (existingRow.hsmii_home ?? "").trim();
    if (!home && repo && packSlug) {
      const { home: installed, warning } = await runInstall();
      if (warning && !installed) {
        setError(warning);
        return;
      }
      if (installed) {
        const pr = await fetch(`${apiBase}/api/company/companies/${existingRow.id}`, {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ hsmii_home: installed }),
        });
        const pRaw = await pr.text();
        let pj: ErrorResponse = {};
        if (pRaw.trim()) {
          try {
            const parsed = JSON.parse(pRaw);
            if (!isJsonValue(parsed)) throw new Error("non-json");
            pj = parseErrorResponse(parsed);
          } catch {
            setError(pRaw.slice(0, 280) || `PATCH company ${pr.status}`);
            await selectCompany(existingRow.id);
            return;
          }
        }
        if (!pr.ok) {
          setError(pj.error ?? `PATCH company ${pr.status}`);
          await selectCompany(existingRow.id);
          return;
        }
        home = installed;
      }
    }
    let paperclipImportOk = false;
    if (home) {
      paperclipImportOk = await runImport(existingRow.id);
    } else {
      setError(
        paperclip
          ? "Paperclip template needs files on this machine first. Set HSM_COMPANY_PACK_INSTALL_ROOT on the Next.js server, then pick the template again: we run npx companies.sh add, set hsmii_home, then import every agents/*/AGENTS.md and index skills/*/SKILL.md into Company OS."
          : "No local pack folder is linked yet. Set HSM_COMPANY_PACK_INSTALL_ROOT on the Next.js server, then use this pack again so `npx companies.sh add` can materialize `agents/` and `skills/` on disk. Import does not clone from GitHub by itself.",
      );
      return;
    }
    await selectCompany(existingRow.id);
    if (paperclip && paperclipImportOk) {
      afterPaperclipTeamOpen?.();
    }
    return;
  }

  const { home: hsmii_home, warning: installWarn } = await runInstall();
  if (installWarn && !hsmii_home) {
    setError(installWarn);
    return;
  }

  const display_name = item.name.trim() || base;
  let slug = base;
  for (let i = 0; i < 8; i++) {
    const r = await fetch(`${apiBase}/api/company/companies`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        slug,
        display_name,
        hsmii_home: hsmii_home ?? undefined,
      }),
    });
    const raw = await r.json().catch(() => null);
    const j = isJsonValue(raw) ? parseCreateCompanyResponse(raw) : {};
    if (r.ok && j.company?.id) {
      const governance = j.bootstrap?.governance;
      const cid = j.company.id;
      if (governance?.principal_token) onBootstrapToken?.({ principal: governance.owner_principal ?? "owner", principalToken: governance.principal_token, companyId: cid });
      const home = (j.company.hsmii_home ?? "").trim();
      let paperclipImportOk = false;
      if (home) {
        paperclipImportOk = await runImport(cid);
      } else if (!installWarn) {
        setError(
          paperclip
            ? "Paperclip: workspace created but no pack folder yet. Set HSM_COMPANY_PACK_INSTALL_ROOT on the Next.js host and pick this template again to install files and import agents + skills."
            : "Workspace created without a pack path. Set HSM_COMPANY_PACK_INSTALL_ROOT on the Next.js server and add this pack again to install files, then import will load agents and skills.",
        );
      }
      await selectCompany(cid);
      if (paperclip && paperclipImportOk) {
        afterPaperclipTeamOpen?.();
      }
      return;
    }
    if (r.status === 409) {
      slug = `${base}-${i + 2}`;
      continue;
    }
    setError(j.error ?? `HTTP ${r.status}`);
    return;
  }
  setError("Could not create company (slug conflict).");
}
