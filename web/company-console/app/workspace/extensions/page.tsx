"use client";

import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";

type ExtensionEntry = {
  id: string;
  extensionId: string;
  version: string;
  publisher: string;
  manifestHash: string;
  status: string;
  generationEpoch: number;
  requestedCapabilities: string[];
  grantedCapabilities: string[];
};

type ApiObject = Record<string, unknown>;

function objectValue(value: unknown): ApiObject {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as ApiObject)
    : {};
}

function stringValue(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

function parseEntry(value: unknown): ExtensionEntry | null {
  const row = objectValue(value);
  if (
    typeof row.id !== "string" ||
    typeof row.extensionId !== "string" ||
    typeof row.version !== "string" ||
    typeof row.status !== "string"
  ) {
    return null;
  }
  return {
    id: row.id,
    extensionId: row.extensionId,
    version: row.version,
    publisher: stringValue(row.publisher),
    manifestHash: stringValue(row.manifestHash),
    status: row.status,
    generationEpoch: typeof row.generationEpoch === "number" ? row.generationEpoch : 0,
    requestedCapabilities: stringList(row.requestedCapabilities),
    grantedCapabilities: stringList(row.grantedCapabilities),
  };
}

function fileBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  }
  return btoa(binary);
}

async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, {
    ...init,
    credentials: "include",
    headers: { "content-type": "application/json", ...init?.headers },
  });
  const payload = objectValue(await response.json().catch(() => ({})));
  if (!response.ok) {
    throw new Error(stringValue(payload.error) || `${response.status} ${response.statusText}`);
  }
  return payload as T;
}

