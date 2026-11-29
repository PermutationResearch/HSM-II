// VisualCard with an SVG source view (2026-11-12). The renderer still draws the chart; this wrapper lets the person
// read and copy the same bars as a standalone SVG, the way an artifact card does. Bars update from ui_spec patches as
// before; the source is regenerated from the current rows, so it never drifts from what is on screen.
import React, { useState } from 'react';
import { ResearchVisual } from './research-visual.mjs';
import { displayUnit } from './shape-visual.mjs';

const h = React.createElement;
const escapeXml = value => String(value).replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&apos;' })[ch]);
const valueText = value => Number.isFinite(value) ? value.toLocaleString(undefined, { maximumSignificantDigits: 8 }) : '—';

/** The same bars as a standalone SVG: labels, grid ticks and values, no theme dependency beyond explicit colors. */
export function barSvg(data) {
  const rows = (data.rows || []).filter(row => Number.isFinite(row.value));
  const width = 960, rowHeight = 42, top = 24, bottom = 36;
  const labelWidth = Math.min(260, Math.max(120, ...rows.map(row => String(row.label).length * 7.2)));
  const valueWidth = 100, height = top + bottom + Math.max(1, rows.length) * rowHeight;
  const plot = Math.max(1, width - labelWidth - valueWidth);
  const min = Math.min(0, ...rows.map(row => row.value));
  const max = Math.max(0, ...rows.map(row => row.value));
  const span = max - min || 1;
  const x = value => labelWidth + (value - min) / span * plot;
  const zero = x(0), unit = displayUnit(data.unit), suffix = unit ? (unit === '%' ? '%' : ` ${unit}`) : '';
  const grid = Array.from({ length: 5 }, (_, i) => {
    const tick = min + span * i / 4;
    return `<line x1="${x(tick)}" x2="${x(tick)}" y1="${top}" y2="${height - bottom}" stroke="#3a3640"/>`
      + `<text x="${x(tick)}" y="${height - 14}" text-anchor="middle" fill="#8e8a94" font-size="11">${escapeXml(valueText(tick))}</text>`;
  }).join('') + `<line data-zero="true" x1="${zero}" x2="${zero}" y1="${top}" y2="${height - bottom}" stroke="#8e8a94"/>`;
  const bars = rows.map((row, index) => {
    const y = top + index * rowHeight + 8, end = x(row.value), left = Math.min(zero, end), barWidth = Math.abs(end - zero);
    return `<text x="${labelWidth - 12}" y="${y + rowHeight / 2}" text-anchor="end" fill="#c9c4d2" font-size="14">${escapeXml(row.label)}</text>`
      + `<rect x="${left}" y="${y}" width="${barWidth}" height="${rowHeight - 16}" rx="4" fill="${row.value < 0 ? '#f87171' : '#8b7cf6'}"/>`
      + `<text x="${width - valueWidth + 10}" y="${y + rowHeight / 2}" fill="#c9c4d2" font-size="14">${escapeXml(valueText(row.value) + suffix)}</text>`;
  }).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" role="img" aria-label="${escapeXml(data.title || 'Bar chart')}">${grid}${bars}</svg>`;
}

export function VisualCardWithTools({ props }) {
  const data = { ...props, unit: displayUnit(props?.unit) };
  const [sourceOpen, setSourceOpen] = useState(false);
  const [copyState, setCopyState] = useState('');
  const source = () => barSvg(data);
  const toolbar = data.kind === 'bar' ? h('div', { className: 'research-controls', style: { margin: '2px 0 6px' } },
    h('button', { type: 'button', 'aria-pressed': sourceOpen, onClick: () => setSourceOpen(value => !value) }, sourceOpen ? 'Hide source' : 'Source'),
    h('button', { type: 'button', onClick: async () => {
      try { await navigator.clipboard.writeText(source()); setCopyState('Copied'); setTimeout(() => setCopyState(''), 1200); }
      catch { setCopyState('Copy failed'); setTimeout(() => setCopyState(''), 1600); }
    } }, copyState || 'Copy'),
    sourceOpen ? h('pre', { style: { width: '100%', maxHeight: '280px', overflow: 'auto', margin: '6px 0 0', padding: '10px', border: '1px solid var(--vt-grid,#333035)', borderRadius: '6px', background: 'var(--vt-bg,#0b0b0c)', font: '11px/1.45 ui-monospace,SFMono-Regular,Menlo,monospace', whiteSpace: 'pre' } }, source()) : null,
  ) : null;
  // Only a bar card gains the toolbar; every other kind keeps the plain card, so its markup and caption are unchanged.
  if (!toolbar) return h(ResearchVisual, { props: data });
  return h('div', { className: 'catalog-visual-wrap' }, toolbar, h(ResearchVisual, { props: data }));
}
