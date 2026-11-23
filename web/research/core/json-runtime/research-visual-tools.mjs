// VisualCard with an SVG source view (2026-11-12). The renderer still draws the chart; this wrapper lets the person
// read and copy the same bars as a standalone SVG, the way an artifact card does. Bars update from ui_spec patches as
// before; the source is regenerated from the current rows, so it never drifts from what is on screen.
import React, { useEffect, useRef, useState } from 'react';
import { ResearchVisual } from './research-visual.mjs';
import { displayUnit } from './shape-visual.mjs';
import { snapshotSvg, downloadFigure } from './figure-export.mjs';

const h = React.createElement;
const escapeXml = value => String(value).replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&apos;' })[ch]);
const valueText = value => Number.isFinite(value) ? value.toLocaleString(undefined, { maximumSignificantDigits: 8 }) : '—';

/** The same bars as a standalone SVG: labels, grid ticks and values, no theme dependency beyond explicit colors. */
export function barSvg(data, palette = {}) {
  const rows = (data.rows || []).filter(row => Number.isFinite(row.value));
  const fg = escapeXml(palette.fg || '#c9c4d2'), muted = escapeXml(palette.muted || '#8e8a94');
  const accent = escapeXml(palette.accent || '#8b7cf6'), down = escapeXml(palette.down || '#f87171'), gridColor = escapeXml(palette.grid || '#3a3640');
  const metadata = `<title>${escapeXml(data.title || 'Bar chart')}</title><desc>${escapeXml([data.source,data.observed_at ? `Observed ${data.observed_at}` : '',data.assumptions].filter(Boolean).join(' · '))}</desc>`;
  const background = (w,h) => palette.bg ? `<path d="M0 0H${w}V${h}H0Z" fill="${escapeXml(palette.bg)}"/>` : '';
  if (data.orientation === 'vertical') {
    const width = 960, height = 340, min = Math.min(0,...rows.map(row=>row.value)), max = Math.max(0,...rows.map(row=>row.value)), span = max-min || 1;
    const y = value=>260-(value-min)/span*200, step = 860/Math.max(1,rows.length), barWidth = Math.min(56,step*.65), unit=displayUnit(data.unit);
    const marks = rows.map((row,i)=>{const x=60+step*(i+.5),top=Math.min(y(0),y(row.value));return `<rect x="${x-barWidth/2}" y="${top}" width="${barWidth}" height="${Math.abs(y(row.value)-y(0))}" rx="3" fill="${row.value<0?down:accent}"/><text x="${x}" y="${row.value<0?y(row.value)+18:y(row.value)-9}" text-anchor="middle" fill="${fg}" font-size="13">${escapeXml(valueText(row.value)+(unit==='%'?'%':unit?' '+unit:''))}</text><text x="${x}" y="292" text-anchor="middle" fill="${muted}" font-size="12">${escapeXml(row.label)}</text>`;}).join('');
    const ticks = Array.from({length:5},(_,i)=>{const value=min+span*i/4;return `<line x1="50" x2="930" y1="${y(value)}" y2="${y(value)}" stroke="${gridColor}"/><text x="43" y="${y(value)+4}" text-anchor="end" fill="${muted}" font-size="11">${escapeXml(valueText(value))}</text>`;}).join('');
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" role="img" aria-label="${escapeXml(data.title || 'Bar chart')}" font-family="system-ui,sans-serif">${metadata}${background(width,height)}<text x="16" y="26" fill="${fg}" font-size="14" font-weight="600">${escapeXml(data.title || 'Bar chart')}</text>${ticks}<line data-zero="true" x1="50" x2="930" y1="${y(0)}" y2="${y(0)}" stroke="${muted}"/>${marks}<text x="16" y="325" fill="${muted}" font-size="11">${escapeXml(data.source || '')}</text></svg>`;
  }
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
    return `<line x1="${x(tick)}" x2="${x(tick)}" y1="${top}" y2="${height - bottom}" stroke="${gridColor}"/>`
      + `<text x="${x(tick)}" y="${height - 14}" text-anchor="middle" fill="${muted}" font-size="11">${escapeXml(valueText(tick))}</text>`;
  }).join('') + `<line data-zero="true" x1="${zero}" x2="${zero}" y1="${top}" y2="${height - bottom}" stroke="${muted}"/>`;
  const bars = rows.map((row, index) => {
    const y = top + index * rowHeight + 8, end = x(row.value), left = Math.min(zero, end), barWidth = Math.abs(end - zero);
    return `<text x="${labelWidth - 12}" y="${y + rowHeight / 2}" text-anchor="end" fill="${fg}" font-size="14">${escapeXml(row.label)}</text>`
      + `<rect x="${left}" y="${y}" width="${barWidth}" height="${rowHeight - 16}" rx="4" fill="${row.value < 0 ? down : accent}"/>`
      + `<text x="${width - valueWidth + 10}" y="${y + rowHeight / 2}" fill="${fg}" font-size="14">${escapeXml(valueText(row.value) + suffix)}</text>`;
  }).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" role="img" aria-label="${escapeXml(data.title || 'Bar chart')}" font-family="system-ui,sans-serif">${metadata}${background(width,height)}${grid}${bars}</svg>`;
}

