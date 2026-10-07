"use client";

import { useCallback, useEffect, useState } from "react";
import { PackageCheck, Power, RefreshCw, ShieldCheck, Sparkles, Store, Upload, Wand2 } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Textarea } from "@/app/components/ui/textarea";
import { PackMarketplacePanel } from "@/app/components/PackMarketplacePanel";
import { DshAdaptationCatalog } from "@/app/components/workspace/DshAdaptationCatalog";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { createFromCatalogItem } from "@/app/lib/create-from-catalog";
import { listWorkflowDefinitions, type WorkflowDefinitionSummary } from "@/app/lib/workflow-definitions";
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

type SharedPackageRow = {
  id: string;
  slug: string;
  name: string;
  description: string;
  version: number;
  manifestHash: string;
  installed: boolean;
  enabled: boolean;
  installedBy?: string | null;
};

type PublishSkillRow = {
  id: string;
  slug: string;
  name: string;
  version: string;
  lifecycle: string;
  contentHash: string;
  trusted: boolean;
  enabled: boolean;
};

type PublishToolRow = {
  toolKey: string;
  displayName: string;
  sourceKind: string;
  credentialReferenceCount: number;
};

type PublishSharedPackagePayload = {
  packageSlug: string;
  name: string;
  description: string;
  skillSlug: string;
  toolKeys?: string[];
  workflowDefinitionId?: string;
  workflowVersionId?: string;
};

function parseSharedPackage(value: JsonValue): SharedPackageRow | null {
  if (!isRecordValue(value)) return null;
  if (
    !isStringValue(value.id) ||
    !isStringValue(value.slug) ||
    !isStringValue(value.name) ||
    !isStringValue(value.manifestHash) ||
    !isNumberValue(value.version)
  ) {
    return null;
  }
  return {
    id: value.id,
    slug: value.slug,
    name: value.name,
    description: isStringValue(value.description) ? value.description : "",
    version: value.version,
    manifestHash: value.manifestHash,
    installed: value.installed === true,
    enabled: value.enabled === true,
    installedBy: isStringValue(value.installedBy) ? value.installedBy : null,
  };
}

function parsePublishSkill(value: JsonValue): PublishSkillRow | null {
  if (!isRecordValue(value)) return null;
  if (!isStringValue(value.id) || !isStringValue(value.slug) || !isStringValue(value.version)) return null;
  const metadata = isRecordValue(value.metadata) ? value.metadata : {};
  return {
    id: value.id,
    slug: value.slug,
    name: isStringValue(value.name) ? value.name : value.slug,
    version: value.version,
    lifecycle: isStringValue(value.lifecycle) ? value.lifecycle : "unknown",
    contentHash: isStringValue(value.content_sha256) ? value.content_sha256 : "",
    trusted: metadata.trust_state === "trusted",
    enabled: metadata.enabled !== false,
  };
}

function parsePublishTool(value: JsonValue): PublishToolRow | null {
  if (!isRecordValue(value) || value.active !== true || !isStringValue(value.tool_key)) return null;
  const meta = isRecordValue(value.meta) ? value.meta : {};
  const sourceKind = isStringValue(meta.source_kind) ? meta.source_kind : "unknown";
  if (!["openapi_http", "openapi", "mcp", "executor_mcp", "registry_mcp"].includes(sourceKind)) return null;
  const usesNativeOAuth = meta.connection_source === "native_oauth";
  const bindings = Array.isArray(meta.credential_bindings) ? meta.credential_bindings.length : 0;
  const legacyRef = isStringValue(meta.credential_key) && meta.auth_scheme !== "none" ? 1 : 0;
  return {
    toolKey: value.tool_key,
    displayName: isStringValue(value.display_name) ? value.display_name : value.tool_key,
    sourceKind,
    credentialReferenceCount: usesNativeOAuth ? 0 : Math.max(bindings, legacyRef),
  };
}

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

