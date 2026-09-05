export type ExecutorCatalogProtocol =
  | "MCP"
  | "OpenAPI"
  | "GraphQL"
  | "Google Discovery"
  | "Microsoft Graph";

export type ExecutorCatalogEntry = {
  id: string;
  label: string;
  protocol: ExecutorCatalogProtocol;
  category: string;
  brandKey: string;
  description: string;
  logoUrl?: string;
  local?: boolean;
};

const GOOGLE_LOGO_URLS = {
  "google.calendar": "https://fonts.gstatic.com/s/i/productlogos/calendar_2020q4/v8/192px.svg",
  "google.meet": "https://fonts.gstatic.com/s/i/productlogos/meet_2020q4/v8/192px.svg",
  "google.gmail": "https://fonts.gstatic.com/s/i/productlogos/gmail_2020q4/v8/web-96dp/logo_gmail_2020q4_color_2x_web_96dp.png",
  "google.sheets": "https://fonts.gstatic.com/s/i/productlogos/sheets_2020q4/v8/192px.svg",
  "google.drive": "https://fonts.gstatic.com/s/i/productlogos/drive_2020q4/v8/192px.svg",
  "google.docs": "https://fonts.gstatic.com/s/i/productlogos/docs_2020q4/v12/192px.svg",
  "google.slides": "https://fonts.gstatic.com/s/i/productlogos/slides_2020q4/v12/192px.svg",
  "google.forms": "https://fonts.gstatic.com/s/i/productlogos/forms_2020q4/v6/192px.svg",
  "google.tasks": "https://fonts.gstatic.com/s/i/productlogos/tasks/v5/192px.svg",
  "google.people": "https://fonts.gstatic.com/s/i/productlogos/contacts_2022/v2/192px.svg",
  "google.photos-library": "https://www.gstatic.com/images/branding/product/2x/photos_96dp.png",
  "google.photos-picker": "https://www.gstatic.com/images/branding/product/2x/photos_96dp.png",
  "google.chat": "https://fonts.gstatic.com/s/i/productlogos/chat_2020q4/v8/192px.svg",
  "google.youtube-data": "https://fonts.gstatic.com/s/i/productlogos/youtube/v9/192px.svg",
  "google.search-console": "https://fonts.gstatic.com/s/i/productlogos/googleg/v6/192px.svg",
  "google.classroom": "https://fonts.gstatic.com/s/i/productlogos/classroom/v7/192px.svg",
  "google.admin-directory": "https://fonts.gstatic.com/s/i/productlogos/admin_2020q4/v6/192px.svg",
  "google.admin-reports": "https://fonts.gstatic.com/s/i/productlogos/admin_2020q4/v6/192px.svg",
  "google.apps-script": "https://fonts.gstatic.com/s/i/productlogos/apps_script/v10/192px.svg",
  "google.bigquery": "https://fonts.gstatic.com/s/i/productlogos/google_cloud/v6/192px.svg",
  "google.cloud-resource-manager": "https://fonts.gstatic.com/s/i/productlogos/google_cloud/v6/192px.svg",
} satisfies Readonly<Record<string, string>>;

const MICROSOFT_LOGO_URLS = {
  microsoft: "https://integrations.sh/logo/microsoft.com",
  outlook: "https://svgl.app/library/microsoft-outlook.svg",
  todo: "https://svgl.app/library/microsoft-todo.svg",
  onedrive: "https://svgl.app/library/microsoft-onedrive.svg",
  excel: "https://svgl.app/library/microsoft-excel.svg",
  sharepoint: "https://svgl.app/library/microsoft-sharepoint.svg",
  onenote: "https://svgl.app/library/microsoft-onenote.svg",
  teams: "https://svgl.app/library/microsoft-teams.svg",
} as const;

