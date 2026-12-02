import React, { useEffect, useState } from 'react';
import { brandStyle, companyBrand, CompanyLogo } from './company-brand.jsx';
import { ResearchChart } from './research-chart.jsx';
import { Card, CardHeader, CardTitle, CardDescription, CardContent, Button,
  Tabs, TabsList, TabsTrigger, TabsContent, ExpandPreview, CompactChart,
  PreviewSkeleton, SourceNote, SuggestedAction } from './preview-primitives.jsx';

const cached = new Map();
const number = (value, compact = false) => Number.isFinite(value) ? new Intl.NumberFormat('en', {
  maximumFractionDigits: compact ? 2 : 4, ...(compact ? { notation: 'compact' } : {}),
}).format(value) : '—';
const change = value => Number.isFinite(value) ? `${value >= 0 ? '+' : ''}${value.toFixed(1)}%` : '—';
const date = value => {
  if (!value) return null;
  const time = typeof value === 'number' ? value * 1000 : Date.parse(value);
  return Number.isFinite(time) ? new Date(time).toLocaleDateString('en', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' }) : null;
};
const companyName = company => companyBrand(company.symbol).name || company.name || company.symbol;
const priceTime = value => Number.isFinite(value) ? new Date(value * 1000).toLocaleString('en', { timeZone: 'UTC', timeZoneName: 'short' }) : null;
const money = price => !price ? '—' : `${number(price.value)}${price.currency ? ` ${price.currency}` : ''}`;

function useContext(symbols) {
  const key = symbols.join(',');
  const [state, setState] = useState({ key: '', data: null, loading: false, error: false });
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    if (!key) return;
    const saved = cached.get(key);
    if (saved && Date.now() - saved.savedAt < 60_000) { setState({ key, data: saved.data, loading: false, error: false }); return; }
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      setState({ key, data: null, loading: true, error: false });
      try {
        const response = await fetch(new URL(`composer-context?symbols=${encodeURIComponent(key)}`, location.href), { signal: controller.signal });
        if (!response.ok) throw Error('Context unavailable');
        const data = await response.json();
        if (!Array.isArray(data.companies)) throw Error('Context unavailable');
        if (controller.signal.aborted) return;
        cached.set(key, { data, savedAt: Date.now() });
        setState({ key, data, loading: false, error: false });
      } catch (error) {
        if (error.name !== 'AbortError') setState({ key, data: null, loading: false, error: true });
      }
    }, 350);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [key, retry]);
  return { ...(state.key === key ? state : { data: null, loading: true, error: false }), retry: () => { cached.delete(key); setRetry(value => value + 1); } };
}


const metrics = [['revenue', 'Revenue est.'], ['ebitda', 'EBITDA est.'], ['eps', 'EPS est.']];
const validPrice = company => Number.isFinite(company.price?.value);
const chartRows = chart => (chart?.rows || []).filter(row => Number.isFinite(row.value) && Number.isFinite(row.time) && row.time > 0);
const businessHistory = chart => /\b(revenue|earnings|ebitda|margin|income|subscribers|users)\b/i.test(chart?.title || '');
const hasEvent = company => Boolean(company.latest_event?.title || company.latest_event?.summary);
const hasReport = company => Boolean(company.upcoming_event?.title || date(company.upcoming_event?.date)
  || metrics.some(([key]) => Number.isFinite(company.upcoming_event?.estimates?.[key]?.value)));

function questionIntent(question, topics) {
  const text = `${question || ''} ${topics.join(' ')}`;
  const subject = /\b(pricing|guidance|margins?|earnings|revenue|profitability|outlook|costs?)\b/i.test(text);
  return { subject, performance: !subject && /\b(price|prices|performance|returns?|rall(?:y|ied)|selloff|stock|shares?|chart|trading)\b/i.test(text) };
}

