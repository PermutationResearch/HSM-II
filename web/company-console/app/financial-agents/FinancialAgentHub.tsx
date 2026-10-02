"use client";

import { useState } from "react";
import { ArrowRight, ArrowUpRight, Check, Copy } from "lucide-react";
import { FINANCIAL_CONNECTORS, FINANCIAL_CONNECTOR_CATEGORIES } from "@/app/lib/financial-connectors";
import { FinancialExplore } from "./FinancialExplore";
import styles from "./financial-agents.module.css";

export function FinancialAgentHub() {
  const [copied, setCopied] = useState<"catalog" | "mcp" | null>(null);

  async function copy(value: string, which: "catalog" | "mcp") {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(which);
      window.setTimeout(() => setCopied(null), 1800);
    } catch {
      setCopied(null);
    }
  }

  const mcpConfig = JSON.stringify({
    mcpServers: { "arb-radar": { type: "http", url: "https://radar.example.com/mcp", headers: { Authorization: "Bearer YOUR_KEY" } } },
  }, null, 2);

  return (
    <div className={styles.shell}>
      <header className={styles.topbar}>
        <a className={styles.wordmark} href="/financial-agents" aria-label="Financial Agent Connections home">
          <span className={styles.mark} aria-hidden="true"><span /><span /><span /></span>
          <span>FINANCIAL <span className={styles.wordmarkLight}>AGENTS</span></span>
        </a>
        <nav className={styles.topLinks} aria-label="Primary">
          <a href="#how-it-works">How it works</a>
          <a href="#directory">Connections</a>
          <a href="/financial-agents/docs">Docs <ArrowUpRight size={14} /></a>
        </nav>
        <a className={styles.topAction} href="#directory">Explore directory <ArrowUpRight size={15} /></a>
      </header>

      <main>
        <section className={styles.cinematicHero} aria-labelledby="hero-title">
          <div className={styles.heroCopy}>
            <div className={styles.heroKicker}><span className={styles.liveDot} /> THE CONNECTION LAYER FOR FINANCIAL AGENTS</div>
            <h1 id="hero-title">The financial world,<br /><em>within reach.</em></h1>
            <p>Give your agent a clear path to market data, trading venues, on-chain tools, and the interfaces behind them.</p>
            <div className={styles.heroActions}>
              <a className={styles.primaryAction} href="#directory">Explore connections <ArrowUpRight size={18} /></a>
              <a className={styles.secondaryAction} href="/financial-agents/docs">Read the docs <ArrowRight size={18} /></a>
            </div>
          </div>
          <div className={styles.heroStage} aria-label="Illustrative connection discovery flow">
            <div className={styles.stageGlow} aria-hidden="true" />
            <div className={styles.stagePrompt}><span className={styles.promptSpark}>✳</span><span>Where can my agent read Solana liquidity and Robinhood Chain flow?</span></div>
            <div className={styles.stageResult}>
              <div className={styles.stageResultTop}><span className={styles.stagePulse} /> DISCOVERY RESULT <span>01 / {FINANCIAL_CONNECTORS.length}</span></div>
              <div className={styles.stageResultTitle}>Arb Radar <span>MCP</span></div>
              <p>One read-only gateway for venue signals, chain data, strategy status, and route reports.</p>
              <div className={styles.stageResultFoot}><span>REPO-BACKED</span><a href="#directory">VIEW CONNECTION ↗</a></div>
            </div>
            <div className={styles.stageLabels}><span>MARKET DATA</span><span>TRADING VENUES</span><span>ON-CHAIN</span><span>AGENT GATEWAYS</span></div>
          </div>
          <p className={styles.stageCaption}>Illustrative discovery flow. Live access depends on each provider&apos;s setup and permissions.</p>
        </section>

        <section className={styles.introBand} aria-label="Directory summary">
          <span>{FINANCIAL_CONNECTORS.length} CURATED CONNECTIONS</span>
          <span>{String(FINANCIAL_CONNECTOR_CATEGORIES.length - 1).padStart(2, "0")} AREAS OF THE FINANCIAL STACK</span>
          <span>ONE MACHINE-READABLE INDEX</span>
          <a href="/financial-agents/docs">HOW TO USE IT <ArrowUpRight size={14} /></a>
        </section>

        <section id="how-it-works" className={styles.story} aria-labelledby="story-title">
          <div className={styles.storyIntro}><span className={styles.storyEyebrow}>WHAT THIS IS</span><h2 id="story-title">One place to find<br /><em>the right connection.</em></h2><p>Financial agents need more than a list of APIs. They need to know what each interface can do, how to reach it, and whether it is already backed by a working adapter.</p></div>
          <div className={styles.storySteps}>
            <article><span>01 / DISCOVER</span><h3>Find the surface</h3><p>Search across MCP gateways, market data APIs, venue feeds, SDKs, and local tools.</p></article>
            <article><span>02 / INSPECT</span><h3>Know the boundary</h3><p>See the interface, access requirements, source documentation, and implementation status before connecting.</p></article>
            <article><span>03 / CONNECT</span><h3>Choose your path</h3><p>Use the repo-backed gateway today or follow the provider setup notes to build a scoped adapter.</p></article>
          </div>
        </section>

        <FinancialExplore />

        <section id="agent-access" className={styles.accessSection} aria-labelledby="access-title">
          <div><div className={styles.eyebrow}>FOR BUILDERS AND AGENTS</div><h2 id="access-title">The first call is<br /><em>discovery.</em></h2><p>Point an agent at the machine-readable catalog. Use the connection profile to choose a narrow read path before adding credentials or execution authority.</p><a className={styles.docsLink} href="/financial-agents/docs">Read the integration guide <ArrowUpRight size={16} /></a></div>
          <div className={styles.accessCard}>
            <div className={styles.accessCardTop}><span>CATALOG ENDPOINT</span><span>JSON · V1</span></div>
            <div className={styles.codeLine}><span className={styles.method}>GET</span><code>/api/financial-connectors</code><button type="button" onClick={() => void copy(`${window.location.origin}/api/financial-connectors`, "catalog")} aria-label="Copy catalog URL">{copied === "catalog" ? <Check size={17} /> : <Copy size={17} />}</button></div>
            <p>Returns names, interfaces, access requirements, source links and availability labels. No credentials are exposed.</p>
            <div className={styles.accessDivider} />
            <div className={styles.accessCardTop}><span>REPO MCP GATEWAY</span><span>ARB RADAR</span></div>
            <div className={styles.codeLine}><span className={styles.method}>MCP</span><code>https://radar.example.com/mcp</code><button type="button" onClick={() => void copy(mcpConfig, "mcp")} aria-label="Copy example Arb Radar MCP config">{copied === "mcp" ? <Check size={17} /> : <Copy size={17} />}</button></div>
            <p>Example host only. Deploy Arb Radar and replace the URL; protected deployments also need an API key.</p>
          </div>
        </section>
      </main>
      <footer className={styles.footer}><span className={styles.wordmark}>FINANCIAL <span className={styles.wordmarkLight}>AGENTS</span></span><span>Connection intelligence for agents.</span><a href="/financial-agents/docs">Docs <ArrowUpRight size={14} /></a><a href="/workspace/credentials">Open Company OS <ArrowUpRight size={14} /></a></footer>
    </div>
  );
}
