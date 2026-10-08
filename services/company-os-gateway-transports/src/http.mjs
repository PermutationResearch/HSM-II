// Keep the deadline alive while both headers and the response body are read.
export async function boundedResponse(fetchImpl, url, init = {}, timeoutMs = 30_000) {
  const controller = new AbortController();
  const abort = () => controller.abort(init.signal.reason);
  if (init.signal?.aborted) abort();
  else init.signal?.addEventListener('abort', abort, { once: true });
  const timer = setTimeout(() => controller.abort(new Error('gateway request deadline exceeded')), timeoutMs);
  try {
    const response = await fetchImpl(url, { ...init, signal: controller.signal });
    return { response, text: await response.text() };
  } finally {
    clearTimeout(timer);
    init.signal?.removeEventListener('abort', abort);
  }
}