function Highlighted({ children, topics }) {
  const text = String(children || '');
  const matches = globalThis.researchTokenComposer?.tokenize(text).filter(token => token.kind === 'topic' && topics.includes(token.id)) || [];
  const parts = []; let offset = 0;
  for (const token of matches) { parts.push(text.slice(offset, token.start), <mark className="context-topic" key={token.start}>{token.text}</mark>); offset = token.end; }
  return <>{parts}{text.slice(offset)}</>;
}

function CompanyIdentity({ company }) {
  const title = companyName(company), price = validPrice(company) ? company.price : null;
  return <div className="context-company-heading" style={brandStyle(company.symbol)}>
    <CompanyLogo symbol={company.symbol} name={title} /><strong>{title}</strong><span>{company.symbol}</span>
    {price && <span className="context-identity-price" title={[price.label, price.source, priceTime(price.at), price.change_label].filter(Boolean).join(' · ')}>
      {money(price)}{Number.isFinite(price.change_pct) && <em className={price.change_pct >= 0 ? 'context-up' : 'context-down'}> {change(price.change_pct)}</em>}
    </span>}
  </div>;
}

function Metric({ label, metric }) {
  return <div className="context-metric"><span>{label}</span><span>{number(metric.value, true)}
    {Number.isFinite(metric.change_pct) && <em className={metric.change_pct >= 0 ? 'context-up' : 'context-down'}>{change(metric.change_pct)}</em>}
  </span></div>;
}

function EventCard({ event, topics }) {
  return <Card className="context-card context-event"><CardHeader>
    <CardDescription>Latest event</CardDescription>{event.title && <CardTitle>{event.title}</CardTitle>}
    {date(event.date) && <CardDescription>{date(event.date)}</CardDescription>}
  </CardHeader>{event.summary && <CardContent><p className="context-excerpt"><Highlighted topics={topics}>{event.summary}</Highlighted></p></CardContent>}</Card>;
}

function ReportCard({ event }) {
  const estimates = metrics.filter(([key]) => Number.isFinite(event.estimates?.[key]?.value));
  return <Card className="context-card context-report"><CardHeader><CardDescription>Upcoming event</CardDescription>
    {event.title && <CardTitle>{event.title}</CardTitle>}
    {(date(event.date) || Number.isFinite(event.analysts)) && <CardDescription>{[date(event.date), Number.isFinite(event.analysts) ? `${event.analysts} analysts` : null].filter(Boolean).join(' · ')}</CardDescription>}
  </CardHeader>{estimates.length > 0 && <CardContent><div className="context-metrics">{estimates.map(([key, label]) => <Metric key={key} label={label} metric={event.estimates[key]} />)}</div></CardContent>}</Card>;
}

function SlideCard({ slide }) {
  // Slides must come from the context provider; no generated report thumbnails.
  const image = slide?.image_url || slide?.image?.url;
  if (!image) return null;
  return <Card className="context-card context-slide"><CardContent><img src={image} alt={slide.alt || slide.title || 'Company presentation slide'} loading="lazy" /></CardContent>
    <CardHeader><CardTitle>{slide.title || 'Presentation slide'}</CardTitle>{(slide.caption || date(slide.date)) && <CardDescription>{slide.caption || date(slide.date)}</CardDescription>}</CardHeader>
  </Card>;
}

function PriceDetails({ companies, comparison = false }) {
  const available = companies.filter(company => chartRows(company.chart).length >= 2 && (!comparison || !businessHistory(company.chart)));
  if (!available.length) return null;
  const unit = !comparison && available[0].chart.unit || '';
  const business = !comparison && businessHistory(available[0].chart), label = business ? available[0].chart.title : 'Price history';
  const series = available.map(company => ({ id: company.symbol, label: company.symbol, color: companyBrand(company.symbol).color, rows: chartRows(company.chart) }));
  return <ExpandPreview title={comparison ? 'Compare price history' : `${companyName(available[0])} · ${label}`} triggerLabel={business ? 'Explore company data' : 'Explore price history'}>
    <ResearchChart title={comparison ? 'Performance over shared period' : label} unit={unit} series={series} comparison={comparison} area={!comparison} />
    <div className="context-table-scroll"><table aria-label={business ? 'Company data observations' : 'Price history observations'}><thead><tr><th scope="col">Date</th><th scope="col">Instrument</th><th scope="col">{business ? 'Value' : 'Price'}</th></tr></thead>
      <tbody>{available.flatMap(company => chartRows(company.chart).map(row => <tr key={`${company.symbol}-${row.time}`}><th scope="row">{new Date(row.time * 1000).toISOString().replace('T', ' ').replace('.000Z', ' UTC')}</th><td>{company.symbol}</td><td>{number(row.value)} {company.chart.unit || ''}</td></tr>))}</tbody>
    </table></div>
    <SourceNote>{available.map(company => [company.symbol, company.chart.source, company.chart.evidence_id].filter(Boolean).join(' · ')).join(' / ')}</SourceNote>
  </ExpandPreview>;
}

