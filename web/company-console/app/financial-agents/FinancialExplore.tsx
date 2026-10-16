"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, ArrowUpRight, ChevronDown, Search, X } from "lucide-react";
import { FINANCIAL_CONNECTORS, FINANCIAL_CONNECTOR_CATEGORIES, type FinancialConnector } from "@/app/lib/financial-connectors";
import styles from "./financial-explore.module.css";

type Category = (typeof FINANCIAL_CONNECTOR_CATEGORIES)[number];
type InterfaceFilter = FinancialConnector["kind"] | "All";

const INTERFACES: readonly { kind: InterfaceFilter; label: string; heading: string }[] = [
  { kind: "All", label: "All tools", heading: "All connections" },
  { kind: "MCP", label: "MCP", heading: "Featured MCPs" },
  { kind: "REST API", label: "API", heading: "Featured APIs" },
  { kind: "SDK", label: "SDK", heading: "Featured SDKs" },
  { kind: "CLI", label: "CLI", heading: "Featured CLI tools" },
  { kind: "WebSocket", label: "Streams", heading: "Featured streams" },
  { kind: "gRPC", label: "gRPC", heading: "Streaming infrastructure" },
  { kind: "Skill", label: "Skills", heading: "Development skills" },
  { kind: "Monitoring", label: "Monitoring", heading: "Monitoring stacks" },
  { kind: "Application", label: "Apps", heading: "Reference applications" },
  { kind: "Directory", label: "Directories", heading: "Ecosystem directories" },
];

const STATUS_DESCRIPTION = {
  "Repo-backed": "A gateway or venue path exists in this repository. Configuration may still be needed.",
  "Official interface": "The provider documents this interface. A Company OS adapter is not implied.",
  "Community project": "An independent project with an upstream source. Review its code, credentials and permissions before use.",
  Researched: "Repository research describes the interface; a direct adapter is not implemented.",
} satisfies Record<FinancialConnector["availability"], string>;

const PAGE_SIZE = 12;

function hasInterface(connector: FinancialConnector, kind: InterfaceFilter) {
  return kind === "All" || (connector.interfaces ?? [connector.kind]).includes(kind);
}

function matches(connector: FinancialConnector, query: string) {
  return [connector.name, connector.category, connector.kind, connector.access, connector.description, connector.setup, connector.agentUse, ...(connector.interfaces ?? []), ...(connector.capabilities ?? []), ...connector.tags]
    .join(" ").toLowerCase().includes(query);
}

function isCategory(value: string): value is Category {
  return FINANCIAL_CONNECTOR_CATEGORIES.some((item) => item === value);
}

