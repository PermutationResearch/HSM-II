import React, { useRef } from 'react';
import { createRoot } from 'react-dom/client';
import { ResearchChart } from './research-chart.jsx';
import { ComposerDataView } from './composer-data-view.jsx';
import { projectRecords } from './research-records.mjs';
import { formatSourceTime } from './composer-structured-model.mjs';

function chartProps(data) {
  if (data?.kind !== 'time_series' || !Array.isArray(data.rows) || data.rows.length < 2 || data.rows.length > 1000) return null;
  if (typeof data.title !== 'string' || typeof data.unit !== 'string') return null;
  if (!data.rows.every(row => Number.isFinite(row.at) && row.at > 0 && (Number.isFinite(row.value) || row.value === null))) return null;
  const series = [{ id: 'primary', label: data.series_names?.[0] || data.title, rows: data.rows.map(row => ({ time: row.at, value: row.value })) }];
  if (data.series_names) {
    if (!Array.isArray(data.series_names) || data.series_names.length !== 2 || !data.rows.every(row => Number.isFinite(row.after) || row.after === null)) return null;
    series.push({ id: 'secondary', label: data.series_names[1], rows: data.rows.map(row => ({ time: row.at, value: row.after })) });
  }
  return { title: data.title, unit: data.unit, series, area: series.length === 1 };
}

function ResultGraph({ data, chart }) {
  const container = useRef(null);
  const source = typeof data.source === 'string' ? data.source : '';
  let href;
  try { const url = new URL(data.source_url); if (['http:', 'https:'].includes(url.protocol)) href = url.href; } catch { /* Source links are optional. */ }
  return <article ref={container} className="research-result-visual" aria-label={data.title}>
    <div className="research-result-tools"><button type="button" aria-label={`Expand ${data.title}`} onClick={() => document.fullscreenElement === container.current ? document.exitFullscreen() : container.current?.requestFullscreen?.()}>Expand</button></div>
    {data.illustrative && <span className="research-result-sample">Illustrative example</span>}
    {data.summary && <p className="research-result-finding">{data.summary}</p>}
    <ResearchChart {...chart} />
    {data.partial && <p className="research-result-source" role="status">Receiving visual data…</p>}
    <footer className="research-result-source">{href ? <a href={href} target="_blank" rel="noopener noreferrer">{source}</a> : source}{data.observed_at ? ` · ${data.observed_at}` : ''}</footer>
    {(data.assumptions || data.metrics?.length) && <details className="research-result-details"><summary>Details</summary>
      {data.metrics?.length > 0 && <dl>{data.metrics.map((metric, index) => <div key={index}><dt>{metric.label}</dt><dd>{metric.value}{metric.detail ? ` · ${metric.detail}` : ''}</dd></div>)}</dl>}
      {data.assumptions && <p>{data.assumptions}</p>}
    </details>}
    {data.suggestions?.length > 0 && <div className="context-actions research-result-followups">{data.suggestions.map((suggestion, index) => <button key={index} type="button" onClick={() => window.dispatchEvent(new CustomEvent('research-followup', { detail: suggestion }))}>{suggestion}</button>)}</div>}
  </article>;
}

function ResultRecords({ record, payload }) {
  const source = typeof payload?.source === 'string' ? payload.source : '';
  const at = formatSourceTime(payload?.observed_at);
  return <div className="research-result-visual"><ComposerDataView visual={record} />
    {(source || at) && <footer className="research-result-source">{[source, at].filter(Boolean).join(' · ')}</footer>}
  </div>;
}

export function installResearchResultGraphs() {
  if (!customElements.get('research-result-graph')) {
    customElements.define('research-result-graph', class extends HTMLElement {
      connectedCallback() {
        if (this.root || !this.chartData) return;
        this.root = createRoot(this);
        this.root.render(this.chartData.record ? <ResultRecords record={this.chartData.record} payload={this.chartData.payload} /> : <ResultGraph data={this.chartData.data} chart={this.chartData.chart} />);
      }
      disconnectedCallback() { this.root?.unmount(); this.root = null; }
    });
  }
  globalThis.researchResultGraphs = Object.freeze({
    renderRecord({ payload, title = 'Research result' }) {
      const element = document.createElement('research-result-graph');
      element.chartData = { record: projectRecords(payload, { title }), payload };
      return element;
    },
    render(data) {
      const chart = chartProps(data);
      if (!chart) return null;
      const element = document.createElement('research-result-graph');
      element.chartData = { data, chart };
      return element;
    },
  });
}
