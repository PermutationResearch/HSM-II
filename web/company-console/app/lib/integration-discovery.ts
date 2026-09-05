export type IntegrationSurfaceKind =
  | "http"
  | "openapi"
  | "graphql"
  | "mcp"
  | "cli"
  | "webhook"
  | "rss"
  | "browser";

import type { JsonObject } from "./json-value";

export type IntegrationBasis = "declared" | "detected" | "discovered" | "seeded" | "catalog";
export type IntegrationAuthKind = "api_key" | "oauth2" | "bearer" | "basic" | "none";
export type IntegrationRiskLevel = "low" | "medium" | "high";

/** The stable Company OS seam behind every executable integration candidate. */
export const COMPANY_OS_EXECUTOR_REQUEST_SCHEMA = "hsm.company_os.integration_executor_request.v1" as const;
export const COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA = "hsm.company_os.integration_executor_response.v1" as const;

export type IntegrationExecutorAdapter = "openapi_http" | "executor_mcp" | "external_adapter";

export type IntegrationExecutionContract = {
  runtime: "executor";
  requestSchema: typeof COMPANY_OS_EXECUTOR_REQUEST_SCHEMA;
  responseSchema: typeof COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA;
  modelAgnostic: true;
  credentialMode: "reference_only";
  authority: "company_os";
};

export type IntegrationDiscoveryRequest = {
  query?: string;
  domain?: string;
  url?: string;
  declaredName?: string;
  category?: string;
  desiredSurfaces?: IntegrationSurfaceKind[];
  limit?: number;
};

export type IntegrationSurface = {
  kind: IntegrationSurfaceKind;
  label: string;
  basis: IntegrationBasis;
  endpoint?: string;
  docsUrl?: string;
  status: "ready" | "candidate" | "needs_config" | "unavailable";
  unavailableReason?: string;
  operations?: string[];
};

export type IntegrationCredentialHint = {
  kind: IntegrationAuthKind;
  label: string;
  envVars: string[];
  scopes: string[];
  required: boolean;
  basis: IntegrationBasis;
};

export type IntegrationToolBlueprint = {
  toolKey: string;
  displayName: string;
  description: string;
  surfaceKind: IntegrationSurfaceKind;
  installTarget: "openapi_ingest" | "external_adapter" | "mcp_tool" | "tool_catalog" | "browser_lane";
  executorAdapter: IntegrationExecutorAdapter;
  executorRequestSchema: typeof COMPANY_OS_EXECUTOR_REQUEST_SCHEMA;
  requiredPermissions: string[];
  approvalMode: "policy" | "required";
  expectedReceipts: string[];
};

export type IntegrationDiscoveryDocument = {
  schema: "hsm.company_os.integration_discovery.v1";
  providerKey: string;
  label: string;
  category: string;
  homepageUrl?: string;
  docsUrl?: string;
  confidence: number;
  basis: IntegrationBasis[];
  matchedInputs: string[];
  aliases: string[];
  domains: string[];
  surfaces: IntegrationSurface[];
  credentials: IntegrationCredentialHint[];
  toolBlueprints: IntegrationToolBlueprint[];
  execution: IntegrationExecutionContract;
  policy: {
    routeThroughToolRegistry: boolean;
    routeThroughReputation: boolean;
    useConnectorAccount: boolean;
    requireApprovalForMutations: boolean;
    sandboxNetwork: boolean;
    maxResponseBytes: number;
    allowedHosts: string[];
    riskLevel: IntegrationRiskLevel;
  };
  installPlan: Array<{ step: string; why: string; target?: string }>;
  receipts: Array<{ type: string; summary: string; payload?: JsonObject }>;
  companyOsFit: {
    connectorAccount: string;
    toolCatalog: string;
    externalAdapter: string;
    executor: string;
    beads: string;
    evidence: string;
  };
};

type IntegrationSeed = {
  key: string;
  label: string;
  category: string;
  domains: string[];
  aliases: string[];
  homepageUrl?: string;
  docsUrl?: string;
  auth: IntegrationAuthKind;
  envVars: string[];
  scopes: string[];
  riskLevel: IntegrationRiskLevel;
  surfaces: Omit<IntegrationSurface, "basis" | "status">[];
  notes: string;
};