export default function WorkspaceExtensionsPage() {
  const { apiBase, companyId } = useWorkspace();
  const [entries, setEntries] = useState<ExtensionEntry[]>([]);
  const [storeEntries, setStoreEntries] = useState<ExtensionEntry[]>([]);
  const [inspection, setInspection] = useState<ApiObject | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [manifestText, setManifestText] = useState("");
  const [packageFile, setPackageFile] = useState<File | null>(null);
  const [publicListing, setPublicListing] = useState(false);
  const [grants, setGrants] = useState<string[]>([]);

  const refresh = useCallback(async () => {
    if (!companyId) {
      setEntries([]);
      setStoreEntries([]);
      setSelectedId(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const [payload, store] = await Promise.all([
        fetchJson<{ extensions?: unknown[] }>(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/extensions?limit=200`),
          { cache: "no-store" },
        ),
        fetchJson<{ extensions?: unknown[] }>(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/extensions/store?limit=200`),
          { cache: "no-store" },
        ),
      ]);
      const next = (payload.extensions ?? []).map(parseEntry).filter((row): row is ExtensionEntry => row !== null);
      const published = (store.extensions ?? []).map(parseEntry).filter((row): row is ExtensionEntry => row !== null);
      setEntries(next);
      setStoreEntries(published);
      setSelectedId((current) => current && next.some((entry) => entry.id === current) ? current : next[0]?.id ?? null);
    } catch (cause) {
      setEntries([]);
      setStoreEntries([]);
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const selected = useMemo(
    () => entries.find((entry) => entry.id === selectedId) ?? null,
    [entries, selectedId],
  );
  const grantsMatchCurrent = useMemo(() => {
    if (!selected || grants.length !== selected.grantedCapabilities.length) return !selected && grants.length === 0;
    return grants.every((grant) => selected.grantedCapabilities.includes(grant));
  }, [grants, selected]);

  useEffect(() => {
    setGrants(selected?.grantedCapabilities ?? []);
  }, [selected?.id, selected?.generationEpoch]);

  useEffect(() => {
    if (!companyId || !selected) {
      setInspection(null);
      return;
    }
    let cancelled = false;
    setInspection(null);
    const query = `?version=${encodeURIComponent(selected.version)}`;
    void fetchJson<ApiObject>(companyOsUrl(
      apiBase,
      `/api/company/companies/${companyId}/extensions/${encodeURIComponent(selected.extensionId)}/inspection${query}`,
    ), { cache: "no-store" })
      .then((payload) => {
        if (!cancelled) setInspection(payload);
      })
      .catch((cause) => {
        if (!cancelled) {
          setInspection(null);
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [apiBase, companyId, selected?.extensionId, selected?.version]);

  const stagePackage = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!companyId) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (!packageFile) throw new Error("Choose a signed extension package first.");
      if (packageFile.size === 0 || packageFile.size > 15 * 1024 * 1024) {
        throw new Error("Package must be between 1 byte and 15 MiB.");
      }
      let manifest: unknown;
      try {
        manifest = JSON.parse(manifestText);
      } catch {
        throw new Error("Manifest must be valid JSON.");
      }
      if (manifest === null || typeof manifest !== "object" || Array.isArray(manifest)) {
        throw new Error("Manifest must be a JSON object.");
      }

      const contentType = packageFile.type || "application/octet-stream";
      const content = fileBase64(new Uint8Array(await packageFile.arrayBuffer()));
      const blob = await fetchJson<ApiObject>(companyOsUrl(apiBase, "/api/company/blob-store"), {
        method: "POST",
        body: JSON.stringify({
          company_id: companyId,
          label: `extension-package-${packageFile.name}`,
          artifact_type: "extension-package",
          body: "",
          body_base64: content,
          content_type: contentType,
          metadata: { source: "company-extension-center" },
        }),
      });
      if (typeof blob.artifact_id !== "string" || typeof blob.content_digest !== "string") {
        throw new Error("Blob store did not return a content digest and artifact id.");
      }

      const admission = await fetchJson<ApiObject>(companyOsUrl(apiBase, `/api/company/companies/${companyId}/extensions/admissions`), {
        method: "POST",
        body: JSON.stringify({
          manifest,
          artifactId: blob.artifact_id,
          artifactDigest: blob.content_digest,
          artifactSizeBytes: packageFile.size,
          artifactMediaType: contentType,
          mode: "stage",
          publicListing,
        }),
      });
      setPackageFile(null);
      setManifestText("");
      setPublicListing(false);
      setNotice(publicListing
        ? "Signed package staged for the Company Store. It appears there after review; staging does not enable it."
        : "Signed package staged. Review its manifest and requested capabilities before granting access.");
      await refresh();
      const staged = objectValue(admission.extension);
      if (typeof staged.id === "string") setSelectedId(staged.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const replaceCapabilities = async () => {
    if (!companyId || !selected) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await fetchJson(companyOsUrl(
        apiBase,
        `/api/company/companies/${companyId}/extensions/${encodeURIComponent(selected.extensionId)}/capabilities`,
      ), {
        method: "POST",
        body: JSON.stringify({
          version: selected.version,
          grants,
          expectedGenerationEpoch: selected.generationEpoch,
        }),
      });
      setNotice("Capability grants saved with a governance receipt.");
      await refresh();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const transition = async (action: string) => {
    if (!companyId || !selected) return;
    if (action === "remove" && !window.confirm(`Revoke ${selected.extensionId} ${selected.version}?`)) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await fetchJson(companyOsUrl(
        apiBase,
        `/api/company/companies/${companyId}/extensions/${encodeURIComponent(selected.extensionId)}/lifecycle`,
      ), {
        method: "POST",
        body: JSON.stringify({
          version: selected.version,
          action,
          expectedGenerationEpoch: selected.generationEpoch,
        }),
      });
      setNotice(`Extension action “${action}” recorded.`);
      await refresh();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  if (!companyId) return <p className="pc-page-desc">Select a company in the header.</p>;

  return (
    <div className="space-y-6">
      <header className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Workspace · Runtime extensions</p>
        <h1 className="pc-page-title">Extensions</h1>
        <p className="max-w-3xl text-sm leading-relaxed text-muted-foreground">
          Stage signed packages into this company, inspect publisher and capability requests, then grant only the
          permissions you approve. Staging never enables an extension.
        </p>
      </header>

      {error ? <div role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm">{error}</div> : null}
      {notice ? <div role="status" className="rounded-lg border border-emerald-500/30 bg-emerald-500/10 p-4 text-sm">{notice}</div> : null}

      <section className="rounded-xl border border-line bg-card p-5">
        <h2 className="text-base font-semibold">Stage a signed package</h2>
        <p className="mt-1 text-sm text-muted-foreground">
          The API verifies the publisher signature and immutable artifact digest. This uploads package bytes to the configured company object store.
        </p>
        <form className="mt-4 grid gap-4" onSubmit={stagePackage}>
          <div className="grid gap-2">
            <Label htmlFor="extension-package">Package file (maximum 15 MiB)</Label>
            <Input
              id="extension-package"
              type="file"
              accept=".wasm,.tar,.tgz,.gz,.zip,application/wasm,application/octet-stream"
              onChange={(event) => setPackageFile(event.currentTarget.files?.[0] ?? null)}
            />
            {packageFile ? <p className="text-xs text-muted-foreground">{packageFile.name} · {packageFile.size.toLocaleString()} bytes</p> : null}
          </div>
          <div className="grid gap-2">
            <Label htmlFor="extension-manifest">Signed manifest JSON</Label>
            <Textarea
              id="extension-manifest"
              value={manifestText}
              onChange={(event) => setManifestText(event.currentTarget.value)}
              placeholder={'Paste the publisher-signed universal manifest, including its signer and signature.'}
              className="min-h-48 font-mono text-xs"
              spellCheck={false}
            />
          </div>
          <label className="flex items-start gap-2 text-sm">
            <input
              type="checkbox"
              className="mt-1"
              checked={publicListing}
              disabled={busy}
              onChange={(event) => setPublicListing(event.currentTarget.checked)}
            />
            <span>List this package in this company’s Store after review.</span>
          </label>
          <div>
            <Button type="submit" disabled={busy || !packageFile || !manifestText.trim()}>
              {busy ? "Staging…" : "Verify and stage"}
            </Button>
          </div>
        </form>
      </section>

      <section className="rounded-xl border border-line bg-card p-5">
        <div className="mb-4 flex items-center justify-between gap-3">
          <div>
            <h2 className="text-base font-semibold">Company Store</h2>
            <p className="mt-1 text-xs text-muted-foreground">
              {loading ? "Refreshing…" : `${storeEntries.length} reviewed package${storeEntries.length === 1 ? "" : "s"} listed for this company`}
            </p>
          </div>
        </div>
        {storeEntries.length === 0 && !loading ? (
          <p className="rounded-lg border border-dashed border-line p-4 text-sm text-muted-foreground">
            No packages are listed yet. Choose Store listing when staging a package; it becomes discoverable here after review.
          </p>
        ) : (
          <ul className="grid gap-2 md:grid-cols-2">
            {storeEntries.map((entry) => (
              <li key={entry.id}>
                <button
                  type="button"
                  onClick={() => setSelectedId(entry.id)}
                  className="w-full rounded-lg border border-line p-3 text-left hover:bg-muted/30"
                >
                  <span className="flex items-center justify-between gap-2">
                    <span className="truncate font-medium">{entry.extensionId}</span>
                    <span className="rounded-full border border-line px-2 py-0.5 text-[10px] uppercase tracking-wide">{entry.status}</span>
                  </span>
                  <span className="mt-1 block text-xs text-muted-foreground">{entry.publisher || "Unknown publisher"} · v{entry.version}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="grid gap-5 lg:grid-cols-[minmax(16rem,0.8fr)_minmax(0,1.2fr)]">
        <div className="rounded-xl border border-line bg-card p-5">
          <div className="mb-4 flex items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold">Company registry</h2>
              <p className="mt-1 text-xs text-muted-foreground">{loading ? "Refreshing…" : `${entries.length} package version${entries.length === 1 ? "" : "s"}`}</p>
            </div>
            <Button type="button" variant="outline" size="sm" onClick={() => void refresh()} disabled={loading || busy}>Refresh</Button>
          </div>
          {entries.length === 0 && !loading ? (
            <p className="rounded-lg border border-dashed border-line p-4 text-sm text-muted-foreground">No extension packages have been staged for this company.</p>
          ) : (
            <ul className="space-y-2">
              {entries.map((entry) => (
                <li key={entry.id}>
                  <button
                    type="button"
                    aria-pressed={selectedId === entry.id}
                    onClick={() => setSelectedId(entry.id)}
                    className={`w-full rounded-lg border p-3 text-left ${selectedId === entry.id ? "border-primary bg-primary/5" : "border-line hover:bg-muted/30"}`}
                  >
                    <span className="flex items-center justify-between gap-2">
                      <span className="truncate font-medium">{entry.extensionId}</span>
                      <span className="rounded-full border border-line px-2 py-0.5 text-[10px] uppercase tracking-wide">{entry.status}</span>
                    </span>
                    <span className="mt-1 block text-xs text-muted-foreground">{entry.publisher || "Unknown publisher"} · v{entry.version}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="rounded-xl border border-line bg-card p-5">
          {!selected ? (
            <p className="text-sm text-muted-foreground">Select a package to inspect its identity and manage its lifecycle.</p>
          ) : (
            <>
              <div className="flex flex-wrap items-start justify-between gap-3 border-b border-line pb-4">
                <div className="min-w-0">
                  <h2 className="break-all text-base font-semibold">{selected.extensionId} <span className="text-muted-foreground">v{selected.version}</span></h2>
                  <p className="mt-1 text-sm text-muted-foreground">Publisher: {selected.publisher || "Unknown"}</p>
                  <p className="mt-1 break-all font-mono text-[10px] text-muted-foreground">{selected.manifestHash}</p>
                </div>
                <span className="rounded-full border border-line px-2.5 py-1 text-xs uppercase tracking-wide">{selected.status}</span>
              </div>

              <div className="mt-4">
                <h3 className="text-sm font-semibold">Requested capabilities</h3>
                {selected.requestedCapabilities.length === 0 ? (
                  <p className="mt-2 text-sm text-muted-foreground">This manifest requests no host capabilities.</p>
                ) : (
                  <div className="mt-2 space-y-2">
                    {selected.requestedCapabilities.map((capability) => (
                      <label key={capability} className="flex items-start gap-2 rounded-md border border-line px-3 py-2 text-sm">
                        <input
                          type="checkbox"
                          className="mt-1"
                          checked={grants.includes(capability)}
                          disabled={selected.status !== "reviewed" || busy}
                          onChange={(event) => {
                            const checked = event.currentTarget.checked;
                            setGrants((current) => checked
                              ? [...current, capability]
                              : current.filter((value) => value !== capability));
                          }}
                        />
                        <span className="break-all">{capability}</span>
                        <span className="ml-auto shrink-0 text-[10px] uppercase text-muted-foreground">
                          {selected.grantedCapabilities.includes(capability) ? "granted" : "not granted"}
                        </span>
                      </label>
                    ))}
                  </div>
                )}
                {selected.status === "reviewed" ? (
                  <Button className="mt-3" type="button" variant="outline" onClick={() => void replaceCapabilities()} disabled={busy}>
                    Save capability grants
                  </Button>
                ) : null}
              </div>

              <div className="mt-5 flex flex-wrap gap-2 border-t border-line pt-4">
                {selected.status === "staged" ? <Button type="button" onClick={() => void transition("review")} disabled={busy}>Mark reviewed</Button> : null}
                {selected.status === "reviewed" ? (
                  <Button type="button" onClick={() => void transition("enable")} disabled={busy || !grantsMatchCurrent}>
                    {grantsMatchCurrent ? "Enable extension" : "Save grants before enabling"}
                  </Button>
                ) : null}
                {selected.status === "trusted" ? <Button type="button" variant="outline" onClick={() => void transition("quarantine")} disabled={busy}>Quarantine</Button> : null}
                {selected.status === "trusted" ? <Button type="button" variant="outline" onClick={() => void transition("disable")} disabled={busy}>Disable</Button> : null}
                {selected.status !== "revoked" ? <Button type="button" variant="destructive" onClick={() => void transition("remove")} disabled={busy}>Revoke package</Button> : null}
              </div>
              <details className="mt-4 rounded-lg border border-line px-3 py-2">
                <summary className="cursor-pointer text-sm font-medium">Safe manifest and artifact inspection</summary>
                <pre className="mt-3 max-h-80 overflow-auto rounded-md bg-black/20 p-3 text-[11px] leading-relaxed text-muted-foreground">
                  {inspection ? JSON.stringify({
                    contract: inspection.contract,
                    permissions: inspection.permissions,
                    dependencies: inspection.dependencies,
                    artifacts: inspection.artifacts,
                  }, null, 2) : "Loading the redacted inspection view…"}
                </pre>
              </details>
              <p className="mt-3 text-xs text-muted-foreground">Each review, grant, enable, and revoke uses the tenant authorization boundary and records a governance receipt. Runtime invocation remains subject to the host’s capability checks.</p>
            </>
          )}
        </div>
      </section>
    </div>
  );
}