function microsoftLogoUrl(id: string): string {
  if (id.includes("outlook")) return MICROSOFT_LOGO_URLS.outlook;
  if (id.includes("to-do")) return MICROSOFT_LOGO_URLS.todo;
  if (id.includes("onedrive")) return MICROSOFT_LOGO_URLS.onedrive;
  if (id.includes("excel")) return MICROSOFT_LOGO_URLS.excel;
  if (id.includes("sharepoint")) return MICROSOFT_LOGO_URLS.sharepoint;
  if (id.includes("onenote")) return MICROSOFT_LOGO_URLS.onenote;
  if (id.includes("teams") || id.includes("meetings-calls")) return MICROSOFT_LOGO_URLS.teams;
  return MICROSOFT_LOGO_URLS.microsoft;
}

function googleLogoUrl(id: string): string {
  return Object.entries(GOOGLE_LOGO_URLS).find(([entryId]) => entryId === id)?.[1] ?? "https://integrations.sh/logo/google.com";
}

const mcpEntries = [
  { id: "mcp.deepwiki", label: "DeepWiki", category: "Research", brandKey: "deepwiki", description: "Explore and explain public codebases through MCP." },
  { id: "mcp.slack", label: "Slack", category: "Communication", brandKey: "slack", description: "Search channels, read context, and coordinate team work." },
  { id: "mcp.context7", label: "Context7", category: "Developer", brandKey: "context7", description: "Pull current library documentation into agent workflows." },
  { id: "mcp.browserbase", label: "Browserbase", category: "Browser", brandKey: "browserbase", description: "Run managed browser sessions for controlled web work." },
  { id: "mcp.firecrawl", label: "Firecrawl", category: "Research", brandKey: "firecrawl", description: "Extract structured information from websites and documents." },
  { id: "mcp.neon", label: "Neon", category: "Data", brandKey: "neon", description: "Inspect and operate serverless Postgres environments." },
  { id: "mcp.axiom", label: "Axiom", category: "Observability", brandKey: "axiom", description: "Query event streams and operational telemetry." },
  { id: "mcp.stripe", label: "Stripe", category: "Finance", brandKey: "stripe", description: "Work with payments, customers, subscriptions, and invoices." },
  { id: "mcp.linear", label: "Linear", category: "Project management", brandKey: "linear", description: "Search issues, update projects, and coordinate delivery." },
  { id: "mcp.notion", label: "Notion", category: "Knowledge", brandKey: "notion", description: "Search and update docs, wikis, databases, and SOPs." },
  { id: "mcp.sentry", label: "Sentry", category: "Observability", brandKey: "sentry", description: "Investigate errors, releases, and production signals." },
  { id: "mcp.cloudflare", label: "Cloudflare", category: "Infrastructure", brandKey: "cloudflare", description: "Manage edge, security, and developer platform resources." },
  { id: "mcp.chrome-devtools", label: "Chrome DevTools", category: "Browser", brandKey: "chrome", description: "Connect a trusted local browser debugging session.", local: true },
] satisfies ReadonlyArray<Omit<ExecutorCatalogEntry, "protocol"> & { protocol?: never }>;