export const INTEGRATION_DISCOVERY_CATALOG: IntegrationSeed[] = [
  {
    key: "github",
    label: "GitHub",
    category: "dev",
    domains: ["github.com", "api.github.com"],
    aliases: ["repo", "pull request", "issue", "actions", "ci"],
    homepageUrl: "https://github.com",
    docsUrl: "https://docs.github.com/rest",
    auth: "bearer",
    envVars: ["GITHUB_TOKEN"],
    scopes: ["repo", "read:org", "workflow"],
    riskLevel: "high",
    surfaces: [
      { kind: "openapi", label: "REST API", endpoint: "https://api.github.com", docsUrl: "https://docs.github.com/rest", operations: ["issues", "pulls", "checks", "repos"] },
      { kind: "graphql", label: "GraphQL API", endpoint: "https://api.github.com/graphql", docsUrl: "https://docs.github.com/graphql" },
      { kind: "webhook", label: "Webhooks", docsUrl: "https://docs.github.com/webhooks", operations: ["push", "pull_request", "issues"] },
      { kind: "cli", label: "gh CLI", docsUrl: "https://cli.github.com/manual" },
    ],
    notes: "Repository, PR, CI, and issue automation.",
  },
  {
    key: "slack",
    label: "Slack",
    category: "communication",
    domains: ["slack.com", "api.slack.com"],
    aliases: ["chat", "notification", "channel", "incident"],
    homepageUrl: "https://slack.com",
    docsUrl: "https://api.slack.com",
    auth: "bearer",
    envVars: ["SLACK_BOT_TOKEN"],
    scopes: ["chat:write", "channels:read", "commands", "users:read"],
    riskLevel: "medium",
    surfaces: [
      { kind: "http", label: "Web API", endpoint: "https://slack.com/api", docsUrl: "https://api.slack.com/web" },
      { kind: "webhook", label: "Events API", docsUrl: "https://api.slack.com/apis/connections/events-api" },
      { kind: "mcp", label: "Slack MCP bridge", operations: ["send_message", "read_channel"] },
    ],
    notes: "Notifications, triage, and operator handoffs.",
  },
  {
    key: "notion",
    label: "Notion",
    category: "knowledge",
    domains: ["notion.so", "api.notion.com"],
    aliases: ["wiki", "docs", "database", "knowledge base"],
    homepageUrl: "https://www.notion.so",
    docsUrl: "https://developers.notion.com",
    auth: "bearer",
    envVars: ["NOTION_API_KEY"],
    scopes: ["read_content", "insert_content", "update_content"],
    riskLevel: "medium",
    surfaces: [
      { kind: "http", label: "Notion API", endpoint: "https://api.notion.com/v1", docsUrl: "https://developers.notion.com/reference" },
      { kind: "mcp", label: "Notion MCP bridge", operations: ["search_pages", "update_database"] },
    ],
    notes: "Docs, SOPs, CRM, and internal knowledge sync.",
  },
  {
    key: "stripe",
    label: "Stripe",
    category: "finance",
    domains: ["stripe.com", "api.stripe.com"],
    aliases: ["billing", "subscription", "invoice", "payment", "refund"],
    homepageUrl: "https://stripe.com",
    docsUrl: "https://docs.stripe.com/api",
    auth: "bearer",
    envVars: ["STRIPE_SECRET_KEY"],
    scopes: ["read_write"],
    riskLevel: "high",
    surfaces: [
      { kind: "openapi", label: "Stripe OpenAPI", endpoint: "https://api.stripe.com/v1", docsUrl: "https://docs.stripe.com/api" },
      { kind: "webhook", label: "Billing webhooks", docsUrl: "https://docs.stripe.com/webhooks", operations: ["invoice.paid", "customer.subscription.updated", "charge.refunded"] },
    ],
    notes: "Revenue, subscriptions, invoices, and payment operations.",
  },
  {
    key: "linear",
    label: "Linear",
    category: "project_management",
    domains: ["linear.app", "api.linear.app"],
    aliases: ["issue", "roadmap", "project", "sprint"],
    homepageUrl: "https://linear.app",
    docsUrl: "https://developers.linear.app",
    auth: "bearer",
    envVars: ["LINEAR_API_KEY"],
    scopes: ["read", "write"],
    riskLevel: "medium",
    surfaces: [
      { kind: "graphql", label: "Linear GraphQL", endpoint: "https://api.linear.app/graphql", docsUrl: "https://developers.linear.app/docs/graphql/working-with-the-graphql-api" },
      { kind: "webhook", label: "Linear webhooks", docsUrl: "https://developers.linear.app/docs/graphql/webhooks" },
    ],
    notes: "Roadmap, issue sync, and engineering execution.",
  },
  {
    key: "google_workspace",
    label: "Google Workspace",
    category: "productivity",
    domains: ["google.com", "workspace.google.com", "googleapis.com"],
    aliases: ["gmail", "drive", "calendar", "docs", "sheets"],
    homepageUrl: "https://workspace.google.com",
    docsUrl: "https://developers.google.com/workspace",
    auth: "oauth2",
    envVars: ["GOOGLE_OAUTH_CLIENT_ID", "GOOGLE_OAUTH_CLIENT_SECRET"],
    scopes: ["gmail.readonly", "drive.readonly", "calendar.readonly", "documents", "spreadsheets"],
    riskLevel: "high",
    surfaces: [
      { kind: "http", label: "Google APIs", endpoint: "https://www.googleapis.com", docsUrl: "https://developers.google.com/workspace" },
      { kind: "mcp", label: "Workspace MCP bridge", operations: ["gmail_search", "drive_search", "calendar_list"] },
    ],
    notes: "Mail, files, calendars, docs, and sheets.",
  },
  {
    key: "openai",
    label: "OpenAI",
    category: "ai",
    domains: ["openai.com", "api.openai.com"],
    aliases: ["gpt", "realtime", "responses", "embeddings", "voice"],
    homepageUrl: "https://platform.openai.com",
    docsUrl: "https://platform.openai.com/docs",
    auth: "bearer",
    envVars: ["OPENAI_API_KEY"],
    scopes: ["models", "responses", "realtime", "embeddings"],
    riskLevel: "medium",
    surfaces: [
      { kind: "http", label: "OpenAI API", endpoint: "https://api.openai.com/v1", docsUrl: "https://platform.openai.com/docs/api-reference" },
      { kind: "webhook", label: "Realtime session events", docsUrl: "https://platform.openai.com/docs/guides/realtime" },
    ],
    notes: "Inference, embeddings, realtime voice, and structured outputs.",
  },
  {
    key: "openrouter",
    label: "OpenRouter",
    category: "ai",
    domains: ["openrouter.ai"],
    aliases: ["model gateway", "llm router", "free model", "models"],
    homepageUrl: "https://openrouter.ai",
    docsUrl: "https://openrouter.ai/docs",
    auth: "bearer",
    envVars: ["OPENROUTER_API_KEY"],
    scopes: ["chat.completions"],
    riskLevel: "medium",
    surfaces: [
      { kind: "http", label: "OpenAI-compatible API", endpoint: "https://openrouter.ai/api/v1", docsUrl: "https://openrouter.ai/docs" },
    ],
    notes: "Model routing and unified LLM access.",
  },
  {
    key: "firecrawl",
    label: "Firecrawl",
    category: "research",
    domains: ["firecrawl.dev", "api.firecrawl.dev"],
    aliases: ["crawl", "scrape", "extract", "website"],
    homepageUrl: "https://www.firecrawl.dev",
    docsUrl: "https://docs.firecrawl.dev",
    auth: "bearer",
    envVars: ["FIRECRAWL_API_KEY"],
    scopes: ["scrape", "crawl", "map"],
    riskLevel: "medium",
    surfaces: [
      { kind: "http", label: "Firecrawl API", endpoint: "https://api.firecrawl.dev", docsUrl: "https://docs.firecrawl.dev/api-reference" },
    ],
    notes: "Website extraction and competitor research.",
  },
  {
    key: "searxng",
    label: "SearXNG",
    category: "research",
    domains: ["searxng.org"],
    aliases: ["search", "metasearch", "news", "science"],
    homepageUrl: "https://docs.searxng.org",
    docsUrl: "https://docs.searxng.org/dev/search_api.html",
    auth: "none",
    envVars: ["HSM_SEARXNG_URL"],
    scopes: ["search"],
    riskLevel: "low",
    surfaces: [
      { kind: "http", label: "JSON search API", endpoint: "/search?format=json", docsUrl: "https://docs.searxng.org/dev/search_api.html", operations: ["general", "news", "science"] },
    ],
    notes: "Private metasearch for AgentChat research.",
  },
  {
    key: "baselayer",
    label: "BaseLayer Browser Hosting",
    category: "browser",
    domains: ["baselayer.io"],
    aliases: ["browser", "cdp", "chromium", "web automation"],
    docsUrl: "https://baselayer.io",
    auth: "api_key",
    envVars: ["BASELAYER_API_KEY"],
    scopes: ["browser.sessions"],
    riskLevel: "high",
    surfaces: [
      { kind: "browser", label: "Hosted browser session", operations: ["create_session", "connect_cdp", "close_session"] },
      { kind: "http", label: "Provider API" },
    ],
    notes: "Managed browser sessions for web workflows.",
  },
];