export function FinancialExplore() {
  const [kind, setKind] = useState<InterfaceFilter>("All");
  const [category, setCategory] = useState<Category>("All");
  const [query, setQuery] = useState("");
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [shown, setShown] = useState(PAGE_SIZE);
  const searchRef = useRef<HTMLInputElement>(null);
  const sectionRef = useRef<HTMLElement>(null);
  const normalizedQuery = query.trim().toLowerCase();

  const filtered = useMemo(() => FINANCIAL_CONNECTORS.filter((connector) =>
    hasInterface(connector, kind) &&
    (category === "All" || connector.category === category) &&
    matches(connector, normalizedQuery),
  ), [kind, category, normalizedQuery]);
  const featuredMode = kind === "All" && category === "All" && !normalizedQuery;

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === "/" && !(event.target instanceof HTMLInputElement) && !(event.target instanceof HTMLTextAreaElement) && !(event.target instanceof HTMLSelectElement)) {
        event.preventDefault();
        searchRef.current?.focus();
      }
      if (event.key === "Escape" && document.activeElement === searchRef.current) searchRef.current?.blur();
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, []);

  function chooseKind(next: InterfaceFilter) {
    setKind(next);
    setShown(PAGE_SIZE);
    setExpandedId(null);
  }

  function viewAll(next: InterfaceFilter) {
    chooseKind(next);
    window.requestAnimationFrame(() => sectionRef.current?.scrollIntoView({ behavior: "smooth", block: "start" }));
  }

  function renderCard(connector: FinancialConnector) {
    const expanded = expandedId === connector.id;
    const repositoryUrl = connector.repositoryPath ? `https://github.com/PermutationResearch/HSM-II/blob/main/${connector.repositoryPath}` : null;
    return <article key={connector.id} className={`${styles.card} ${expanded ? styles.cardExpanded : ""}`}>
      <button type="button" className={styles.cardButton} onClick={() => setExpandedId(expanded ? null : connector.id)} aria-expanded={expanded} aria-controls={expanded ? `${connector.id}-details` : undefined}>
        <span className={styles.cardTop}>
          <span className={styles.logo} aria-hidden="true">{connector.shortName}</span>
          <span className={styles.identity}><strong>{connector.name}</strong><small>{connector.category}</small></span>
          <ArrowUpRight className={styles.cardArrow} size={20} strokeWidth={1.6} aria-hidden="true" />
        </span>
        <span className={styles.description}>{connector.description}</span>
        <span className={styles.cardFoot}>
          <span className={`${styles.badge} ${connector.availability === "Repo-backed" ? styles.badgeRepo : connector.availability === "Researched" ? styles.badgeResearch : connector.availability === "Community project" ? styles.badgeCommunity : styles.badgeOfficial}`}>{connector.availability}</span>
          <span className={styles.kindTag}>{connector.kind}{connector.maintenance === "Archived" ? " · Archived" : ""}</span>
        </span>
      </button>
      {expanded && <div id={`${connector.id}-details`} className={styles.cardDetails}>
        <p className={styles.statusDescription}>{STATUS_DESCRIPTION[connector.availability]}</p>
        <div className={styles.detailFacts}><span><small>INTERFACE</small>{connector.kind}</span><span><small>ACCESS</small>{connector.access}</span></div>
        <div className={styles.detailText}><h4>Agent path</h4><p>{connector.agentUse}</p><h4>Setup</h4><p>{connector.setup}</p>
          {connector.interfaces && <><h4>Interfaces</h4><p>{connector.interfaces.join(" · ")}</p></>}
          {connector.endpoint && <><h4>Endpoint</h4><p><code>{connector.endpoint}</code></p></>}
          {connector.installCommand && <><h4>Install command</h4><p><code>{connector.installCommand}</code></p></>}
          {connector.authentication && <><h4>Authentication</h4><p>{connector.authentication}</p></>}
          {connector.capabilities && <><h4>Capabilities</h4><p>{connector.capabilities.join(" · ")}</p></>}
          {connector.reviewedAt && <p>Source reviewed: {connector.reviewedAt}. Live connection not tested.</p>}</div>
        <div className={styles.detailLinks}><a href={connector.documentation} target="_blank" rel="noopener noreferrer">Documentation <ArrowUpRight size={16} /></a>{repositoryUrl && repositoryUrl !== connector.documentation && <a href={repositoryUrl} target="_blank" rel="noopener noreferrer">Repo source <ArrowUpRight size={16} /></a>}</div>
      </div>}
    </article>;
  }

  return <section id="directory" ref={sectionRef} className={styles.section} aria-labelledby="directory-title">
    <div className={styles.container}>
      <div className={styles.intro}>
        <span className={styles.eyebrow}>THE FINANCIAL AGENT DIRECTORY</span>
        <h2 id="directory-title">Find the right tool<br />for the job.</h2>
        <p>Browse {FINANCIAL_CONNECTORS.length} documented connections across financial data, trading venues, on-chain tooling, and agent gateways.</p>
      </div>

      <div className={styles.controls}>
        <div className={styles.tabs} role="group" aria-label="Filter by interface">
          {INTERFACES.map((item) => {
            const count = item.kind === "All" ? FINANCIAL_CONNECTORS.length : FINANCIAL_CONNECTORS.filter((entry) => hasInterface(entry, item.kind)).length;
            return <button type="button" key={item.kind} className={`${styles.tab} ${kind === item.kind ? styles.tabActive : ""}`} onClick={() => chooseKind(item.kind)} aria-pressed={kind === item.kind}>{item.label}<span>{count}</span></button>;
          })}
        </div>
        <div className={styles.tools}>
          <div className={styles.search}><Search size={18} aria-hidden="true" /><label className={styles.srOnly} htmlFor="financial-connection-search">Search connections</label><input id="financial-connection-search" ref={searchRef} value={query} onChange={(event) => { setQuery(event.target.value); setShown(PAGE_SIZE); setExpandedId(null); }} placeholder="Search connections" />{query ? <button type="button" onClick={() => { setQuery(""); setShown(PAGE_SIZE); searchRef.current?.focus(); }} aria-label="Clear search"><X size={16} /></button> : <kbd>/</kbd>}</div>
          <label className={styles.categorySelect}><span className={styles.srOnly}>Filter by area</span><select value={category} onChange={(event) => { if (isCategory(event.target.value)) setCategory(event.target.value); setShown(PAGE_SIZE); setExpandedId(null); }}>{FINANCIAL_CONNECTOR_CATEGORIES.map((item) => <option key={item} value={item}>{item === "All" ? "All areas" : item}</option>)}</select><ChevronDown size={16} aria-hidden="true" /></label>
        </div>
      </div>

      {featuredMode ? <div className={styles.groups}>
        {INTERFACES.filter((item) => item.kind !== "All").map((item) => {
          const entries = FINANCIAL_CONNECTORS.filter((connector) => connector.kind === item.kind);
          return <div key={item.kind} className={styles.group}>
            <div className={styles.groupHeader}><div><h3>{item.heading}</h3><span>{entries.length} connections</span></div><button type="button" onClick={() => viewAll(item.kind)}>View all <ArrowRight size={17} /></button></div>
            <div className={styles.grid}>{entries.slice(0, 4).map(renderCard)}</div>
          </div>;
        })}
      </div> : <div className={styles.group}>
        <div className={styles.groupHeader}><div><h3>{normalizedQuery ? "Search results" : INTERFACES.find((item) => item.kind === kind)?.heading ?? "Connections"}</h3><span>{filtered.length} {filtered.length === 1 ? "connection" : "connections"}{category !== "All" ? ` · ${category}` : ""}</span></div><button type="button" onClick={() => { chooseKind("All"); setCategory("All"); setQuery(""); }}>View all <ArrowRight size={17} /></button></div>
        {filtered.length > 0 ? <><div className={styles.grid}>{filtered.slice(0, shown).map(renderCard)}</div>{shown < filtered.length && <button type="button" className={styles.more} onClick={() => setShown((current) => current + PAGE_SIZE)}>Show more connections <span>{filtered.length - shown} remaining</span><ArrowRight size={17} /></button>}</> : <div className={styles.empty}><strong>No connections found.</strong><p>Try another provider, interface, or area.</p><button type="button" onClick={() => { chooseKind("All"); setCategory("All"); setQuery(""); }}>Clear filters <ArrowRight size={16} /></button></div>}
      </div>}
      <p className={styles.disclaimer}>Listings identify documented interfaces. Status does not indicate a live account connection or trading permission.</p>
    </div>
  </section>;
}
