import type { Metadata } from "next";
import { ArrowLeft, ArrowUpRight, BookOpen, ChevronRight, Search } from "lucide-react";
import { FINANCIAL_CONNECTORS } from "@/app/lib/financial-connectors";
import { CopyCode } from "./CopyCode";
import styles from "./docs.module.css";

export const metadata: Metadata = {
  title: "Documentation · Financial Agent Connections",
  description: "Get started with the financial connector catalog and the repo-backed Arb Radar MCP gateway.",
};

const catalogCommand = "curl https://your-host.example/api/financial-connectors";
const mcpConfig = `{
  "mcpServers": {
    "arb-radar": {
      "type": "http",
      "url": "https://radar.example.com/mcp",
      "headers": { "Authorization": "Bearer YOUR_KEY" }
    }
  }
}`;

function CodeBlock({ label, code }: { label: string; code: string }) {
  return <div className={styles.codeBlock}><div className={styles.codeHeader}><span>{label}</span><CopyCode code={code} /></div><pre><code>{code}</code></pre></div>;
}

export default function FinancialAgentDocsPage() {
  return <div className={styles.shell}>
    <header className={styles.topbar}>
      <a className={styles.brand} href="/financial-agents"><span className={styles.brandMark}>✳</span> Financial Agents <span className={styles.brandSlash}>/</span> <span className={styles.brandDocs}>Docs</span></a>
      <a className={styles.topSearch} href="/financial-agents#directory"><Search size={15} /> Search connections <ArrowUpRight size={14} /></a>
      <div className={styles.topActions}><a href="/financial-agents">Website <ArrowUpRight size={14} /></a><a href="https://github.com/PermutationResearch/HSM-II" target="_blank" rel="noopener noreferrer">GitHub <ArrowUpRight size={14} /></a></div>
    </header>
    <div className={styles.layout}>
      <aside className={styles.sidebar} aria-label="Documentation navigation">
        <div className={styles.sideGroup}><strong>Get started</strong><a className={styles.sideActive} href="#introduction">Introduction</a><a href="#quickstart">Quickstart</a><a href="#agent-setup">Agent setup</a></div>
        <div className={styles.sideGroup}><strong>Reference</strong><a href="#catalog-api">Catalog API</a><a href="#availability">Availability labels</a><a href="#mcp-gateway">Arb Radar MCP</a></div>
        <div className={styles.sideGroup}><strong>Concepts</strong><a href="#permissions">Credentials &amp; permissions</a><a href="#extend">Add a connection</a></div>
        <a className={styles.sideBack} href="/financial-agents"><ArrowLeft size={14} /> Back to website</a>
      </aside>

      <main className={styles.article}>
        <div id="introduction" className={styles.intro}><div className={styles.breadcrumb}>GET STARTED <ChevronRight size={13} /> INTRODUCTION</div><h1>Introduction</h1><p className={styles.lead}>A single index for the interfaces financial agents can use.</p><p>Financial Agent Connections catalogs market data APIs, trading venues, Solana and EVM tools, and agent gateways. Each listing identifies the interface, the access it needs, its source documentation, and whether this repository already has a usable adapter path.</p><div className={styles.callout}><BookOpen size={17} /><div><strong>What this is today</strong><p>The catalog is a discovery endpoint. Arb Radar is the repo-backed MCP gateway. Other providers in the directory are documented interfaces; their credentials and adapters are configured separately.</p></div></div></div>

        <section id="quickstart"><div className={styles.sectionKicker}>01 / GET STARTED</div><h2>Quickstart</h2><p>Start with the public catalog, then choose a connection with the interface and access model your agent needs.</p><ol className={styles.steps}><li><strong>Discover.</strong> Query the JSON catalog or browse the <a href="/financial-agents#directory">connection directory</a>.</li><li><strong>Inspect.</strong> Read the listing&apos;s <code>availability</code>, <code>kind</code>, <code>access</code>, and source documentation.</li><li><strong>Connect.</strong> Use the repo-backed Arb Radar endpoint or implement a narrow adapter for the selected provider.</li></ol><CodeBlock label="TERMINAL" code={catalogCommand} /><p className={styles.note}>Replace the example host with the server running the Company OS console. During local development, use <code>http://127.0.0.1:3050/api/financial-connectors</code>.</p></section>

        <section id="agent-setup"><div className={styles.sectionKicker}>02 / AGENT SETUP</div><h2>Give your agent a starting point</h2><p>An agent can read the catalog as JSON and select a provider using explicit fields. The catalog does not proxy provider calls. For a ready MCP surface, run Arb Radar and configure its URL in your MCP client.</p><div className={styles.linkGrid}><a href="#catalog-api"><span>Catalog API</span><small>Discover {FINANCIAL_CONNECTORS.length} connection profiles</small><ArrowUpRight size={16} /></a><a href="#mcp-gateway"><span>Arb Radar MCP</span><small>Connect a repo-backed agent gateway</small><ArrowUpRight size={16} /></a></div></section>

        <section id="catalog-api"><div className={styles.sectionKicker}>REFERENCE / 01</div><h2>Catalog API</h2><p><code>GET /api/financial-connectors</code> returns a versioned JSON object with a count and a <code>connectors</code> array. The response contains metadata only and requires no provider credential.</p><div className={styles.fieldTable}><div><code>id</code><span>Stable connection identifier</span></div><div><code>category</code><span>Area of the financial stack</span></div><div><code>kind</code><span>MCP, REST API, WebSocket, SDK, or CLI</span></div><div><code>availability</code><span>Source and implementation status</span></div><div><code>access</code><span>Public data, key, wallet/account, or local install</span></div><div><code>documentation</code><span>Provider or repo source URL</span></div></div><p className={styles.note}>The response is cached briefly. A listing does not imply that the endpoint is live, that an account is connected, or that trading is enabled.</p></section>

        <section id="availability"><div className={styles.sectionKicker}>REFERENCE / 02</div><h2>Availability labels</h2><div className={styles.statusList}><div><span className={styles.statusLive}>Repo-backed</span><p>The repository contains an adapter, gateway, or venue path. It may still need service configuration.</p></div><div><span>Official interface</span><p>The provider publishes the API, MCP, SDK, or CLI. This directory does not provide a configured adapter for it.</p></div><div><span>Community project</span><p>An independent MCP server with an upstream repository. Review its code, credentials, methods, and permissions before use.</p></div><div><span>Researched</span><p>Repo research documents the interface and its limits. A direct agent adapter has not been implemented here.</p></div></div></section>

        <section id="mcp-gateway"><div className={styles.sectionKicker}>REFERENCE / 03</div><h2>Arb Radar MCP</h2><p>Arb Radar serves Streamable HTTP MCP at <code>POST /mcp</code>. It exposes strategy, signal, venue, dry-run, status, and route-report tools. The same service also offers REST and SSE.</p><CodeBlock label="MCP CLIENT CONFIG · EXAMPLE" code={mcpConfig} /><p className={styles.note}>Replace the example URL and key with your deployment values. Local loopback use can run without an API-key file; non-loopback binds require one. The scanner reads and simulates; it does not sign or submit trades.</p><a className={styles.inlineLink} href="https://github.com/PermutationResearch/HSM-II/blob/main/tools/perps-arb-scanner/README.md" target="_blank" rel="noopener noreferrer">Read the Arb Radar source guide <ArrowUpRight size={14} /></a></section>

        <section id="permissions"><div className={styles.sectionKicker}>CONCEPTS / 01</div><h2>Credentials &amp; permissions</h2><p>Keep provider credentials in a credential store and attach them at the adapter boundary. A discovery response never includes keys, tokens, or a signing capability.</p><p>Start agents with read-only methods. Account mutations and order submission need separate permissions, review, and receipts. Public market data still needs freshness checks and rate-limit handling.</p></section>

        <section id="extend"><div className={styles.sectionKicker}>CONCEPTS / 02</div><h2>Add a connection</h2><p>Add a typed entry to <code>app/lib/financial-connectors.ts</code> with a stable ID, accurate interface and availability labels, setup notes, and a source URL. Add a repo path only when the implementation is present.</p><p>If you add a live adapter, document its authentication boundary, supported methods, rate limits, freshness behavior, and whether it can mutate state. The catalog is generated from the same source as the public directory.</p><a className={styles.inlineLink} href="/financial-agents#directory">Browse the current directory <ArrowUpRight size={14} /></a></section>
        <div className={styles.articleFoot}>Financial Agent Connections · Documentation</div>
      </main>

      <aside className={styles.toc} aria-label="On this page"><strong>On this page</strong><a href="#introduction">Introduction</a><a href="#quickstart">Quickstart</a><a href="#agent-setup">Agent setup</a><a href="#catalog-api">Catalog API</a><a href="#availability">Availability labels</a><a href="#mcp-gateway">Arb Radar MCP</a><a href="#permissions">Credentials &amp; permissions</a><a href="#extend">Add a connection</a></aside>
    </div>
  </div>;
}