export function discoverCompanyIntegrations(request: IntegrationDiscoveryRequest = {}): IntegrationDiscoveryDocument[] {
  const normalized = normalizeRequest(request);
  const limit = clampInt(request.limit ?? 8, 1, 25);
  const scored = INTEGRATION_DISCOVERY_CATALOG.map((seed) => ({ seed, score: scoreSeed(seed, normalized) }))
    .filter(({ score }) => score > 0 || !normalized.hasInput)
    .sort((a, b) => b.score - a.score || a.seed.label.localeCompare(b.seed.label))
    .slice(0, limit)
    .map(({ seed, score }) => buildDiscoveryDocument(seed, normalized, score));

  if (scored.length > 0) return scored;
  return [buildCustomDiscoveryDocument(normalized)];
}

export function buildDiscoveryDocument(
  seed: IntegrationSeed,
  normalized: NormalizedIntegrationRequest,
  score = 1,
): IntegrationDiscoveryDocument {
  const surfaces = seed.surfaces
    .filter((surface) => normalized.desiredSurfaces.length === 0 || normalized.desiredSurfaces.includes(surface.kind))
    .map((surface) => ({
      ...surface,
      basis: "seeded" as const,
      status: surface.kind === "graphql"
        ? ("unavailable" as const)
        : surface.endpoint || surface.docsUrl || surface.operations?.length
          ? ("ready" as const)
          : ("candidate" as const),
      unavailableReason: surface.kind === "graphql"
        ? "GraphQL runtime unavailable: discovery is informational and cannot be installed or executed."
        : undefined,
    }));
  const selectedSurfaces = surfaces.length > 0 ? surfaces : [{
    kind: "http" as const,
    label: `${seed.label} HTTP API`,
    basis: "discovered" as const,
    status: "candidate" as const,
    docsUrl: seed.docsUrl,
  }];
  const credentials: IntegrationCredentialHint[] = [{
    kind: seed.auth,
    label: `${seed.label} ${seed.auth === "oauth2" ? "OAuth" : "credential"}`,
    envVars: seed.envVars,
    scopes: seed.scopes,
    required: seed.auth !== "none",
    basis: "seeded",
  }];
  const rawBasis: IntegrationBasis[] = ["seeded", normalized.domain ? "detected" : "declared"];
  const basis = rawBasis.filter(uniqueBasis);
  return {
    schema: "hsm.company_os.integration_discovery.v1",
    providerKey: seed.key,
    label: seed.label,
    category: seed.category,
    homepageUrl: seed.homepageUrl,
    docsUrl: seed.docsUrl,
    confidence: confidenceFromScore(score, normalized.hasInput),
    basis,
    matchedInputs: normalized.inputs,
    aliases: seed.aliases,
    domains: seed.domains,
    surfaces: selectedSurfaces,
    credentials,
    toolBlueprints: buildToolBlueprints(seed, selectedSurfaces),
    execution: {
      runtime: "executor",
      requestSchema: COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
      responseSchema: COMPANY_OS_EXECUTOR_RESPONSE_SCHEMA,
      modelAgnostic: true,
      credentialMode: "reference_only",
      authority: "company_os",
    },
    policy: buildPolicy(seed, selectedSurfaces),
    installPlan: buildInstallPlan(seed, selectedSurfaces, credentials),
    receipts: buildReceipts(seed, normalized, selectedSurfaces),
    companyOsFit: {
      connectorAccount: "Store credentials in connector_accounts or an env/vault-backed credential provider; never inline secrets in prompts.",
      toolCatalog: "Import supported surfaces into company_tool_catalog so AgentChat can discover, describe, and call them with receipts.",
      externalAdapter: "Treat MCP, CLI, browser, and remote-agent surfaces as Executor adapters routed through policy and reputation.",
      executor: "Every executable adapter receives the model-neutral Company OS Executor contract; model/provider selection stays outside the integration record.",
      beads: "Create Beads for connection setup, health checks, owner approval, and follow-up automation.",
      evidence: "Every call should produce policy_decision, tool_call_started, tool_call_completed, and integration_health_check receipts.",
    },
  };
}