function SharedCapabilityPanel({
  apiBase,
  companyId,
  postgresConfigured,
  setError,
  setSuccess,
}: {
  apiBase: string;
  companyId: string | null;
  postgresConfigured: boolean;
  setError: (message: string | null) => void;
  setSuccess: (message: string | null) => void;
}) {
  const [packages, setPackages] = useState<SharedPackageRow[]>([]);
  const [skills, setSkills] = useState<PublishSkillRow[]>([]);
  const [tools, setTools] = useState<PublishToolRow[]>([]);
  const [workflows, setWorkflows] = useState<WorkflowDefinitionSummary[]>([]);
  const [loading, setLoading] = useState(false);
  const [publishing, setPublishing] = useState(false);
  const [updatingId, setUpdatingId] = useState<string | null>(null);
  const [packageSlug, setPackageSlug] = useState("");
  const [packageName, setPackageName] = useState("");
  const [packageDescription, setPackageDescription] = useState("");
  const [skillSlug, setSkillSlug] = useState("");
  const [workflowKey, setWorkflowKey] = useState("");
  const [selectedToolKeys, setSelectedToolKeys] = useState<string[]>([]);

  const refresh = useCallback(async () => {
    if (!companyId || !postgresConfigured) {
      setPackages([]);
      setSkills([]);
      setTools([]);
      setWorkflows([]);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const [packagesResponse, skillsResponse, toolsResponse, workflowRows] = await Promise.all([
        fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/shared-packages`), {
          cache: "no-store",
        }),
        fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/company-skills`), {
          cache: "no-store",
        }),
        fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/tools`), {
          cache: "no-store",
        }),
        listWorkflowDefinitions(apiBase, companyId),
      ]);
      const packagesPayload: JsonValue = await packagesResponse.json().catch(() => ({}));
      const skillsPayload: JsonValue = await skillsResponse.json().catch(() => ({}));
      const toolsPayload: JsonValue = await toolsResponse.json().catch(() => ({}));
      if (!packagesResponse.ok) {
        const message = isRecordValue(packagesPayload) && isStringValue(packagesPayload.error)
          ? packagesPayload.error
          : `Shared package catalog failed (${packagesResponse.status}).`;
        throw new Error(message);
      }
      if (!skillsResponse.ok) {
        const message = isRecordValue(skillsPayload) && isStringValue(skillsPayload.error)
          ? skillsPayload.error
          : `Company skill catalog failed (${skillsResponse.status}).`;
        throw new Error(message);
      }
      if (!toolsResponse.ok) {
        const message = isRecordValue(toolsPayload) && isStringValue(toolsPayload.error)
          ? toolsPayload.error
          : `Tool catalog failed (${toolsResponse.status}).`;
        throw new Error(message);
      }
      const packageRows = isRecordValue(packagesPayload) && Array.isArray(packagesPayload.packages)
        ? packagesPayload.packages.map(parseSharedPackage).filter((row): row is SharedPackageRow => row !== null)
        : [];
      const skillRows = isRecordValue(skillsPayload) && Array.isArray(skillsPayload.skills)
        ? skillsPayload.skills.map(parsePublishSkill).filter((row): row is PublishSkillRow => row !== null)
        : [];
      const toolRows = isRecordValue(toolsPayload) && Array.isArray(toolsPayload.tools)
        ? toolsPayload.tools.map(parsePublishTool).filter((row): row is PublishToolRow => row !== null)
        : [];
      setPackages(packageRows);
      setSkills(skillRows);
      setTools(toolRows);
      setWorkflows(workflowRows);
      setSkillSlug((current) => current || skillRows.find((skill) => skill.lifecycle === "promoted" && skill.trusted && skill.enabled)?.slug || "");
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setLoading(false);
    }
  }, [apiBase, companyId, postgresConfigured, setError]);

  useEffect(() => {
    setPackageSlug("");
    setPackageName("");
    setPackageDescription("");
    setSkillSlug("");
    setWorkflowKey("");
    setSelectedToolKeys([]);
    void refresh();
  }, [companyId, refresh]);

  const publishableSkills = skills.filter(
    (skill) => skill.lifecycle === "promoted" && skill.trusted && skill.enabled,
  );
  const publishableWorkflows = workflows.filter(
    (workflow) => !workflow.archivedAt && workflow.promotionStatus === "promoted",
  );
  const activePackage = packages.find((pkg) => pkg.enabled);

  const publish = useCallback(async () => {
    if (!companyId) return setError("Select a company before publishing a shared capability.");
    const slug = packageSlug.trim().toLowerCase();
    const name = packageName.trim();
    const selectedSkill = publishableSkills.find((skill) => skill.slug === skillSlug);
    if (!slug || !name || !selectedSkill) {
      return setError("Choose a lowercase package slug, name, and promoted trusted skill.");
    }
    const selectedWorkflow = publishableWorkflows.find((workflow) => `${workflow.id}:${workflow.latestVersionId}` === workflowKey);
    setPublishing(true);
    setError(null);
    setSuccess(null);
    try {
      let payload: PublishSharedPackagePayload = {
        packageSlug: slug,
        name,
        description: packageDescription.trim(),
        skillSlug: selectedSkill.slug,
        toolKeys: selectedToolKeys,
      };
      if (selectedWorkflow) {
        payload = {
          ...payload,
          workflowDefinitionId: selectedWorkflow.id,
          workflowVersionId: selectedWorkflow.latestVersionId,
        };
      }
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/shared-packages/publish`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const body: JsonValue = await response.json().catch(() => ({}));
      if (!response.ok) {
        throw new Error(isRecordValue(body) && isStringValue(body.error) ? body.error : `Publish failed (${response.status}).`);
      }
      setSuccess(`Published ${slug} as a pinned capability package. Install it below to roll it out to every active agent.`);
      setPackageSlug("");
      setPackageName("");
      setPackageDescription("");
      setSelectedToolKeys([]);
      await refresh();
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setPublishing(false);
    }
  }, [apiBase, companyId, packageDescription, packageName, packageSlug, publishableSkills, publishableWorkflows, refresh, selectedToolKeys, setError, setSuccess, skillSlug, workflowKey]);

  const setEnabled = useCallback(async (packageId: string, enabled: boolean) => {
    if (!companyId) return;
    setUpdatingId(packageId);
    setError(null);
    setSuccess(null);
    try {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/shared-packages/${packageId}/install`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ enabled }),
      });
      const body: JsonValue = await response.json().catch(() => ({}));
      if (!response.ok) {
        throw new Error(isRecordValue(body) && isStringValue(body.error) ? body.error : `Package update failed (${response.status}).`);
      }
      setSuccess(enabled ? "Package installed for all active agents." : "Package disabled for new worker dispatches.");
      await refresh();
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setUpdatingId(null);
    }
  }, [apiBase, companyId, refresh, setError, setSuccess]);

  return (
    <section className="rounded-xl border border-admin-border bg-admin-card/70 p-4" aria-labelledby="shared-capability-title">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <PackageCheck className="size-4 text-[#79b8ff]" aria-hidden />
            <h2 id="shared-capability-title" className="text-sm font-semibold text-foreground">Shared capability packages</h2>
          </div>
          <p className="mt-1 max-w-3xl text-xs leading-relaxed text-muted-foreground">
            Publish one promoted, trusted skill with an optional promoted workflow version. Installing a package is a governed company-wide rollout: every active agent receives the same pinned package identity, while worker admission rechecks the source skill and workflow before execution.
          </p>
        </div>
        <Button size="sm" variant="outline" onClick={() => void refresh()} disabled={loading || !companyId}>
          <RefreshCw className={loading ? "mr-1.5 size-3.5 animate-spin" : "mr-1.5 size-3.5"} aria-hidden />
          {loading ? "Refreshing..." : "Refresh"}
        </Button>
      </div>

      {activePackage ? (
        <div className="mt-4 flex flex-wrap items-center justify-between gap-3 rounded-lg border border-emerald-500/30 bg-emerald-500/10 p-3">
          <div className="flex min-w-0 items-center gap-2">
            <ShieldCheck className="size-4 shrink-0 text-emerald-300" aria-hidden />
            <div className="min-w-0">
              <p className="truncate text-sm font-medium text-emerald-100">{activePackage.name} <span className="font-mono text-xs">v{activePackage.version}</span></p>
              <p className="truncate text-xs text-emerald-100/70">Active for all agents · {activePackage.slug} · {activePackage.manifestHash.slice(0, 19)}…</p>
            </div>
          </div>
          <Button size="sm" variant="outline" onClick={() => void setEnabled(activePackage.id, false)} disabled={updatingId === activePackage.id}>
            <Power className="mr-1.5 size-3.5" aria-hidden /> Disable rollout
          </Button>
        </div>
      ) : (
        <div className="mt-4 rounded-lg border border-dashed border-admin-border p-3 text-xs text-muted-foreground">
          No package is installed yet. Publish or install one below to give every active agent a shared, reproducible capability.
        </div>
      )}

      <div className="mt-4 grid gap-4 xl:grid-cols-[0.9fr_1.1fr]">
        <div className="rounded-lg border border-admin-border bg-black/10 p-3">
          <div className="flex items-center gap-2">
            <Upload className="size-3.5 text-sky-300" aria-hidden />
            <h3 className="text-xs font-semibold uppercase tracking-[0.08em] text-foreground">Publish package</h3>
          </div>
          <div className="mt-3 grid gap-3 sm:grid-cols-2">
            <div>
              <Label htmlFor="shared-package-slug">Package slug</Label>
              <Input id="shared-package-slug" className="mt-1" placeholder="release-assurance" value={packageSlug} onChange={(event) => setPackageSlug(event.target.value)} />
            </div>
            <div>
              <Label htmlFor="shared-package-name">Display name</Label>
              <Input id="shared-package-name" className="mt-1" placeholder="Release assurance" value={packageName} onChange={(event) => setPackageName(event.target.value)} />
            </div>
          </div>
          <div className="mt-3">
            <Label htmlFor="shared-package-skill">Promoted trusted skill</Label>
            <select id="shared-package-skill" className="mt-1 h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm text-foreground" value={skillSlug} onChange={(event) => setSkillSlug(event.target.value)}>
              <option value="">Select a skill</option>
              {publishableSkills.map((skill) => <option key={skill.id} value={skill.slug}>{skill.name} · {skill.slug} · {skill.version}</option>)}
            </select>
            {publishableSkills.length === 0 ? <p className="mt-1 text-[11px] text-amber-200/80">Promote and trust a Company Skill before publishing.</p> : null}
          </div>
          <div className="mt-3">
            <Label htmlFor="shared-package-workflow">Optional promoted workflow</Label>
            <select id="shared-package-workflow" className="mt-1 h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm text-foreground" value={workflowKey} onChange={(event) => setWorkflowKey(event.target.value)}>
              <option value="">No workflow</option>
              {publishableWorkflows.map((workflow) => <option key={workflow.id} value={`${workflow.id}:${workflow.latestVersionId}`}>{workflow.name} · v{workflow.latestVersion}</option>)}
            </select>
            {publishableWorkflows.length === 0 ? <p className="mt-1 text-[11px] text-muted-foreground">Only promoted, non-archived workflow versions can be attached.</p> : null}
          </div>
          <div className="mt-3">
            <Label>Optional connector tools</Label>
            <p className="mt-1 text-[11px] text-muted-foreground">The package pins each selected tool contract and its vault reference. Installing the package does not add agent grants.</p>
            <div className="mt-2 max-h-40 space-y-1 overflow-y-auto rounded-md border border-admin-border p-2">
              {tools.length === 0 ? <p className="text-[11px] text-muted-foreground">No active connector tools are available.</p> : tools.map((tool) => {
                const checked = selectedToolKeys.includes(tool.toolKey);
                return (
                  <label key={tool.toolKey} className="flex cursor-pointer items-start gap-2 rounded px-1 py-1 text-xs hover:bg-white/5">
                    <input
                      type="checkbox"
                      className="mt-0.5"
                      checked={checked}
                      disabled={!checked && selectedToolKeys.length >= 32}
                      onChange={(event) => setSelectedToolKeys((current) => event.target.checked
                        ? [...current, tool.toolKey]
                        : current.filter((key) => key !== tool.toolKey))}
                    />
                    <span className="min-w-0">
                      <span className="block truncate text-foreground">{tool.displayName} · {tool.toolKey}</span>
                      <span className="text-[10px] text-muted-foreground">{tool.sourceKind} · {tool.credentialReferenceCount} vault reference{tool.credentialReferenceCount === 1 ? "" : "s"}</span>
                    </span>
                  </label>
                );
              })}
            </div>
          </div>
          <div className="mt-3">
            <Label htmlFor="shared-package-description">Description</Label>
            <Textarea id="shared-package-description" className="mt-1 min-h-16" placeholder="What this capability makes safe and repeatable" value={packageDescription} onChange={(event) => setPackageDescription(event.target.value)} />
          </div>
          <Button className="mt-3" size="sm" onClick={() => void publish()} disabled={publishing || !companyId || publishableSkills.length === 0}>
            {publishing ? "Publishing..." : "Publish immutable version"}
          </Button>
        </div>

        <div className="rounded-lg border border-admin-border bg-black/10 p-3">
          <div className="flex items-center justify-between gap-2">
            <div>
              <h3 className="text-xs font-semibold uppercase tracking-[0.08em] text-foreground">Company rollout catalog</h3>
              <p className="mt-1 text-xs text-muted-foreground">Immutable versions stay available for audit and recovery; only one version can be enabled company-wide.</p>
            </div>
            <span className="rounded border border-admin-border px-2 py-0.5 font-mono text-[10px] text-muted-foreground">{packages.length}</span>
          </div>
          <div className="mt-3 space-y-2">
            {packages.map((pkg) => (
              <div key={pkg.id} className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-admin-border p-3">
                <div className="min-w-0">
                  <p className="truncate text-sm font-medium text-foreground">{pkg.name} <span className="font-mono text-xs text-muted-foreground">v{pkg.version}</span></p>
                  <p className="truncate text-xs text-muted-foreground">{pkg.slug} · {pkg.description || "No description"}</p>
                  <p className="mt-1 truncate font-mono text-[10px] text-muted-foreground">{pkg.manifestHash}</p>
                </div>
                <Button size="sm" variant={pkg.enabled ? "outline" : "secondary"} onClick={() => void setEnabled(pkg.id, !pkg.enabled)} disabled={updatingId === pkg.id}>
                  {pkg.enabled ? "Enabled" : "Install for all agents"}
                </Button>
              </div>
            ))}
            {!loading && packages.length === 0 ? <p className="py-6 text-center text-sm text-muted-foreground">Publish the first shared capability package.</p> : null}
          </div>
        </div>
      </div>
    </section>
  );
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
      <SharedCapabilityPanel
        apiBase={apiBase}
        companyId={companyId}
        postgresConfigured={postgresConfigured}
        setError={setCoErr}
        setSuccess={setPackOk}
      />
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