const openApiEntries = [
  { id: "openapi.figma", label: "Figma", category: "Design", brandKey: "figma", description: "Read files, projects, comments, and design metadata." },
  { id: "openapi.stripe", label: "Stripe", category: "Finance", brandKey: "stripe", description: "Call the Stripe REST API through a normalized tool surface." },
  { id: "openapi.github", label: "GitHub REST", category: "Developer", brandKey: "github", description: "Operate repositories, pull requests, issues, and checks." },
  { id: "openapi.vercel", label: "Vercel", category: "Deployment", brandKey: "vercel", description: "Inspect projects, deployments, domains, and environments." },
  { id: "openapi.neon", label: "Neon", category: "Data", brandKey: "neon", description: "Manage branches, projects, endpoints, and databases." },
  { id: "openapi.openai", label: "OpenAI", category: "AI", brandKey: "openai", description: "Access model, response, embedding, and fine-tuning APIs." },
  { id: "openapi.sentry", label: "Sentry", category: "Observability", brandKey: "sentry", description: "Query projects, issues, events, and release health." },
  { id: "openapi.posthog", label: "PostHog", category: "Analytics", brandKey: "posthog", description: "Read product analytics, cohorts, and feature flag state." },
  { id: "openapi.exa", label: "Exa", category: "Research", brandKey: "exa", description: "Search the web with semantic retrieval and citations." },
  { id: "openapi.exa-websets", label: "Exa Websets", category: "Research", brandKey: "exa", description: "Build structured research sets from web sources." },
  { id: "openapi.axiom", label: "Axiom", category: "Observability", brandKey: "axiom", description: "Query logs and event data through HTTP tools." },
  { id: "openapi.asana", label: "Asana", category: "Project management", brandKey: "asana", description: "Read and update tasks, projects, teams, and workspaces." },
  { id: "openapi.twilio", label: "Twilio", category: "Communication", brandKey: "twilio", description: "Operate messaging, voice, and communications resources." },
  { id: "openapi.digitalocean", label: "DigitalOcean", category: "Infrastructure", brandKey: "digitalocean", description: "Manage droplets, databases, domains, and projects." },
  { id: "openapi.val-town", label: "Val Town", category: "Developer", brandKey: "valtown", description: "Discover and invoke hosted JavaScript utilities." },
  { id: "openapi.resend", label: "Resend", category: "Communication", brandKey: "resend", description: "Send and inspect transactional email through a governed API." },
  { id: "openapi.spotify", label: "Spotify", category: "Media", brandKey: "spotify", description: "Search catalog and manage playlists and playback context." },
] satisfies ReadonlyArray<Omit<ExecutorCatalogEntry, "protocol"> & { protocol?: never }>;

const googleEntries = [
  { id: "google.calendar", label: "Google Calendar", category: "Productivity", brandKey: "google_calendar", description: "Events, schedules, calendars, and meeting automation." },
  { id: "google.meet", label: "Google Meet", category: "Communication", brandKey: "google", description: "Meet spaces, conference details, and meeting context." },
  { id: "google.gmail", label: "Gmail", category: "Communication", brandKey: "gmail", description: "Mail search, drafts, labels, and owner-approved send." },
  { id: "google.sheets", label: "Google Sheets", category: "Productivity", brandKey: "google_sheets", description: "Read and update workbooks, ranges, and formulas." },
  { id: "google.drive", label: "Google Drive", category: "Storage", brandKey: "google_drive", description: "Files, folders, permissions, and document search." },
  { id: "google.docs", label: "Google Docs", category: "Productivity", brandKey: "google_docs", description: "Create, read, edit, and export documents." },
  { id: "google.slides", label: "Google Slides", category: "Productivity", brandKey: "google_slides", description: "Create and update presentations and slide content." },
  { id: "google.forms", label: "Google Forms", category: "Productivity", brandKey: "google", description: "Inspect forms, questions, responses, and publishing state." },
  { id: "google.tasks", label: "Google Tasks", category: "Productivity", brandKey: "google", description: "Manage task lists, due dates, and completion state." },
  { id: "google.people", label: "Google People", category: "Identity", brandKey: "google", description: "Read contacts and profile information within granted scopes." },
  { id: "google.photos-library", label: "Google Photos Library", category: "Media", brandKey: "google", description: "Search and manage library media within approved scopes." },
  { id: "google.photos-picker", label: "Google Photos Picker", category: "Media", brandKey: "google", description: "Select user-authorized photos for downstream workflows." },
  { id: "google.chat", label: "Google Chat", category: "Communication", brandKey: "google", description: "Work with spaces, messages, and conversation context." },
  { id: "google.youtube-data", label: "YouTube Data", category: "Media", brandKey: "youtube", description: "Search videos, channels, playlists, and metadata." },
  { id: "google.search-console", label: "Search Console", category: "Growth", brandKey: "google", description: "Inspect search performance, sites, and indexing data." },
  { id: "google.classroom", label: "Google Classroom", category: "Education", brandKey: "google", description: "Access courses, coursework, rosters, and submissions." },
  { id: "google.admin-directory", label: "Admin Directory", category: "Administration", brandKey: "google", description: "Manage users, groups, devices, and directory metadata." },
  { id: "google.admin-reports", label: "Admin Reports", category: "Administration", brandKey: "google", description: "Query audit and usage reports for a Workspace domain." },
  { id: "google.apps-script", label: "Apps Script", category: "Developer", brandKey: "google", description: "Inspect and manage Apps Script projects and deployments." },
  { id: "google.bigquery", label: "BigQuery", category: "Data", brandKey: "google", description: "Query datasets and manage approved analytics workflows." },
  { id: "google.cloud-resource-manager", label: "Cloud Resource Manager", category: "Infrastructure", brandKey: "google", description: "Inspect projects, folders, and cloud resource hierarchy." },
].map((entry) => ({ ...entry, logoUrl: googleLogoUrl(entry.id) })) satisfies ReadonlyArray<
  Omit<ExecutorCatalogEntry, "protocol"> & { protocol?: never }