function buildCustomDiscoveryDocument(normalized: NormalizedIntegrationRequest): IntegrationDiscoveryDocument {
  const host = normalized.domain || "custom-service";
  const label = titleCase(normalized.declaredName || host.replace(/\.[a-z]+$/i, "").replace(/[-_.]+/g, " "));
  const seed: IntegrationSeed = {
    key: slugify(label || host),
    label,
    category: normalized.category || "custom",
    domains: normalized.domain ? [normalized.domain] : [],
    aliases: normalized.words,
    homepageUrl: normalized.url,
    docsUrl: normalized.url,
    auth: "api_key",
    envVars: [`${slugify(label || host).toUpperCase()}_API_KEY`],
    scopes: ["read"],
    riskLevel: "medium",
    surfaces: [
      { kind: "openapi", label: "OpenAPI candidate", docsUrl: normalized.url },
      { kind: "http", label: "HTTP API candidate", endpoint: normalized.url },
      { kind: "browser", label: "Browser workflow candidate", docsUrl: normalized.url },
    ],
    notes: "Custom service detected from operator input.",
  };
  return buildDiscoveryDocument(seed, normalized, 2);
}

type NormalizedIntegrationRequest = {
  query: string;
  domain: string;
  url?: string;
  declaredName?: string;
  category?: string;
  desiredSurfaces: IntegrationSurfaceKind[];
  words: string[];
  inputs: string[];
  hasInput: boolean;
};