function FollowUps({ suggestions, onAction }) {
  return <div className="context-actions" aria-label="Suggested follow-ups">{suggestions.slice(0, 2).map(suggestion =>
    <SuggestedAction key={suggestion.label} onClick={() => onAction(suggestion.question)}>{suggestion.label}</SuggestedAction>)}</div>;
}

function PreviewNote({ error, children }) {
  return <p className="context-preview-note" role="status">{children || (error ? 'Preview unavailable. You can still ask Research.' : 'No preview yet. Ask Research to look it up.')}</p>;
}

function CompanyContext({ company, topics, question, loading, error, onAction }) {
  const intent = questionIntent(question, topics), title = companyName(company);
  const event = company.latest_event, upcoming = company.upcoming_event, rows = chartRows(company.chart);
  const subjects = `${question || ''} ${topics.join(' ')}`.match(/\b(pricing|guidance|margins?|earnings|revenue|profitability|outlook|costs?)\b/gi) || [];
  const eventRelevant = !intent.subject || subjects.some(subject => new RegExp(subject.replace(/s$/, ''), 'i').test(`${event?.title || ''} ${event?.summary || ''}`));
  const eventCard = hasEvent(company) && !intent.performance && eventRelevant ? <EventCard event={event} topics={topics} /> : null;
  const report = hasReport(company) && !intent.performance ? <ReportCard event={upcoming} /> : null;
  const slide = !intent.performance && (company.slide?.image_url || company.slide?.image?.url) ? <SlideCard slide={company.slide} /> : null;
  const businessChart = !intent.performance && rows.length >= 2 && businessHistory(company.chart);
  const compact = (intent.performance || businessChart) && rows.length >= 2;
  const compactCard = compact && <Card className="context-card context-visual" style={brandStyle(company.symbol)}><CardContent><CompactChart title={businessChart ? company.chart.title : 'Price history'} unit={company.chart.unit || ''} color={companyBrand(company.symbol).color} kind={businessChart && company.chart.kind === 'bar' ? 'bar' : 'line'} series={[{ id: company.symbol, label: company.symbol, rows }]} height={136} /></CardContent></Card>;
  const subjectNames = topics.length ? topics : [...new Set(subjects.map(subject => subject.toLowerCase()))];
  let suggestions;
  if (intent.subject) suggestions = [{ label: topics.length ? `${topics[0][0].toUpperCase() + topics[0].slice(1)} mentions` : 'Find company commentary', question: `What has ${title} said about ${subjectNames.join(' and ')}? Find current primary sources and cite them.` },
    ...(report ? [{ label: 'Report vs. consensus', question: `Compare ${title}'s latest report with analyst consensus. Cite sources and identify missing figures.` }] : [])];
  else if (intent.performance) suggestions = [{ label: 'Explain the move', question: `What is driving ${title}'s price performance over this period? Cite current primary sources.` }];
  else suggestions = eventCard ? [{ label: /call/i.test(event.title || '') ? 'Summarize the latest call' : 'Summarize the latest event', question: `Summarize ${event.title || 'the latest company event'} for ${title}, citing primary sources.` }]
    : [{ label: `Research ${title}`, question: `How is ${title} doing? Find the latest company announcements, earnings and outlook. Cite primary sources.` }];
  return <>
    <CompanyIdentity company={company} />
    {loading ? <PreviewSkeleton /> : <>
      {eventCard}
      {intent.performance && compactCard}
      {report && (slide || businessChart) ? <div className="context-card-grid">{report}{slide || compactCard}</div> : <>{report}{slide || (businessChart && compactCard)}</>}
      {intent.subject && !eventCard && report && <PreviewNote>No matching company commentary is available in this preview.</PreviewNote>}
      {!eventCard && !report && !slide && !compact && <PreviewNote error={error}>{!error && validPrice(company) ? intent.performance ? 'Price history is not available in this preview.' : 'Company events and estimates are not available in this preview.' : null}</PreviewNote>}
      <FollowUps suggestions={suggestions} onAction={onAction} />
      <PriceDetails companies={[company]} />
    </>}
  </>;
}

