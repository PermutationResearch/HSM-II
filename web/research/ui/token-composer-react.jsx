import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { createPortal, flushSync } from 'react-dom';
import { createTokenInputController, TokenInput, TokenInputEditor, TokenInputToken } from '@ui-sdk/react/token-input';
import { createTriggerMenuController, TriggerMenu, TriggerMenuContent, TriggerMenuEmpty, TriggerMenuItem, TriggerMenuList } from '@ui-sdk/react/trigger-menu';
import './token-composer.js';
import { CompanyLogo, brandStyle } from './company-brand.jsx';
import { ComposerContextPanel } from './composer-context-panel.jsx';
import { ReferenceContextPanel } from './reference-context-panel.jsx';
import { installResearchResultGraphs } from './research-result-bridge.jsx';

const model = globalThis.researchTokenComposer;
const assets = new Map(model.assets.map(([id, label]) => [id, { id, label }]));
const plain = value => value.map(segment => typeof segment === 'string' ? segment : segment.label).join('');
const size = value => value.reduce((length, segment) => length + (typeof segment === 'string' ? segment.length : 1), 0);
const selectedTokens = value => [...new Map(value.filter(token => typeof token !== 'string' && token.data?.reference)
  .map(token => [JSON.stringify([token.data.reference, token.data.arguments || {}]), token])).values()];