function normalizeRequest(request: IntegrationDiscoveryRequest): NormalizedIntegrationRequest {
  const url = cleanString(request.url);
  const query = cleanString(request.query);
  const declaredName = cleanString(request.declaredName);
  const domain = normalizeDomain(request.domain) || normalizeDomain(url) || normalizeDomain(query);
  const category = cleanString(request.category)?.toLowerCase();
  const words = tokenize([query, declaredName, domain, category].filter(Boolean).join(" "));
  const desiredSurfaces = (request.desiredSurfaces ?? []).filter((kind): kind is IntegrationSurfaceKind =>
    SURFACE_KINDS.has(kind),
  );
  const inputs = [query, domain, url, declaredName, category].filter((v): v is string => Boolean(v));
  return {
    query: query ?? "",
    domain: domain ?? "",
    url,
    declaredName,
    category,
    desiredSurfaces,
    words,
    inputs,
    hasInput: inputs.length > 0 || desiredSurfaces.length > 0,
  };
}

const SURFACE_KINDS = new Set<IntegrationSurfaceKind>(["http", "openapi", "graphql", "mcp", "cli", "webhook", "rss", "browser"]);

function scoreSeed(seed: IntegrationSeed, request: NormalizedIntegrationRequest): number {
  let score = 0;
  if (request.domain && seed.domains.some((domain) => domain === request.domain || domain.endsWith(`.${request.domain}`) || request.domain.endsWith(`.${domain}`))) {
    score += 20;
  }
  if (request.category && seed.category === request.category) score += 4;
  for (const word of request.words) {
    if (seed.key.includes(word)) score += 5;
    if (seed.label.toLowerCase().includes(word)) score += 4;
    if (seed.category.includes(word)) score += 3;
    if (seed.aliases.some((alias) => alias.toLowerCase().includes(word) || word.includes(alias.toLowerCase()))) score += 3;
    if (seed.domains.some((domain) => domain.includes(word))) score += 2;
    if (seed.notes.toLowerCase().includes(word)) score += 1;
  }
  if (request.desiredSurfaces.length > 0) {
    const matchingSurfaces = seed.surfaces.filter((surface) => request.desiredSurfaces.includes(surface.kind)).length;
    score += matchingSurfaces * 3;
    if (matchingSurfaces === 0) score -= 4;
  }
  return score;
}