>;

const microsoftEntries = [
  { id: "microsoft.profile", label: "Profile", category: "Identity", brandKey: "microsoft", description: "Read the signed-in Microsoft identity profile." },
  { id: "microsoft.my-graph-operations", label: "My Graph Operations", category: "Developer", brandKey: "microsoft", description: "Use the signed-in user context for Microsoft Graph operations." },
  { id: "microsoft.outlook-mail", label: "Outlook Mail", category: "Communication", brandKey: "microsoft", description: "Search, read, draft, and send Outlook mail with approval." },
  { id: "microsoft.outlook-calendar", label: "Outlook Calendar", category: "Productivity", brandKey: "microsoft", description: "Read calendars and create or update Outlook events." },
  { id: "microsoft.outlook-contacts", label: "Outlook Contacts", category: "Communication", brandKey: "microsoft", description: "Search and maintain Outlook contact records." },
  { id: "microsoft.to-do", label: "To Do Tasks", category: "Productivity", brandKey: "microsoft", description: "Manage Microsoft To Do lists and task state." },
  { id: "microsoft.planner", label: "Planner", category: "Project management", brandKey: "microsoft", description: "Read plans, buckets, tasks, and assignments." },
  { id: "microsoft.onedrive", label: "OneDrive Files", category: "Storage", brandKey: "microsoft", description: "Search and manage files in OneDrive." },
  { id: "microsoft.excel", label: "Excel Workbooks", category: "Productivity", brandKey: "microsoft", description: "Read and update workbook ranges and tables." },
  { id: "microsoft.sharepoint", label: "SharePoint Sites", category: "Knowledge", brandKey: "microsoft", description: "Search sites, lists, drives, and SharePoint content." },
  { id: "microsoft.onenote", label: "OneNote", category: "Knowledge", brandKey: "microsoft", description: "Search notebooks, sections, and pages." },
  { id: "microsoft.teams-chats", label: "Teams Chats", category: "Communication", brandKey: "microsoft", description: "Read and coordinate Teams chat conversations." },
  { id: "microsoft.teams-channels", label: "Teams Channels", category: "Communication", brandKey: "microsoft", description: "Work with Teams teams, channels, and messages." },
  { id: "microsoft.meetings-calls", label: "Meetings and Calls", category: "Communication", brandKey: "microsoft", description: "Inspect online meetings, calls, and attendance context." },
  { id: "microsoft.users", label: "Users", category: "Identity", brandKey: "microsoft", description: "Read directory users within approved tenant scopes." },
  { id: "microsoft.groups", label: "Groups", category: "Identity", brandKey: "microsoft", description: "Read and manage Microsoft 365 group membership." },
  { id: "microsoft.directory", label: "Directory", category: "Identity", brandKey: "microsoft", description: "Query tenant directory objects and relationships." },
  { id: "microsoft.applications", label: "Applications", category: "Administration", brandKey: "microsoft", description: "Inspect enterprise applications and registrations." },
  { id: "microsoft.identity-governance", label: "Identity and Governance", category: "Administration", brandKey: "microsoft", description: "Access governance and lifecycle resources." },
  { id: "microsoft.admin-reports", label: "Admin and Reports", category: "Administration", brandKey: "microsoft", description: "Query Microsoft 365 admin and usage reports." },
  { id: "microsoft.security-compliance", label: "Security and Compliance", category: "Security", brandKey: "microsoft", description: "Inspect security and compliance resources within scope." },
  { id: "microsoft.devices-intune", label: "Devices and Intune", category: "Infrastructure", brandKey: "microsoft", description: "Read managed devices and Intune configuration state." },
  { id: "microsoft.education", label: "Education", category: "Education", brandKey: "microsoft", description: "Access education users, classes, and assignments." },
  { id: "microsoft.search", label: "Microsoft Search", category: "Search", brandKey: "microsoft", description: "Search approved Microsoft 365 content and people." },
  { id: "microsoft.external-connections", label: "External Connections", category: "Developer", brandKey: "microsoft", description: "Manage Graph external connection resources." },
  { id: "microsoft.solutions", label: "Solutions and Employee Experience", category: "Productivity", brandKey: "microsoft", description: "Access employee experience and solution resources." },
  { id: "microsoft.platform-services", label: "Platform Services", category: "Developer", brandKey: "microsoft", description: "Use selected Microsoft Graph platform service surfaces." },
].map((entry) => ({ ...entry, logoUrl: microsoftLogoUrl(entry.id) })) satisfies ReadonlyArray<
  Omit<ExecutorCatalogEntry, "protocol"> & { protocol?: never }
