// Minimal Company OS client for capture records.
//
// Writes go through the governed external-records route
// (PUT /api/company/companies/:id/external-records/deal/:ref), which checks the
// caller's `company_os:tasks` authority, enforces source_version ordering, and
// records a receipt and an immutable event per change.

import { CAPTURE_SOURCE_SYSTEM } from "./capture.mjs";

const PAGE_LIMIT = 200;
const MAX_PAGES = 50;

export function assertLoopbackApi(apiUrl) {
  const url = new URL(apiUrl);
  if (!["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)) {
    throw new Error(`Refusing non-loopback Company OS URL ${url.origin}; pass --allow-remote to override.`);
  }
}

/**
 * Company OS authenticates two things, like its own in-repo tools: the API
 * bearer (`Authorization`) admits the caller to the API, and the principal
 * token (`x-hsm-principal-token`) says which company agent is acting.
 */
export function createCompanyOsClient({ apiUrl, apiBearer, principalToken, companyId, fetchImpl = fetch }) {
  const base = apiUrl.replace(/\/+$/, "");
  const headers = {
    "Content-Type": "application/json",
    "x-hsm-principal-token": principalToken,
    "x-hsm-principal-company-id": companyId,
  };
  if (apiBearer) headers.Authorization = `Bearer ${apiBearer}`;
  const recordsPath = `/api/company/companies/${encodeURIComponent(companyId)}/external-records`;

  async function request(method, path, body) {
    const res = await fetchImpl(`${base}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const text = await res.text();
    let json = null;
    try {
      json = text ? JSON.parse(text) : null;
    } catch {
      json = null;
    }
    return { status: res.status, json };
  }

  return {
    /** The company these writes go to, so the caller can confirm it before writing. */
    async companyIdentity() {
      const { status, json } = await request("GET", `/api/company/companies/${encodeURIComponent(companyId)}`);
      if (status !== 200) throw new Error(`Company lookup failed: HTTP ${status} ${json?.error ?? json?.code ?? ""}`.trim());
      return { id: String(json?.company?.id ?? companyId), slug: String(json?.company?.slug ?? ""), displayName: String(json?.company?.display_name ?? "") };
    },

    /** Current source_version of every capture record, keyed by external_ref. */
    async captureVersions() {
      const versions = new Map();
      let after = null;
      for (let page = 0; page < MAX_PAGES; page += 1) {
        const params = new URLSearchParams({ kind: "deal", limit: String(PAGE_LIMIT), include_deleted: "true" });
        if (after) params.set("after_id", after);
        const { status, json } = await request("GET", `${recordsPath}?${params}`);
        if (status !== 200) throw new Error(`List external records failed: HTTP ${status} ${json?.error ?? json?.code ?? ""}`.trim());
        for (const record of json?.records ?? []) {
          if (record.source_system === CAPTURE_SOURCE_SYSTEM) versions.set(record.external_ref, Number(record.source_version));
        }
        after = json?.next_after_id ?? null;
        if (!after) return versions;
      }
      throw new Error(`More than ${PAGE_LIMIT * MAX_PAGES} deal records; refusing to continue without a complete view.`);
    },

    /** Upsert one capture record. Returns created | updated | unchanged | conflict | error. */
    async putCapture(record) {
      const path = `${recordsPath}/deal/${encodeURIComponent(record.externalRef)}`;
      const { status, json } = await request("PUT", path, {
        source_system: record.sourceSystem,
        source_version: record.sourceVersion,
        payload: record.payload,
      });
      if (status === 409) return { outcome: "conflict", status, detail: json?.code ?? json?.error ?? null };
      if (status >= 200 && status < 300) return { outcome: json?.outcome ?? json?.status ?? "written", status, detail: null };
      return { outcome: "error", status, detail: json?.code ?? json?.error ?? null };
    },
  };
}

/**
 * Write captures that are newer than what Company OS already holds.
 * Older or equal versions are skipped locally so an unchanged mailbox makes no writes.
 */
export async function syncCaptures(client, records) {
  const existing = await client.captureVersions();
  const results = [];
  for (const record of records) {
    const current = existing.get(record.externalRef);
    if (current !== undefined && current >= record.sourceVersion) {
      results.push({ ref: record.externalRef, outcome: "skipped", status: null, detail: "Company OS already has this version" });
      continue;
    }
    results.push({ ref: record.externalRef, ...(await client.putCapture(record)) });
  }
  return results;
}

/** True when the expected text names this company (slug or display name, case-insensitive). */
export function companyMatches(identity, expected) {
  const needle = String(expected ?? "").trim().toLowerCase();
  if (!needle) return false;
  return [identity.slug, identity.displayName].some((value) => value.toLowerCase().includes(needle));
}

/** Parse a KEY=value env file (no shell expansion). */
export function parseEnvFile(text) {
  const values = {};
  for (const line of text.split(/\r?\n/)) {
    const match = line.match(/^\s*(?:export\s+)?([A-Z0-9_]+)\s*=\s*(.*)\s*$/);
    if (!match) continue;
    values[match[1]] = match[2].replace(/^(['"])(.*)\1$/, "$2");
  }
  return values;
}

/**
 * Describe why a credential cannot be a bearer/principal token, without ever
 * including its value. Returns null when it looks usable.
 */
export function credentialProblem(value) {
  if (!value) return "it is empty";
  const lines = value.split(/\r?\n/).length;
  if (lines > 1) return `it has ${lines} lines`;
  if (/\s/.test(value)) return "it contains spaces";
  if (!/^[\x21-\x7e]+$/.test(value)) return "it contains characters a token cannot have";
  if (value.length < 16) return `it is only ${value.length} characters`;
  return null;
}
