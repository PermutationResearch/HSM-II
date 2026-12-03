import React, { useId } from 'react';
import { ArrowUpRight, Sparkles } from 'lucide-react';
import { Area, AreaChart, Bar, BarChart, CartesianGrid, Line, LineChart, XAxis, YAxis } from 'recharts';
import { Card, CardHeader, CardTitle, CardDescription, CardContent, CardFooter } from './components/ui/card';
import { Button } from './components/ui/button';
import { Tabs, TabsList, TabsTrigger, TabsContent } from './components/ui/tabs';
import { Dialog, DialogTrigger, DialogContent, DialogHeader, DialogTitle, DialogDescription } from './components/ui/dialog';
import { ChartContainer, ChartTooltip, ChartTooltipContent } from './components/ui/chart';
import AILoadingState from './components/kokonut/ai-loading';

export { Card, CardHeader, CardTitle, CardDescription, CardContent, CardFooter, Button, Tabs, TabsList, TabsTrigger, TabsContent };

const date = value => new Date(value * 1000).toLocaleDateString('en', { month: 'short', day: 'numeric', timeZone: 'UTC' });
const number = value => new Intl.NumberFormat('en', { maximumFractionDigits: Math.abs(value) < .01 ? 6 : 2, ...(Math.abs(value) >= 10000 ? { notation: 'compact' } : {}) }).format(value);

export function ExpandPreview({ title = 'Research context', triggerLabel = 'Explore data', children }) {
  return <Dialog><DialogTrigger asChild><Button variant="ghost" size="sm" className="preview-explore">{triggerLabel}<ArrowUpRight aria-hidden="true" size={13} /></Button></DialogTrigger>
    <DialogContent className="research-preview-surface preview-dialog" aria-describedby={undefined}>
      <DialogHeader><DialogTitle>{title}</DialogTitle><DialogDescription>Retained source data and evidence</DialogDescription></DialogHeader>
      <div className="preview-dialog-body">{children}</div>
    </DialogContent>
  </Dialog>;
}

export function SourceNote({ children }) { return children ? <p className="preview-source-note">{children}</p> : null; }
export function SuggestedAction({ children, onClick }) {
  return <Button type="button" variant="outline" size="sm" className="preview-suggestion" onClick={onClick}><Sparkles size={13} aria-hidden="true" />{children}</Button>;
}
export function PreviewSkeleton({ label = 'Reading selected context…' }) {
  return <div className="preview-loading" role="status"><AILoadingState steps={[{ id: 'context', label, status: 'running' }]} className="preview-kokonut-loading" /></div>;
}

export function CompactChart({ title = 'History', unit = '', series = [], color, kind = 'line', height = 136, comparison = false }) {
  const id = useId().replaceAll(':', '');
  let shown = series.slice(0, 3).map((item, index) => ({ ...item, key: `s${index}`, rows: (item.rows || []).filter(row => Number.isFinite(row.time) && row.time > 0).sort((a, b) => a.time - b.time) }));
  const starts = shown.map(item => item.rows.find(row => Number.isFinite(row.value))?.time).filter(Number.isFinite);
  const ends = shown.map(item => item.rows.findLast(row => Number.isFinite(row.value))?.time).filter(Number.isFinite);
  if (!shown.length || !starts.length || !ends.length) return null;
  const from = comparison ? Math.max(...starts) : Math.min(...starts), to = comparison ? Math.min(...ends) : Math.max(...ends);
  shown = shown.map(item => {
    const rows = item.rows.filter(row => row.time >= from && row.time <= to), first = rows.find(row => Number.isFinite(row.value))?.value;
    return { ...item, rows: comparison ? rows.map(row => ({ ...row, value: Number.isFinite(row.value) && first > 0 ? (row.value / first - 1) * 100 : null })) : rows };
  });
  const times = [...new Set(shown.flatMap(item => item.rows.map(row => row.time)))].sort((a, b) => a - b);
  if (times.length < 2) return <p className="context-preview-note">Not enough history for a chart.</p>;
  const rows = times.map(time => ({ time, ...Object.fromEntries(shown.map(item => [item.key, item.rows.find(row => row.time === time)?.value ?? null])) }));
  const suffix = comparison ? '%' : unit, config = Object.fromEntries(shown.map((item, index) => [item.key, { label: item.label || item.id || title, color: item.color || color || ['var(--vt-accent,#768e5c)', 'var(--vt-series2,#aa8764)', 'var(--vt-series3,#7588a0)'][index] }]));
  const formatter = value => `${new Intl.NumberFormat('en', { maximumFractionDigits: Math.abs(Number(value)) < .01 ? 8 : 4 }).format(Number(value))}${['%', '¢'].includes(suffix) ? suffix : suffix ? ` ${suffix}` : ''}`;
  const content = <>
    <CartesianGrid vertical={false} stroke="var(--context-border)" strokeDasharray="2 4" />
    <XAxis dataKey="time" type="number" domain={['dataMin', 'dataMax']} ticks={[times[0], times.at(-1)]} tickFormatter={date} tickLine={false} axisLine={false} minTickGap={24} tick={{ fontSize: 10, fill: 'var(--context-subtle)' }} />
    <YAxis width={45} domain={kind === 'bar' ? [min => Math.min(0, min), max => Math.max(0, max)] : ['auto', 'auto']} tickCount={3} tickFormatter={number} tickLine={false} axisLine={false} tick={{ fontSize: 10, fill: 'var(--context-subtle)' }} />
    <ChartTooltip content={<ChartTooltipContent labelFormatter={date} formatter={(value, name) => <span className="preview-tooltip-value">{config[name]?.label || name}<strong>{formatter(value)}</strong></span>} />} />
    {shown.map(item => kind === 'bar' ? <Bar key={item.key} dataKey={item.key} fill={`var(--color-${item.key})`} radius={[2, 2, 0, 0]} isAnimationActive={false} />
      : shown.length === 1 ? <Area key={item.key} type="linear" dataKey={item.key} stroke={`var(--color-${item.key})`} fill={`var(--color-${item.key})`} fillOpacity={.09} strokeWidth={1.8} connectNulls={false} isAnimationActive={false} />
        : <Line key={item.key} type="linear" dataKey={item.key} stroke={`var(--color-${item.key})`} strokeWidth={1.8} dot={false} connectNulls={false} isAnimationActive={false} />)}
  </>;
  const Plot = kind === 'bar' ? BarChart : shown.length === 1 ? AreaChart : LineChart;
  return <div className="preview-compact-chart" aria-label={title} role="figure"><div className="preview-chart-caption"><strong>{title}</strong><span>{suffix}</span></div>
    <ChartContainer id={`preview-${id}`} config={config} className="preview-chart-container" style={{ height, width: '100%', minHeight: height, aspectRatio: 'auto' }}>
      <Plot accessibilityLayer data={rows} margin={{ top: 8, right: 8, bottom: 0, left: 0 }}>{content}</Plot>
    </ChartContainer>
    {comparison && <span className="preview-chart-basis">Change over the shared period</span>}
  </div>;
}