function Composer({ bridge, panelHost }) {
  const [prompt] = useState(createTokenInputController), [menu] = useState(createTriggerMenuController);
  const [value, setValue] = useState([]), [commands, setCommands] = useState([]), [catalogState, setCatalogState] = useState('loading');
  const [catalogRetry, setCatalogRetry] = useState(0), [picked, setPicked] = useState(null), [announcement, setAnnouncement] = useState('');
  const [threadId, setThreadId] = useState(null), [attachment, setAttachment] = useState(null), [selectedReference, setSelectedReference] = useState(null);
  const [lookupStatus, setLookupStatus] = useState(''), [lookupRetry, setLookupRetry] = useState(0);
  const found = useRef(new Map());
  const current = useRef([]), dismissed = useRef(new Set()), timer = useRef(), last = useRef(null), composing = useRef(false), serial = useRef(0);
  const text = plain(value), topics = [...new Set(model.tokenize(text).filter(token => token.kind === 'topic').map(token => token.id))];
  const entities = [...new Set(value.filter(segment => typeof segment !== 'string' && segment.type === 'asset').map(token => token.value))].map(id => assets.get(id)).filter(Boolean);
  const referenceTokens = selectedTokens(value);
  const hasGeneralReferences = referenceTokens.some(token => token.type !== 'asset' || !/^[A-Z][A-Z0-9.-]{0,14}$/.test(token.value));

  useEffect(() => {
    const controller = new AbortController();
    setCatalogState('loading');
    fetch(new URL('composer-catalog', location.href), { signal: controller.signal }).then(async response => {
      if (!response.ok) throw Error('Commands unavailable');
      const data = await response.json();
      if (!Array.isArray(data.playbooks)) throw Error('Commands unavailable');
      model.configureCatalog(data);
      setCommands(model.commandsFrom(data.playbooks, data.items)); setCatalogState('ready');
    }).catch(error => { if (error.name !== 'AbortError') setCatalogState('error'); });
    return () => controller.abort();
  }, [catalogRetry]);
  useEffect(() => {
    if (catalogRetry && catalogState === 'ready' && /(?:^|\s)\/\S*$/.test(plain(current.current))) {
      prompt.focus(); menu.setOpen(true);
    }
  }, [catalogRetry, catalogState]);

  function scheduleDetection(delay = 250) {
    clearTimeout(timer.current);
    timer.current = setTimeout(detect, delay);
  }
  function detect() {
    if (composing.current || prompt.editor.composing()) return;
    const selection = prompt.editor.selection();
    if (!selection || selection.start !== selection.end || menu.isOpen()) return;
    const before = prompt.getValue(), content = [];
    let offset = 0, added = [];
    for (const segment of before) {
      if (offset >= selection.end) break;
      if (typeof segment !== 'string') { content.push(segment); offset++; continue; }
      const prefix = segment.slice(0, selection.end - offset);
      // Match against the complete segment so editing inside a word never resolves a prefix.
      const matches = model.tokenize(segment).filter(token => token.kind !== 'topic' && token.end <= prefix.length && !dismissed.current.has(token.id));
      let cursor = 0;
      for (const match of matches) {
        content.push(prefix.slice(cursor, match.start));
        const reference = match.reference || (match.kind === 'asset' ? { kind: 'instrument', id: match.id } : null);
        if (match.kind === 'asset' && !assets.has(match.id)) assets.set(match.id, { id: match.id, label: match.label });
        const token = { id: `research-token-${serial.current++}`, type: match.kind, value: match.id, label: match.text,
          ...(reference ? { data: { reference, item: match.item || { kind: 'instrument', id: match.id, label: assets.get(match.id)?.label || match.label } } } : {}) };
        content.push(token); added.push(token); cursor = match.end;
      }
      content.push(prefix.slice(cursor)); offset += segment.length;
    }
    if (!added.length) return;
    prompt.insert(content.filter(segment => segment !== ''), { at: { start: 0, end: selection.end }, reason: 'imperative' });
    last.current = { id: added.at(-1).id, at: Date.now() };
    setAnnouncement(`Recognized ${added.map(token => assets.get(token.value)?.label || token.label).join(', ')}. Escape to keep as text.`);
  }
  function changed(next, details) {
    if (plain(next).length > bridge.maxLength) { details.cancel(); setAnnouncement(`Questions can contain up to ${bridge.maxLength} characters.`); return; }
    current.current = next;
    setValue(next);
    bridge.value = plain(next);
    bridge.dispatchEvent(new Event('input', { bubbles: true }));
    const reverted = details.inputType?.startsWith('delete') || ['undo', 'remove-press'].includes(details.reason);
    for (const token of details.removed || []) if (reverted) dismissed.current.add(token.value);
    const mentioned = new Set(model.tokenize(plain(next)).map(token => token.id));
    for (const id of dismissed.current) if (!mentioned.has(id)) dismissed.current.delete(id);
    if (details.reason === 'undo' || details.reason === 'redo') { last.current = null; return; }
    if (details.reason !== 'imperative') { last.current = null; scheduleDetection(details.reason === 'paste' ? 0 : 250); }
  }
  function revert(id) {
    const draft = prompt.getValue(), selection = prompt.editor.selection();
    let offset = 0;
    for (const segment of draft) {
      if (typeof segment !== 'string' && segment.id === id) {
        dismissed.current.add(segment.value);
        const caretAtEnd = selection?.end === size(draft), tail = caretAtEnd ? draft.slice(draft.indexOf(segment) + 1) : [];
        prompt.insert([segment.label, ...tail], { at: { start: offset, end: caretAtEnd ? size(draft) : offset + 1 }, reason: 'imperative' });
        last.current = null;
        setAnnouncement(`${segment.label} kept as plain text.`);
        return true;
      }
      offset += typeof segment === 'string' ? segment.length : 1;
    }
    return false;
  }
  function keyDown(event) {
    if ((composing.current || event.nativeEvent.isComposing || event.keyCode === 229) && event.key === 'Enter') { event.stopPropagation(); return; }
    if (menu.isOpen()) return;
    const undoConversion = (event.metaKey || event.ctrlKey) && !event.shiftKey && event.key.toLowerCase() === 'z' && last.current && Date.now() - last.current.at < 2500;
    if (event.key !== 'Escape' && !undoConversion) return;
    let id = last.current?.id;
    if (!id && event.key === 'Escape') {
      const caret = prompt.editor.selection()?.start;
      let offset = 0;
      for (const segment of prompt.getValue()) {
        if (typeof segment !== 'string' && (offset === caret || offset + 1 === caret)) id = segment.id;
        offset += typeof segment === 'string' ? segment.length : 1;
      }
    }
    if (id && revert(id)) { event.preventDefault(); event.stopPropagation(); }
  }
  function setDraft(next) {
    dismissed.current.clear(); last.current = null;
    prompt.setValue(next ? [next] : [], { reason: 'imperative' });
    prompt.focus({ at: 'end' }); scheduleDetection(0);
  }
  function updateReference(id, patch) {
    const token = current.current.find(token => typeof token !== 'string' && token.id === id);
    if (token) prompt.updateToken(id, { data: { ...token.data, ...patch } });
  }
  const lookup = useCallback(async (query, { signal }) => {
    setLookupStatus('Searching Research…');
    await new Promise((resolve, reject) => {
      const timer = setTimeout(resolve, 300);
      signal?.addEventListener('abort', () => { clearTimeout(timer); reject(new DOMException('Aborted', 'AbortError')); }, { once: true });
    });
    try {
      const response = await fetch(new URL(`composer-search?q=${encodeURIComponent(query)}${model.threadId ? `&thread_id=${encodeURIComponent(model.threadId)}` : ''}`, location.href), { signal });
      const result = await response.json(); if (!response.ok) throw Error(result.error || 'Reference search unavailable');
      for (const item of result.results || []) found.current.set(`${item.kind}:${item.id}`, item);
      setLookupStatus(result.partial?.length ? result.partial.map(item => `${item.source}: ${item.reason}`).join(' · ') : result.has_more ? 'More matches exist. Add a more specific name.' : '');
      return (result.results || []).map(item => ({ value: `ref:${item.kind}:${item.id}`, label: item.label }));
    } catch (error) { if (error.name !== 'AbortError') setLookupStatus('Reference search unavailable. Retry search'); throw error; }
  }, []);
  function insertReference(item, details, rawLabel) {
    const instrument = item.kind === 'instrument';
    if (instrument) assets.set(item.id, { id: item.id, label: item.label });
    details.insert({ id: `research-token-${serial.current++}`, type: instrument ? 'asset' : 'reference', value: instrument ? item.id : `${item.kind}:${item.id}`,
      label: rawLabel || item.label, data: { reference: item.reference, item } });
  }
  const triggers = useMemo(() => [{ char: '/', boundary: 'word', type: 'command', items: commands.map(command => ({ value: command.id, label: command.id.replaceAll('_', '-'), keywords: [command.title, command.id] })) },
    { char: '@', boundary: 'word', spaces: true, pattern: /[^\n@]/u, maxLength: 120, type: 'reference', items: lookup }], [commands, lookup]);
  useLayoutEffect(() => {
    const api = {
      editor: prompt.editor.element,
      focus: () => prompt.focus({ at: 'end' }),
      refresh: () => {
        if (bridge.value === plain(current.current)) return;
        dismissed.current.clear(); last.current = null; clearTimeout(timer.current);
        prompt.setValue(bridge.value ? [bridge.value] : [], { reason: 'imperative' });
        if (bridge.value) scheduleDetection(0);
      },
      setDraft,
      setThread: id => { model.threadId = id || null; flushSync(() => setThreadId(id || null)); },
      setAttachment: data => setAttachment(data ? { name: data.name, note: data.note } : null),
      references: () => selectedTokens(current.current).map(token => ({ reference: token.data.reference,
        ...(token.data.arguments ? { arguments: token.data.arguments } : {}), ...(token.data.evidence_id ? { evidence_id: token.data.evidence_id } : {}) })),
      invalid: () => current.current.some(token => typeof token !== 'string' && token.data?.invalid) || selectedTokens(current.current).length > 12,
    };
    Object.assign(model, api);
    bridge.hidden = true;
    bridge.removeAttribute('aria-label');
    bridge.setAttribute('aria-hidden', 'true');
    return () => { clearTimeout(timer.current); bridge.hidden = false; bridge.setAttribute('aria-label', 'Research question'); bridge.removeAttribute('aria-hidden'); };
  }, []);

  // Topics stay editable text. Browser highlights do not add nodes to the SDK editor.
  useLayoutEffect(() => {
    const element = prompt.editor.element;
    if (!element || !globalThis.CSS?.highlights || !globalThis.Highlight) return;
    const ranges = [], walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      if (node.parentElement.closest('[contenteditable=false]')) continue;
      for (const token of model.tokenize(node.textContent).filter(token => token.kind === 'topic')) {
        const range = document.createRange(); range.setStart(node, token.start); range.setEnd(node, token.end); ranges.push(range);
      }
    }
    CSS.highlights.set('research-composer-topics', new Highlight(...ranges));
    return () => CSS.highlights.delete('research-composer-topics');
  }, [value]);

  return <>
    <TokenInput controller={prompt} defaultValue={[]} onValueChange={changed} submitShortcut="enter" onSubmit={() => { if (!document.querySelector('#send').disabled) bridge.form.requestSubmit(); }}
      tokenDeletion="revert" copy="label" getTokenDescription={token => token.type === 'asset' ? `${assets.get(token.value)?.label || token.value}, instrument` : 'data source'}
      renderToken={token => <TokenInputToken className={`company-pill composer-token composer-token-${token.type}`} style={brandStyle(token.value)} data-symbol={token.value}
        onClick={() => { setPicked(token.type === 'asset' ? token.value : null); setSelectedReference(token.id); }}>
        <CompanyLogo symbol={token.value} name={token.data?.item?.label || assets.get(token.value)?.label || token.label} /><span>{token.data?.item?.label || assets.get(token.value)?.label || token.label}</span>
      </TokenInputToken>}>
      <TokenInputEditor className="research-token-editor" aria-label="Research question" aria-describedby="research-token-hint" placeholder="Ask about a company, market or topic…" onKeyDownCapture={keyDown}
        onCompositionStart={() => { composing.current = true; clearTimeout(timer.current); }} onCompositionEnd={() => { composing.current = false; scheduleDetection(); }} onFocus={() => scheduleDetection()} />
      <TriggerMenu key={`${threadId}:${lookupRetry}`} controller={menu} triggers={triggers} autoHighlight
        onSelect={(id, details) => { if (id.startsWith('ref:')) { const item = found.current.get(id.slice(4)); if (item) insertReference(item, details); return; }
          const command = commands.find(item => item.id === id); if (command?.reference) insertReference(command.item, details, command.text); else if (command) details.insert(command.text); }}>
        <TriggerMenuContent className="token-menu" side="top" align="start" sideOffset={12} collisionPadding={12}>
          <div className="token-menu-heading">{menu.getMatch()?.trigger === '@' ? 'Add context' : 'Research actions'}</div>
          {menu.getMatch()?.trigger === '@' && <p className="reference-search-guide">Search a company, market or saved item</p>}
          <TriggerMenuEmpty className="token-menu-empty">{catalogState === 'loading' ? 'Loading commands…' : catalogState === 'error' ? 'Commands unavailable' : 'No matching Research item'}</TriggerMenuEmpty>
          <TriggerMenuList className="token-options" aria-label="Research commands">{state => state.items.map(item => {
            if (item.value.startsWith('ref:')) { const reference = found.current.get(item.value.slice(4)); return reference ? <TriggerMenuItem key={item.value} value={item.value} label={item.label} className="token-option"><span className="token-command">{reference.kind}</span><strong>{reference.label}</strong><small>{reference.description}</small></TriggerMenuItem> : null; }
            const command = commands.find(command => command.id === item.value);
            return command ? <TriggerMenuItem key={command.id} value={command.id} label={item.label} className="token-option"><span className="token-command">/{item.label}</span><strong>{command.title}</strong><small>{command.detail}</small></TriggerMenuItem> : null;
          })}</TriggerMenuList>
        </TriggerMenuContent>
      </TriggerMenu>
    </TokenInput>
    {lookupStatus && <p className="token-catalog-status" role="status">{lookupStatus}{lookupStatus.includes('Retry search') && <button type="button" onClick={() => { setLookupRetry(value => value + 1); prompt.focus(); }}>Retry search</button>}</p>}
    {catalogState === 'error' && /(?:^|\s)\/\S*$/.test(text) && <div className="token-catalog-status" role="status">Commands unavailable. <button type="button" onClick={() => setCatalogRetry(value => value + 1)}>Retry commands</button></div>}
    <span className="context-sr" role="status">{announcement}</span>
    {createPortal(hasGeneralReferences || attachment ? <ReferenceContextPanel tokens={referenceTokens} threadId={threadId} attachment={attachment} selected={selectedReference} onSelect={setSelectedReference} onUpdate={updateReference} question={text} topics={topics} onAction={setDraft} />
      : <ComposerContextPanel entities={entities} topics={topics} question={text} onAction={setDraft} selectedSymbol={picked} onSelect={setPicked} />, panelHost)}
  </>;
}

installResearchResultGraphs();
const bridge = document.querySelector('#question');
if (bridge) {
  const host = document.createElement('div'); host.className = 'token-composer'; bridge.before(host);
  const panelHost = document.createElement('div'); panelHost.className = 'composer-context-host research-preview-surface'; bridge.form.after(panelHost);
  const hint = document.createElement('p'); hint.className = 'token-hint'; hint.id = 'research-token-hint'; hint.textContent = '/ actions · @ add context';
  bridge.closest('.composer').append(hint);
  flushSync(() => createRoot(host).render(<Composer bridge={bridge} panelHost={panelHost} />));
}