>;

const graphqlEntries = [
  { id: "graphql.github", label: "GitHub GraphQL", category: "Developer", brandKey: "github", description: "Query GitHub’s graph for repositories, issues, and projects." },
  { id: "graphql.gitlab", label: "GitLab", category: "Developer", brandKey: "gitlab", description: "Query groups, projects, merge requests, and CI context." },
  { id: "graphql.linear", label: "Linear", category: "Project management", brandKey: "linear", description: "Query issues, projects, teams, and workflow state." },
  { id: "graphql.monday", label: "Monday.com", category: "Project management", brandKey: "monday", description: "Query boards, items, groups, and operational work." },
  { id: "graphql.anilist", label: "AniList", category: "Media", brandKey: "anilist", description: "Search anime and manga metadata through GraphQL." },
] satisfies ReadonlyArray<Omit<ExecutorCatalogEntry, "protocol"> & { protocol?: never }>;

export const EXECUTOR_CATALOG: readonly ExecutorCatalogEntry[] = [
  ...mcpEntries.map((entry) => ({ ...entry, protocol: "MCP" as const })),
  ...openApiEntries.map((entry) => ({ ...entry, protocol: "OpenAPI" as const })),
  ...googleEntries.map((entry) => ({ ...entry, protocol: "Google Discovery" as const })),
  ...microsoftEntries.map((entry) => ({ ...entry, protocol: "Microsoft Graph" as const })),
  ...graphqlEntries.map((entry) => ({ ...entry, protocol: "GraphQL" as const })),
];

export const EXECUTOR_CATALOG_PROTOCOLS: readonly ("All" | ExecutorCatalogProtocol)[] = [
  "All",
  "MCP",
  "OpenAPI",
  "GraphQL",
  "Google Discovery",
  "Microsoft Graph",
];
