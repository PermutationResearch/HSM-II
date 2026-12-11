// Only the currently opened conversation contributes documents and retained evidence.
export function createComposerThreadResources({ memoryFor, evidenceStore, monitorStatus }) {
  function list(threadId) {
    const memory = threadId ? memoryFor(threadId) : null;
    const items = [{ type: 'context-file', id: '/state/research-monitor.json', title: 'Research monitor state', detail: 'Read-only current monitoring projection',
      payload: { source: 'Local research monitor', products: monitorStatus(), note: 'Monitoring context, not financial authority.' } }];
    if (!memory) return items;
    items.push({ type: 'context-file', id: '/logs/current.json', title: 'Current conversation activity', detail: 'Current conversation tool names',
      payload: { conversation_id: threadId, tools: memory.log.filter(row => row.kind === 'tool').map(row => {
        try { return { id: row.i, name: JSON.parse(row.text).name }; } catch { return { id: row.i, name: 'Unavailable' }; }
      }), note: 'Conversation context; no cross-thread recall.' } });
    for (const row of memory.log.filter(row => row.kind === 'tool')) {
      let tool; try { tool = JSON.parse(row.text); } catch { continue; }
      if (!['pdf_attachment', 'image_attachment'].includes(tool.name)) continue;
      const payload = tool.payload || (tool.evidence_id ? evidenceStore.get(tool.evidence_id).payload : null);
      if (!payload?.name) continue;
      items.push({ type: 'document', id: `${threadId}:${row.i}`, title: payload.name, detail: payload.note || tool.name,
        payload: tool.name === 'image_attachment' ? { name: payload.name, note: payload.note, kind: 'image', source: 'User attachment' }
          : { ...payload, source: 'User attachment', note: 'User-supplied document, not independently verified evidence.' } });
    }
    for (const entry of evidenceStore.list({ threadId, limit: 200 })) items.push({ type: 'evidence', id: entry.id,
      title: `${entry.tool} · ${entry.id}`, detail: `Retained in this conversation · ${new Date(entry.created_at * 1000).toISOString()}` });
    return items;
  }
  function read(reference, threadId) { return list(threadId).find(item => item.type === reference.kind && item.id === reference.id)?.payload || null; }
  return { list, read };
}
