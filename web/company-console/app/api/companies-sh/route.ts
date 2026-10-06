import { NextRequest, NextResponse } from "next/server";
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";

/** Proxy [companies.sh](https://companies.sh/) open directory JSON (avoids browser CORS),
 *  then merge local HSM companies so custom packs (like apex-systems) also appear. */
export const dynamic = "force-dynamic";

const HSM_CONSOLE = process.env.HSM_CONSOLE_URL?.trim() || "http://127.0.0.1:3847";

type CatalogItem = {
  slug: string;
  name: string;
  tagline?: string;
  description?: string;
  repo: string;
  installs?: string;
  website?: string;
  category?: string;
  techStack?: string[];
  githubStars?: string;
  founded?: string;
};

type LocalCompany = { slug: string; display_name: string; hsmii_home?: string };

function isCatalogItem(value: JsonValue): value is CatalogItem {
  return (
    isRecordValue(value) &&
    isStringValue(value.slug) &&
    isStringValue(value.name) &&
    isStringValue(value.repo)
  );
}

function isLocalCompany(value: JsonValue): value is LocalCompany {
  return isRecordValue(value) && isStringValue(value.slug) && isStringValue(value.display_name);
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  /* ── 1. Fetch the public companies.sh directory ── */
  let catalogItems: CatalogItem[] = [];
  try {
    const r = await fetch("https://companies.sh/api/companies", {
      headers: { Accept: "application/json" },
    });
    if (r.ok) {
      const data = await r.json();
      catalogItems = Array.isArray(data)
        ? data.filter(isCatalogItem)
        : isRecordValue(data) && Array.isArray(data.items)
          ? data.items.filter(isCatalogItem)
          : [];
    }
  } catch {
    /* catalog unavailable — continue with local-only */
  }

  /* ── 2. Fetch local HSM console companies ──
   * Company OS lists every company only to the host platform principal; without it the local
   * merge is skipped and the public directory is still returned. */
  const platformPrincipal = (process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN ?? "").trim();
  const transportBearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  try {
    if (!platformPrincipal) throw new Error("platform principal not configured");
    const headers: Record<string, string> = {
      Accept: "application/json",
      "x-hsm-principal-token": platformPrincipal,
    };
    if (transportBearer) headers.Authorization = `Bearer ${transportBearer}`;
    const r = await fetch(`${HSM_CONSOLE}/api/company/companies`, { headers });
    if (r.ok) {
      const data = await r.json();
      const localCompanies =
        isRecordValue(data) && Array.isArray(data.companies)
          ? data.companies.filter(isLocalCompany)
          : [];

      /* Build a set of slugs already in the catalog */
      const existingSlugs = new Set(catalogItems.map((i) => i.slug.toLowerCase()));

      /* Add local companies that don't already exist in the catalog */
      for (const co of localCompanies) {
        const slug = co.slug.toLowerCase();
        if (existingSlugs.has(slug)) continue;
        /* Skip internal/utility slugs */
        if (slug === "package" || slug === "test") continue;
        /* Skip duplicate gstack variants */
        if (/^gstack-\d+$/.test(slug)) continue;

        catalogItems.push({
          slug: co.slug,
          name: co.display_name || co.slug,
          tagline: "Local company pack",
          description: co.hsmii_home ? `Pack: ${co.hsmii_home}` : undefined,
          repo: co.hsmii_home ?? "local",
          category: "local",
          techStack: ["paperclip"],
        });
      }
    }
  } catch {
    /* HSM console unavailable — return catalog-only */
  }

  return NextResponse.json({ items: catalogItems });
}