function buildToolBlueprints(seed: IntegrationSeed, surfaces: IntegrationSurface[]): IntegrationToolBlueprint[] {
  return surfaces.filter((surface) => surface.status !== "unavailable").map((surface) => ({
    toolKey: `company_integration_${seed.key}_${surface.kind}`,
    displayName: `${seed.label} ${surface.label}`,
    description: `Governed ${surface.kind} surface for ${seed.label}: ${seed.notes}`,
    surfaceKind: surface.kind,
    installTarget: installTargetForSurface(surface.kind),
    executorAdapter: executorAdapterForSurface(surface.kind),
    executorRequestSchema: COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
    requiredPermissions: permissionsForSurface(surface.kind, seed.riskLevel),
    approvalMode: seed.riskLevel === "high" || ["webhook", "cli", "browser"].includes(surface.kind) ? "required" : "policy",
    expectedReceipts: ["integration_discovery", "policy_decision", "tool_call_started", "tool_call_completed"],
  }));
}

function executorAdapterForSurface(kind: IntegrationSurfaceKind): IntegrationExecutorAdapter {
  if (kind === "openapi" || kind === "http") return "openapi_http";
  if (kind === "mcp") return "executor_mcp";
  return "external_adapter";
}

function installTargetForSurface(kind: IntegrationSurfaceKind): IntegrationToolBlueprint["installTarget"] {
  if (kind === "openapi" || kind === "http") return "openapi_ingest";
  // Defensive fallback only: unavailable GraphQL surfaces are filtered before
  // blueprint construction and therefore never become install candidates.
  if (kind === "graphql") return "external_adapter";
  if (kind === "mcp") return "mcp_tool";
  if (kind === "browser") return "browser_lane";
  return "external_adapter";
}

function permissionsForSurface(kind: IntegrationSurfaceKind, risk: IntegrationRiskLevel): string[] {
  const base = ["network"];
  if (["openapi", "graphql", "http"].includes(kind)) base.push("data.read");
  if (["webhook", "cli", "browser", "mcp"].includes(kind)) base.push("adapter.invoke");
  if (risk === "high") base.push("approval.required");
  return base;
}

function buildPolicy(seed: IntegrationSeed, surfaces: IntegrationSurface[]): IntegrationDiscoveryDocument["policy"] {
  return {
    routeThroughToolRegistry: surfaces.some((surface) => surface.status !== "unavailable"),
    routeThroughReputation: true,
    useConnectorAccount: seed.auth !== "none",
    requireApprovalForMutations: seed.riskLevel !== "low",
    sandboxNetwork: surfaces.some((surface) => ["cli", "browser"].includes(surface.kind)),
    maxResponseBytes: 4 * 1024 * 1024,
    allowedHosts: seed.domains,
    riskLevel: seed.riskLevel,
  };
}

function buildInstallPlan(
  seed: IntegrationSeed,
  surfaces: IntegrationSurface[],
  credentials: IntegrationCredentialHint[],
): IntegrationDiscoveryDocument["installPlan"] {
  const auth = credentials[0];
  const availableSurfaces = surfaces.filter((surface) => surface.status !== "unavailable");
  const unavailableSurfaces = surfaces.filter((surface) => surface.status === "unavailable");
  if (availableSurfaces.length === 0) {
    return [
      {
        step: "Keep unavailable surfaces informational",
        why: `${unavailableSurfaces.map((surface) => surface.kind).join(", ")} cannot be installed or executed until a typed runtime exists.`,
        target: "external adapters",
      },
      {
        step: "Add a typed runtime before installation",
        why: "Do not create tool candidates, health checks, agent capabilities, or execution receipts until the runtime validates and executes this surface.",
        target: "ToolRegistry",
      },
    ];
  }
  const steps: IntegrationDiscoveryDocument["installPlan"] = [
    {
      step: "Create connector account",
      why: auth.required
        ? `Bind ${auth.envVars.join(" or ")} through connector_accounts, env, or vault-backed credentials.`
        : "No secret is required; still keep a connector account if you need per-company policy metadata.",
      target: "connector_accounts",
    },
    {
      step: "Import surfaces",
      why: availableSurfaces.length > 0
        ? `Register ${availableSurfaces.map((surface) => surface.kind).join(", ")} surfaces as Executor-backed Company OS tools or adapters.`
        : "No discovered surface has an executable runtime, so there is nothing to import.",
      target: "company_tool_catalog",
    },
    {
      step: "Bind the Executor contract",
      why: "Keep provider transport behind the model-neutral Executor request/response seam; Company OS retains identity, policy, idempotency, receipts, and bounded evidence.",
      target: "executor",
    },
    {
      step: "Attach policy and reputation",
      why: "All calls should pass through ToolRegistry policy, reputation scoring, and response-size limits.",
      target: "ToolRegistry",
    },
    {
      step: "Run health check",
      why: "Verify credentials, allowed hosts, and expected receipts before attaching to production agents.",
      target: "integration_health_check",
    },
    {
      step: "Attach to agent",
      why: `Expose ${seed.label} only to roles that need it and create approval Beads for risky actions.`,
      target: "agent_capabilities",
    },
  ];
  if (unavailableSurfaces.length > 0) {
    steps.splice(1, 0, {
      step: "Keep unavailable surfaces informational",
      why: `${unavailableSurfaces.map((surface) => surface.kind).join(", ")} cannot be installed or executed until a typed runtime exists.`,
      target: "external adapters",
    });
  }
  return steps;
}