const ICONS = {
  source:'m8 7-5 5 5 5m8-10 5 5-5 5m-3-14-2 18',
  copy:'M8 8h12v12H8zM16 8V4H4v12h4',
  download:'M12 3v12m-4-4 4 4 4-4M4 17v4h16v-4',
};
const icon = name => h('svg', {viewBox:'0 0 24 24', width:14, height:14, fill:'none', stroke:'currentColor', strokeWidth:1.6, strokeLinecap:'round', strokeLinejoin:'round', 'aria-hidden':true}, h('path',{d:ICONS[name]}));
const SVG_KINDS = new Set(['bar','time_series','area','candlestick','scatter','waterfall','stacked_area','donut','radar','waffle','sankey','scatter_3d','surface_3d']);

export function VisualCardWithTools({ props }) {
  const data = { ...props, unit: displayUnit(props?.unit) };
  const container = useRef(null), timer = useRef(null);
  const [sourceOpen, setSourceOpen] = useState(false), [format, setFormat] = useState('svg');
  const [sourceText, setSourceText] = useState(''), [status, setStatus] = useState('');
  const hasSvg = SVG_KINDS.has(data.kind), activeFormat = hasSvg ? format : 'json';
  const source = (kind = activeFormat) => {
    if (kind === 'json') return JSON.stringify(data, null, 2);
    const node = container.current?.querySelector('.catalog-chart-stage svg');
    if (node) return snapshotSvg(node, data);
    if (data.kind === 'bar') {
      const style = getComputedStyle(container.current.querySelector('.catalog-visual'));
      const token = (name, fallback) => style.getPropertyValue(`--vt-${name}`).trim() || style.getPropertyValue(`--visual-${fallback}`).trim();
      return barSvg(data, {fg:token('fg','fg'), muted:token('muted','muted'), bg:token('bg','bg'), grid:token('grid','border'), accent:token('accent','accent'), down:token('down','negative')});
    }
    return null;
  };
  useEffect(() => {
    if (sourceOpen && activeFormat === 'svg') setSourceText(source() || 'The chart is still being drawn. Data is available in the Data tab.');
  }, [props, sourceOpen, activeFormat]);
  useEffect(() => () => clearTimeout(timer.current), []);
  const report = message => { clearTimeout(timer.current); setStatus(message); timer.current = setTimeout(() => setStatus(''), 2400); };
  const toolbar = h(React.Fragment, null,
    h('button', {type:'button', className:'figure-action', 'aria-label':'Source', 'aria-pressed':sourceOpen, title:'Inspect SVG or retained data', onClick:() => {if (!sourceOpen && activeFormat === 'svg') setSourceText(source() || 'The chart is still being drawn.'); setSourceOpen(value => !value);}}, icon('source'), h('span',null,'Source')),
    h('button', {type:'button', className:'figure-action', 'aria-label':'Copy', title:activeFormat === 'svg' ? 'Copy SVG' : 'Copy data', onClick:async () => {
      const text = source(); if (!text) return report('Chart not ready; open Data to copy the rows.');
      try { await navigator.clipboard.writeText(text); report(activeFormat === 'svg' ? 'SVG copied' : 'Data copied'); }
      catch { report('Copy unavailable. Open Source to select the text, or download it.'); }
    }}, icon('copy'), h('span',null,'Copy')),
    h('button', {type:'button', className:'figure-action figure-download', 'aria-label':activeFormat === 'svg' ? 'Download SVG' : 'Download data', title:activeFormat === 'svg' ? 'Download SVG' : 'Download data', onClick:() => {
      const text = source(); if (!text) return report('Chart not ready; Data is available.');
      downloadFigure(text, data.title, activeFormat); report(activeFormat === 'svg' ? 'SVG downloaded' : 'Data downloaded');
    }}, icon('download')),
  );
  const sourceView = sourceOpen ? h('section', {className:'figure-source', 'aria-label':'Figure source'},
    h('div', {className:'figure-source-head'}, h('div', {className:'segmented', role:'group', 'aria-label':'Source format'},
      hasSvg ? h('button', {type:'button', className:'segment', 'aria-pressed':activeFormat === 'svg', onClick:() => {setSourceText(source('svg') || 'The chart is still being drawn.'); setFormat('svg');}}, 'SVG') : null,
      h('button', {type:'button', className:'segment', 'aria-pressed':activeFormat === 'json', onClick:() => setFormat('json')}, 'Data')),
      h('span', {className:'figure-source-note'}, activeFormat === 'json' ? 'All retained rows · no new fetch' : 'Current chart · theme included')),
    h('pre', {tabIndex:0, 'aria-label':activeFormat === 'svg' ? 'SVG source' : 'Retained data'}, activeFormat === 'json' ? JSON.stringify(data, null, 2) : sourceText),
  ) : null;
  return h('div', {ref:container, className:'catalog-visual-wrap'}, h(ResearchVisual, {props:data, toolbar, sourceView, status}));
}
