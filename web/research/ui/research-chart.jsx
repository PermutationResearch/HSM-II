import React, { useId, useLayoutEffect, useRef, useState } from 'react';

const durations = [['7D', 7], ['1M', 30], ['3M', 90]];
const day = 86400;
const date = time => new Date(time * 1000).toLocaleDateString('en', { month: 'short', day: 'numeric', timeZone: 'UTC' });
const stamp = time => new Date(time * 1000).toLocaleString('en', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', timeZone: 'UTC' });
const compact = value => new Intl.NumberFormat('en', { notation: value !== 0 && Math.abs(value) < .00001 ? 'scientific' : Math.abs(value) >= 10000 ? 'compact' : 'standard', maximumFractionDigits: Math.abs(value) < 0.01 ? 5 : 2 }).format(value);
const clean = series => series.map((item, index) => ({ ...item, id: item.id || String(index), color: item.color || ['var(--research-series1,var(--vt-accent,#829aef))', 'var(--research-series2,var(--vt-series2,#b88c48))', 'var(--vt-series3,#789c87)'][index % 3],
  rows: [...new Map((item.rows || []).filter(row => Number.isFinite(row.time) && row.time > 0).map(row => [row.time, { time: row.time, value: Number.isFinite(row.value) ? row.value : null }])).values()].sort((a, b) => a.time - b.time),
})).filter(item => item.rows.some(row => row.value !== null));

export function ResearchChart({ series = [], unit = '', title = 'History', formatValue, bounds, comparison = false, area = true }) {
  const host = useRef(null), id = useId();
  const [width, setWidth] = useState(550), [period, setPeriod] = useState('All'), [cursor, setCursor] = useState(null), [hidden, setHidden] = useState([]), [fullScale, setFullScale] = useState(false);
  useLayoutEffect(() => {
    const resize = () => setWidth(Math.max(220, host.current?.clientWidth || 550));
    resize(); const observer = new ResizeObserver(resize); observer.observe(host.current);
    return () => observer.disconnect();
  }, []);
  const source = clean(series), end = Math.max(...source.flatMap(item => item.rows.map(row => row.time)));
  const start = Math.min(...source.flatMap(item => item.rows.map(row => row.time)));
  const ranges = [...durations.filter(([, days]) => end - start > days * day).map(([label]) => label), 'All'];
  const span = durations.find(([label]) => label === period)?.[1];
  const from = span && ranges.includes(period) ? end - span * day : start;
  const commonStart = comparison ? Math.max(from, ...source.map(item => item.rows.find(row => row.value !== null)?.time || start)) : from;
  const commonEnd = comparison ? Math.min(...source.map(item => item.rows.findLast(row => row.value !== null)?.time || end)) : end;
  const visible = source.map(item => {
    const rows = item.rows.filter(row => row.time >= commonStart && row.time <= commonEnd);
    const baseline = rows.find(row => row.value !== null)?.value;
    return { ...item, rows: comparison ? rows.map(row => ({ ...row, value: row.value !== null && baseline > 0 ? (row.value / baseline - 1) * 100 : null })) : rows };
  }).filter(item => !hidden.includes(item.id));
  const rows = visible.flatMap(item => item.rows).filter(row => row.value !== null);
  const times = [...new Set(rows.map(row => row.time))].sort((a, b) => a - b);
  if (times.length < 2) return <section className="research-chart" ref={host}><p className="context-preview-note">Not enough recorded history to draw this period.</p>{period !== 'All' && <button type="button" onClick={() => setPeriod('All')}>Show all history</button>}</section>;
  const active = cursor === null ? times.length - 1 : Math.max(0, Math.min(cursor, times.length - 1)), at = times[active];
  const unitLabel = comparison ? '%' : unit;
  const precise = value => new Intl.NumberFormat('en', { notation: value !== 0 && Math.abs(value) < .00000001 ? 'scientific' : 'standard', maximumFractionDigits: comparison ? 2 : Math.abs(value) < .01 ? 8 : 4 }).format(value);
  const format = value => formatValue && !comparison ? formatValue(value) : `${precise(value)}${['%', '¢'].includes(unitLabel) ? unitLabel : unitLabel ? ` ${unitLabel}` : ''}`;
  const separateUnit = unitLabel.length > 6;
  const axisFormat = value => `${compact(value)}${separateUnit ? '' : ['%', '¢'].includes(unitLabel) ? unitLabel : unitLabel ? ` ${unitLabel}` : ''}`;
  const low = Math.min(...rows.map(row => row.value)), high = Math.max(...rows.map(row => row.value));
  const padding = (high - low || Math.abs(high) * 0.02 || 1) * .12;
  const min = bounds && fullScale ? bounds[0] : Math.max(bounds?.[0] ?? -Infinity, low - padding);
  const max = bounds && fullScale ? bounds[1] : Math.min(bounds?.[1] ?? Infinity, high + padding), delta = max - min || 1;
  const left = !separateUnit && unitLabel.length > 2 ? 82 : 62, right = width - 13, top = 18, bottom = 208, height = 244;
  const first = times[0], last = times.at(-1), timeSpan = last - first || 1;
  const x = time => left + (time - first) / timeSpan * (right - left), y = value => bottom - (value - min) / delta * (bottom - top);
  const ticks = [max, (max + min) / 2, min];
  function move(event) {
    const rect = event.currentTarget.getBoundingClientRect();
    const time = first + ((event.clientX - rect.left) / rect.width * width - left) / (right - left) * timeSpan;
    setCursor(times.reduce((best, value, index) => Math.abs(value - time) < Math.abs(times[best] - time) ? index : best, 0));
  }
  function key(event) {
    const next = event.key === 'ArrowLeft' ? active - 1 : event.key === 'ArrowRight' ? active + 1 : event.key === 'Home' ? 0 : event.key === 'End' ? times.length - 1 : null;
    if (next !== null) { event.preventDefault(); setCursor(Math.max(0, Math.min(times.length - 1, next))); }
  }
  function paths(item) {
    const runs = []; let run = [];
    for (const row of item.rows) { if (row.value === null) { if (run.length) runs.push(run); run = []; } else run.push(row); }
    if (run.length) runs.push(run);
    return runs.map((run, index) => {
      const line = run.map((row, i) => `${i ? 'L' : 'M'}${x(row.time)},${y(row.value)}`).join(' ');
      return <g key={index}>{area && visible.length === 1 && run.length > 1 && <path className="research-chart-area" d={`${line}L${x(run.at(-1).time)},${bottom}L${x(run[0].time)},${bottom}Z`} fill={item.color} opacity=".09" />}
        <path d={line} fill="none" stroke={item.color} strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
      </g>;
    });
  }
  return <section className="research-chart" ref={host} aria-label={title}>
    <header className="research-chart-header"><strong>{title}</strong><div className="research-chart-periods" aria-label="Chart controls">{bounds && unit === '¢' && <button type="button" aria-label="Full price scale" aria-pressed={fullScale} onClick={() => setFullScale(!fullScale)}>0–100¢</button>}{ranges.length > 1 && ranges.map(label => <button type="button" key={label} aria-pressed={period === label || (!ranges.includes(period) && label === 'All')} onClick={() => { setPeriod(label); setCursor(null); }}>{label}</button>)}</div></header>
    <div className="research-chart-readout" aria-live="polite"><time>{stamp(at)} UTC</time><div>{visible.map(item => {
      const point = item.rows.find(row => row.time === at);
      return <span key={item.id}><i style={{ background: item.color }} aria-hidden="true" />{visible.length > 1 && <span>{item.label}</span>}<strong>{point?.value !== null && point?.value !== undefined ? format(point.value) : 'No observation'}</strong></span>;
    })}</div></div>
    {separateUnit && <p className="research-chart-unit">{unitLabel}</p>}
    <div className="research-chart-plot" tabIndex="0" role="group" aria-label={`${title}. Use left and right arrows to inspect observations.`} onKeyDown={key} onBlur={() => setCursor(null)}>
      <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-labelledby={`${id}-title ${id}-desc`} onPointerMove={move} onPointerDown={move} onPointerLeave={() => setCursor(null)}>
        <title id={`${id}-title`}>{title}</title><desc id={`${id}-desc`}>{unitLabel || 'Value'} from {date(first)} to {date(last)}. {rows.length} recorded values.{comparison ? ' Each series starts at zero percent over the shared period.' : ''}</desc>
        {ticks.map((value, index) => <g key={index}><line x1={left} x2={right} y1={y(value)} y2={y(value)} className="research-chart-grid" /><text x={left - 9} y={y(value) + 4} textAnchor="end">{axisFormat(value)}</text></g>)}
        {min < 0 && max > 0 && <line x1={left} x2={right} y1={y(0)} y2={y(0)} className="research-chart-zero" />}
        {visible.map(item => <g key={item.id}>{paths(item)}</g>)}
        {cursor !== null && <line x1={x(at)} x2={x(at)} y1={top} y2={bottom} className="research-chart-cursor" />}
        {visible.map(item => { const point = item.rows.find(row => row.time === at); return point?.value !== null && point?.value !== undefined ? <circle key={item.id} cx={x(at)} cy={y(point.value)} r={cursor === null ? 3 : 4.5} fill={item.color} className="research-chart-dot" /> : null; })}
        <text x={left} y={height - 10}>{date(first)}</text><text x={right} y={height - 10} textAnchor="end">{date(last)}</text>
      </svg>
    </div>
    {source.length > 1 && <div className="research-chart-legend" aria-label="Chart series">{source.map(item => <button type="button" key={item.id} aria-pressed={!hidden.includes(item.id)} disabled={!hidden.includes(item.id) && visible.length === 1} onClick={() => setHidden(hidden.includes(item.id) ? hidden.filter(id => id !== item.id) : [...hidden, item.id])}><i style={{ background: item.color }} aria-hidden="true" />{item.label}</button>)}</div>}
    {comparison && <p className="research-chart-basis">Change from the first recorded price in the shared period.</p>}
  </section>;
}