function ConsensusTable({ companies }) {
  const rows = metrics.filter(([key]) => companies.some(company => Number.isFinite(company.upcoming_event?.estimates?.[key]?.value)));
  if (companies.some(company => date(company.upcoming_event?.date))) rows.push(['reports', 'Reports']);
  return <div className="context-table-scroll"><table aria-label="Next report consensus"><thead><tr><th scope="col"><span className="context-sr">Metric</span></th>{companies.map(company => <th key={company.symbol} scope="col"><span><CompanyLogo symbol={company.symbol} /><strong>{companyName(company)}</strong></span></th>)}</tr></thead>
    <tbody>{rows.map(([key, label]) => <tr key={key}><th scope="row">{label}</th>{companies.map(company => {
      const metric = company.upcoming_event?.estimates?.[key];
      return <td key={company.symbol}>{key === 'reports' ? date(company.upcoming_event?.date) || '—' : <>{number(metric?.value, true)}{Number.isFinite(metric?.change_pct) && <em className={metric.change_pct >= 0 ? 'context-up' : 'context-down'}> {change(metric.change_pct)}</em>}</>}</td>;
    })}</tr>)}</tbody>
  </table></div>;
}

function Comparison({ companies, topics, question, loading, error, onAction }) {
  const intent = questionIntent(question, topics), title = companies.map(companyName).join(' vs ');
  const consensus = companies.some(company => metrics.some(([key]) => Number.isFinite(company.upcoming_event?.estimates?.[key]?.value)) || date(company.upcoming_event?.date));
  const histories = companies.filter(company => chartRows(company.chart).length >= 2 && !businessHistory(company.chart)).map(company => ({ id: company.symbol, label: company.symbol, rows: chartRows(company.chart) }));
  const prices = !intent.subject && companies.some(validPrice) ? <Card className="context-card context-comparison"><CardHeader><CardDescription>Compare · latest prices</CardDescription></CardHeader><CardContent>
    <div className="context-table-scroll"><table aria-label="Latest price comparison"><thead><tr><th scope="col"><span className="context-sr">Metric</span></th>{companies.map(company => <th scope="col" key={company.symbol}><span><CompanyLogo symbol={company.symbol} /><strong>{companyName(company)}</strong></span></th>)}</tr></thead><tbody>
      <tr><th scope="row">Latest price</th>{companies.map(company => <td key={company.symbol}>{validPrice(company) ? money(company.price) : '—'}</td>)}</tr>
      {companies.some(company => Number.isFinite(company.price?.change_pct)) && <tr><th scope="row">Price change</th>{companies.map(company => <td key={company.symbol}>{Number.isFinite(company.price?.change_pct) ? <span className={company.price.change_pct >= 0 ? 'context-up' : 'context-down'} title={company.price.change_label}>{change(company.price.change_pct)}</span> : '—'}</td>)}</tr>}
    </tbody></table></div></CardContent></Card> : null;
  return <>{loading ? <PreviewSkeleton /> : <>
    {intent.performance ? histories.length > 1 ? <Card className="context-card context-visual context-performance"><CardContent><CompactChart title="Change over shared period" unit="%" series={histories} comparison height={160} /></CardContent></Card> : <PreviewNote error={error}>{!error ? 'Comparable price history is not available in this preview.' : null}</PreviewNote>
      : consensus ? <Card className="context-card context-comparison"><CardHeader><CardDescription>Compare · next report consensus</CardDescription></CardHeader><CardContent><ConsensusTable companies={companies} /></CardContent></Card>
        : prices || <PreviewNote error={error}>{!error && intent.subject ? 'Comparable company estimates are not available in this preview.' : null}</PreviewNote>}
    <FollowUps suggestions={[{ label: `Compare ${title}`, question: `Compare ${title}${intent.subject ? ` on ${topics.length ? topics.join(' and ') : 'company outlook and margins'}` : intent.performance ? ' over this period' : ''}. Cite primary sources and distinguish unavailable figures.` }]} onAction={onAction} />
    <PriceDetails companies={companies} comparison />
  </>}</>;
}

