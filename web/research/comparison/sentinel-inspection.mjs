/** An optional Sentinel observe-mode client; the caller decides what text to send. */
export function createSentinelInspector({ baseUrl, apiKey, fetchImpl = fetch }) {
  if (!baseUrl || !apiKey) throw new Error('Sentinel URL and API key are required');
  const endpoint = new URL('/inspect', baseUrl);
  if (!['http:', 'https:'].includes(endpoint.protocol)) throw new Error('Sentinel URL must use HTTP or HTTPS');
  return async function inspect(prompt, { signal } = {}) {
    if (typeof prompt !== 'string' || !prompt.trim()) throw new Error('Inspection text is required');
    const response = await fetchImpl(endpoint, { method: 'POST', headers: { 'content-type': 'application/json', 'x-api-key': apiKey }, body: JSON.stringify({ prompt, mode: 'observe', shadowMode: true }), signal });
    if (!response.ok) throw new Error(`Sentinel returned HTTP ${response.status}`);
    const data = await response.json();
    if (typeof data.suspicious !== 'boolean' || data._meta?.enforcement?.mode !== 'observe' || data._meta?.enforcement?.shadowMode !== true) throw new Error('Sentinel did not confirm observe mode');
    return { status: 'inspected', suspicious: data.suspicious, reason: data.reason ?? null, degraded: data._meta?.degraded === true, note: 'Inspection is advisory; it does not establish that content is safe.' };
  };
}

/** Read the native reputation of an explicitly supplied stable subject. */
export function createSentinelReputation({ baseUrl, apiKey, fetchImpl = fetch }) {
  if (!baseUrl || !apiKey) throw new Error('Sentinel URL and API key are required');
  const endpoint = new URL('/api/sentinel/reputation', baseUrl);
  if (!['http:', 'https:'].includes(endpoint.protocol)) throw new Error('Sentinel URL must use HTTP or HTTPS');
  return async function reputation(subject, { signal } = {}) {
    if (typeof subject !== 'string' || !subject.trim() || subject.length > 200) throw new Error('A stable reputation subject is required');
    const url = new URL(endpoint); url.searchParams.set('query', subject.trim());
    const response = await fetchImpl(url, { headers: { 'x-api-key': apiKey }, signal });
    if (!response.ok) throw new Error(`Sentinel returned HTTP ${response.status}`);
    const data = await response.json();
    if (!Number.isFinite(data.combinedScore) || data.combinedScore < -100 || data.combinedScore > 100 || !Number.isFinite(data.confidence) || data.confidence < 0 || data.confidence > 1 || !['cold_start', 'thin_file', 'developing', 'established'].includes(data.evidenceStatus) || typeof data.modelVersion !== 'string') throw new Error('Invalid Sentinel reputation response');
    return { status: 'available', subject: subject.trim(), score: data.combinedScore, confidence: data.confidence, evidenceStatus: data.evidenceStatus, modelVersion: data.modelVersion, reasonCodes: Array.isArray(data.reasonCodes) ? data.reasonCodes.filter(code => typeof code === 'string') : [] };
  };
}
