import React, { useEffect, useRef, useState } from 'react';
import { ReferenceVisual } from './reference-visual.jsx';
import { Button, Card, PreviewSkeleton, SourceNote } from './preview-primitives.jsx';

const label = name => name.replaceAll('_', ' ').replace(/([a-z])([A-Z])/g, '$1 $2');
function ArgumentField({ name, rule, value, required, onChange, onValidity }) {
  const complex = rule.type === 'object' || rule.type === 'array' || rule.properties || rule.oneOf || rule.anyOf;
  const [draft, setDraft] = useState(complex && value !== undefined ? JSON.stringify(value, null, 2) : '');
  const [error, setError] = useState('');
  const caption = <span>{label(name)}{required ? ' *' : ''}</span>;
  const update = next => { setError(''); onValidity(name, null); onChange(name, next === '' ? undefined : next); };
  if (rule.enum) return <label className="reference-field">{caption}<select value={value === undefined ? '' : JSON.stringify(value)} onChange={event => update(event.target.value ? JSON.parse(event.target.value) : undefined)}><option value="">Choose…</option>{rule.enum.map(option => <option value={JSON.stringify(option)} key={JSON.stringify(option)}>{String(option)}</option>)}</select></label>;
  if (rule.type === 'boolean') return <label className="reference-field reference-checkbox"><input type="checkbox" checked={value === true} onChange={event => update(event.target.checked)} />{caption}</label>;
  if (complex) return <label className="reference-field">{caption}<textarea rows="3" aria-invalid={Boolean(error)} value={draft} placeholder={rule.type === 'array' ? '[…]' : '{…}'} onChange={event => {
    const next = event.target.value; setDraft(next);
    try { update(next.trim() ? JSON.parse(next) : undefined); } catch { setError('Enter valid JSON'); onValidity(name, 'Enter valid JSON'); }
  }} />{error && <small role="status">{error}</small>}{rule.description && <small>{rule.description}</small>}</label>;
  return <label className="reference-field">{caption}<input type={['number', 'integer'].includes(rule.type) ? 'number' : 'text'} value={value ?? ''}
    min={rule.minimum} max={rule.maximum} step={rule.type === 'integer' ? 1 : 'any'} placeholder={rule.description || name}
    onChange={event => update(event.target.value === '' ? undefined : ['number', 'integer'].includes(rule.type) ? Number(event.target.value) : event.target.value)} />{rule.description && <small>{rule.description}</small>}</label>;
}