function contextSource(companies) {
  const sources = [...new Set(companies.flatMap(company => [company.price?.source, company.latest_event?.source, company.upcoming_event?.source, company.chart?.source, company.slide?.source]).filter(Boolean))];
  const times = companies.filter(validPrice).map(company => company.price.at).filter(value => Number.isFinite(value) && value > 0);
  return { text: [sources.length > 1 ? `${sources.length} sources` : sources[0]?.replace(/\s*\([^)]*\)\s*/g, '').trim(), times.length ? date(Math.min(...times)) : null].filter(Boolean).join(' · '), detail: sources.join(' · ') };
}

export function ComposerContextPanel({ entities, topics = [], question, onAction, selectedSymbol, onSelect }) {
  const shown = entities.slice(0, 4), symbols = shown.map(entity => entity.id);
  const state = useContext(symbols), [picked, setPicked] = useState(null), key = symbols.join(',');
  useEffect(() => { setPicked(null); }, [key]);
  const companies = shown.map(entity => ({ symbol: entity.id, name: entity.label, ...state.data?.companies.find(company => company.symbol === entity.id) }));
  const wantsCompare = companies.length > 1 && /\b(vs\.?|versus|compare|comparison)\b/i.test(question);
  const chosen = selectedSymbol || picked;
  const active = (chosen === 'compare' && companies.length > 1) || companies.some(company => company.symbol === chosen) ? chosen : wantsCompare ? 'compare' : companies.at(-1)?.symbol;
  if (!entities.length) return null;
  const current = companies.find(company => company.symbol === active) || companies[0];
  const source = contextSource(active === 'compare' ? companies : [current]);
  const content = company => <CompanyContext company={company} topics={topics} question={question} loading={state.loading} error={state.error} onAction={onAction} />;
  return <section className="composer-context" aria-label="Context before sending" aria-busy={state.loading}>
    {companies.length > 1 ? <Tabs value={active} onValueChange={symbol => { setPicked(symbol); onSelect?.(null); }} className="context-company-tabs">
      <TabsList className="context-tabs" aria-label="Company context">{companies.map(company => <TabsTrigger key={company.symbol} value={company.symbol}><CompanyLogo symbol={company.symbol} />{shown.find(entity => entity.id === company.symbol).label}</TabsTrigger>)}<TabsTrigger value="compare">Compare</TabsTrigger></TabsList>
      {companies.map(company => <TabsContent key={company.symbol} value={company.symbol}>{content(company)}</TabsContent>)}
      <TabsContent value="compare"><Comparison companies={companies} topics={topics} question={question} loading={state.loading} error={state.error} onAction={onAction} /></TabsContent>
    </Tabs> : content(current)}
    {entities.length > 4 && <p className="context-provenance">Showing context for the first four instruments.</p>}
    <div className="context-footer"><SourceNote><span title={source.detail}>{source.text}</span></SourceNote><Button variant="ghost" size="sm" onClick={state.retry} disabled={state.loading}>{state.error ? 'Retry' : 'Refresh'}</Button></div>
  </section>;
}