function buildReceipts(
  seed: IntegrationSeed,
  request: NormalizedIntegrationRequest,
  surfaces: IntegrationSurface[],
): IntegrationDiscoveryDocument["receipts"] {
  const availableCount = surfaces.filter((surface) => surface.status !== "unavailable").length;
  const unavailableCount = surfaces.length - availableCount;
  const receipts: IntegrationDiscoveryDocument["receipts"] = [
    {
      type: "integration_discovery_requested",
      summary: `Matched ${seed.label} from ${request.inputs.length ? request.inputs.join(", ") : "catalog browse"}.`,
      payload: { matched_inputs: request.inputs },
    },
    {
      type: "integration_surfaces_declared",
      summary: `${availableCount} executable surface(s) prepared for Company OS import; ${unavailableCount} unavailable surface(s) remain informational.`,
      payload: {
        surfaces: surfaces.map((surface) => surface.kind),
        executor_request_schema: COMPANY_OS_EXECUTOR_REQUEST_SCHEMA,
        model_agnostic: true,
      },
    },
  ];
  if (availableCount > 0) receipts.push({
      type: "integration_policy_attached",
      summary: "Policy, reputation, credential, and receipt requirements attached to the integration plan.",
      payload: { provider_key: seed.key, risk_level: seed.riskLevel },
  });
  if (unavailableCount > 0) receipts.push({
    type: "integration_runtime_unavailable",
    summary: `${unavailableCount} surface(s) are discovery-only; no execution receipts are promised.`,
    payload: { provider_key: seed.key, unavailable_count: unavailableCount },
  });
  return receipts;
}

function normalizeDomain(value?: string): string {
  const raw = cleanString(value);
  if (!raw) return "";
  try {
    const parsed = new URL(raw.includes("://") ? raw : `https://${raw}`);
    return parsed.hostname.replace(/^www\./, "").toLowerCase();
  } catch {
    const domain = raw
      .replace(/^https?:\/\//i, "")
      .replace(/^www\./i, "")
      .split(/[/?#\s]/)[0]
      .toLowerCase();
    return domain.includes(".") ? domain : "";
  }
}

function tokenize(value: string): string[] {
  return Array.from(new Set(value.toLowerCase().split(/[^a-z0-9]+/).filter((word) => word.length >= 2)));
}

function cleanString(value?: string): string | undefined {
  const trimmed = value?.trim();
  return trimmed ? trimmed.slice(0, 500) : undefined;
}

function slugify(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "") || "custom";
}

function titleCase(value: string): string {
  return value.replace(/\w\S*/g, (word) => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase());
}

function clampInt(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, Math.trunc(value)));
}

function confidenceFromScore(score: number, hasInput: boolean): number {
  if (!hasInput) return 0.45;
  return Math.min(0.98, Math.max(0.35, score / 24));
}

function uniqueBasis(value: IntegrationBasis, index: number, array: IntegrationBasis[]): boolean {
  return array.indexOf(value) === index;
}