function ReferenceCard({ token, threadId, question, topics, onAction, onUpdate }) {
  const [card, setCard] = useState(null), [loading, setLoading] = useState(false), [error, setError] = useState('');
  const errors = useRef({}), request = useRef(null), metadataTimer = useRef(null), latest = useRef(onUpdate); latest.current = onUpdate;
  const reference = token.data.reference, args = token.data.arguments || {}, identity = `${reference.kind}:${reference.id}`, encodedArgs = JSON.stringify(args);
  async function read(execute = false) {
    if (execute) clearTimeout(metadataTimer.current);
    request.current?.abort(); const controller = new AbortController(); request.current = controller;
    setLoading(true); setError('');
    try {
      const response = await fetch(new URL('composer-preview', location.href), { method: 'POST', signal: controller.signal,
        headers: { 'content-type': 'application/json' }, body: JSON.stringify({ reference, arguments: args, execute, evidence_id: execute ? undefined : token.data.evidence_id, thread_id: threadId || undefined }) });
      const result = await response.json(); if (!response.ok) throw Error(result.error || 'Preview unavailable');
      if (controller.signal.aborted) return;
      setCard(result);
      if (result.evidence_id && result.evidence_id !== token.data.evidence_id) latest.current({ evidence_id: result.evidence_id });
    } catch (failure) { if (failure.name !== 'AbortError') setError(failure.message); }
    finally { if (!controller.signal.aborted) setLoading(false); }
  }
  useEffect(() => { setCard(null); metadataTimer.current = setTimeout(() => read(false), 180); return () => { clearTimeout(metadataTimer.current); request.current?.abort(); }; }, [identity, encodedArgs, threadId]);
  function setArgument(name, value) {
    const next = { ...args }; if (value === undefined) delete next[name]; else next[name] = value;
    latest.current({ arguments: next, evidence_id: undefined });
  }
  function validity(name, problem) { if (problem) errors.current[name] = problem; else delete errors.current[name]; latest.current({ invalid: Object.keys(errors.current).length > 0 }); }
  const item = token.data.item || {}, schema = card?.schema || item.schema || {};
  const hasOptions = Object.keys(schema.properties || {}).length > 0;
  const requiredFields = Object.entries(schema.properties || {}).filter(([name]) => schema.required?.includes(name));
  const optionalFields = Object.entries(schema.properties || {}).filter(([name]) => !schema.required?.includes(name));
  const hasHistory = card?.visual?.series?.length || card?.visual?.views?.some(view => view.series?.length);
  const title = card?.title && !/^[a-z][a-z0-9_]* evidence$/.test(card.title) ? card.title : item.label || token.label;
  const heading = reference.kind === 'tool' ? title.replace(/^(get|read) /i, '').replace(/^./, letter => letter.toUpperCase()) : title;
  const kind = { tool: 'Research action', source: 'Data source', market: 'Prediction market', evidence: 'Market context', document: 'Document', 'context-file': 'Saved context', watch: 'Saved watch' }[item.kind || reference.kind] || label(item.kind || reference.kind);
  return <Card className="context-card reference-card" aria-busy={loading}>
    <header className="reference-card-heading"><span className="reference-kind">{kind}</span><strong className="reference-entity-label">{heading}</strong></header>
    {!card?.snapshot && !loading && <p className="reference-description">{reference.kind === 'source' ? `Use ${item.label || title} as a source for your question.` : reference.kind === 'tool' && card?.read_only === false ? 'Prepared for your question. This action has not been executed.' : (item.description || card?.description || 'Included with your question.').split(/(?<=\.)\s/)[0].slice(0, 150)}</p>}
    {loading && !card?.snapshot && <PreviewSkeleton />}
    {reference.kind === 'source' && item.capabilities?.length > 0 && <div className="reference-capabilities" aria-label="Available research data">{item.capabilities.slice(0, 3).map(capability => <span key={capability.id}>{capability.label}</span>)}
      {item.capabilities.length > 3 && <details><summary>More · {item.capabilities.length - 3}</summary>{item.capabilities.slice(3).map(capability => <span key={capability.id}>{capability.label}</span>)}</details>}
    </div>}
    <ReferenceVisual card={card ? { ...card, title: heading } : card} question={question} topics={topics} onAction={onAction} />
    {hasOptions && requiredFields.length > 0 && <fieldset className="reference-arguments reference-required-arguments"><legend>Research parameters</legend>
      {requiredFields.map(([name, rule]) => <ArgumentField key={`${identity}:${name}`} name={name} rule={rule} value={args[name]} required onChange={setArgument} onValidity={validity} />)}
    </fieldset>}
    <div className="reference-controls">
    {(reference.kind === 'tool' && card?.read_only === true || card?.preview_action?.read_only === true) && <Button variant="outline" size="sm" className="reference-load" type="button" disabled={loading || token.data.invalid} onClick={() => read(true)}>{loading ? 'Loading…' : card?.preview_action ? hasHistory ? 'Refresh price history' : card.preview_action.label : card?.snapshot ? 'Refresh preview' : 'Load preview'}</Button>}
    {hasOptions && optionalFields.length > 0 && <details className="reference-options"><summary>Options</summary><fieldset className="reference-arguments"><legend className="context-sr">Additional research parameters</legend>
      {optionalFields.map(([name, rule]) => <ArgumentField key={`${identity}:${name}`} name={name} rule={rule} value={args[name]} required={false} onChange={setArgument} onValidity={validity} />)}
    </fieldset></details>}
    </div>
    {card?.status === 'unavailable' && <p className="reference-note">Preview unavailable. You can still ask Research about this.</p>}
    {card && <details className="reference-result"><summary>Reference details</summary>
      <p>{card.description}</p>
      <dl className="reference-facts">{(card.fields || []).map((field, index) => <div key={index}><dt>{label(field.label)}</dt><dd>{String(field.value ?? '—')}</dd></div>)}</dl>
      {card.missing?.length > 0 && <p>{card.missing.join(' ')}</p>}
      {card.evidence_id && <p>Evidence: {card.evidence_id}</p>}
    </details>}
    {!card?.snapshot && card?.read_only === false && <SourceNote>Runs only after you send your question.</SourceNote>}
    {error && <p className="context-error" role="status">{error} <Button variant="ghost" size="sm" type="button" onClick={() => read(false)}>Retry preview</Button></p>}
  </Card>;
}

export function ReferenceContextPanel({ tokens, threadId, attachment, selected, onSelect, onUpdate, question='', topics=[], onAction }) {
  const current = tokens.find(token => token.id === selected) || tokens.at(-1);
  if (!tokens.length && !attachment) return null;
  return <section className="composer-context reference-context" aria-label="Research references before sending">
    {tokens.length > 1 && <div className="context-tabs reference-tabs" role="tablist" aria-label="Selected research references" onKeyDown={event => {
      const buttons = [...event.currentTarget.querySelectorAll('[role=tab]')], index = buttons.indexOf(event.target);
      const next = event.key === 'ArrowRight' ? (index + 1) % buttons.length : event.key === 'ArrowLeft' ? (index - 1 + buttons.length) % buttons.length : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : null;
      if (next !== null && index >= 0) { event.preventDefault(); buttons[next].click(); buttons[next].focus(); }
    }}>
      {tokens.map(token => <button type="button" key={token.id} role="tab" aria-selected={current?.id === token.id} tabIndex={current?.id === token.id ? 0 : -1} onClick={() => onSelect(token.id)}>{token.data.item?.label || token.label}</button>)}
    </div>}
    {current && <ReferenceCard key={current.id} token={current} threadId={threadId} question={question} topics={topics} onAction={onAction} onUpdate={patch => onUpdate(current.id, patch)} />}
    {attachment && <Card className="context-card reference-attachment"><span className="reference-kind">Attached document</span><strong>{attachment.name}</strong><p>{attachment.note}</p></Card>}
    {tokens.length > 12 && <p className="context-error" role="status">Choose up to twelve references, or use Escape to keep additional names as plain text.</p>}
  </section>;
}
