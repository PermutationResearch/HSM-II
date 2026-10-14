export const OPENUI_MAX_SOURCE_BYTES = 256 * 1024;
export const OPENUI_RENDERER_PATH = "/vendor/openui/renderer.js";

/** Trusted runtime is packaged; model input crosses the bridge only as data. */
export function openuiFrameDocument(renderer: string): string {
  if (new TextEncoder().encode(renderer).length > 1536 * 1024) throw new Error("Visual renderer exceeds its asset budget.");
  const script = renderer.replace(/<\/script/gi, "<\\/script");
  return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; worker-src 'none'; font-src 'none'; media-src 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1"></head><body>
<div id="openui-root"></div><script>${script}</script><script>
const root = document.getElementById('openui-root');
let state = {};
let documentVersion;
window.addEventListener('message', event => {
  if (event.source !== parent) return;
  if (event.data?.type === 'company-os:openui-compiled') {
    try {
      documentVersion = event.data.document;
      state = event.data.state ?? state;
      const render = () => window.CompanyOpenUI.renderCompiled(root, documentVersion, {
        state,
        onState: next => { state = next; render(); parent.postMessage({type:'company-os:openui-state', state}, '*'); },
        onSubmit: event.data.canSubmit ? input => parent.postMessage({type:'company-os:openui-submit', ...input}, '*') : undefined,
      });
      render();
    } catch { root.textContent = 'Visual unavailable. View the source below.'; }
    return;
  }
  if (event.data?.type !== 'company-os:openui-render') return;
  if (typeof event.data.response !== 'string' || new TextEncoder().encode(event.data.response).length > ${OPENUI_MAX_SOURCE_BYTES}) return;
  window.CompanyOpenUI.render(root, event.data.response, {isStreaming: event.data.isStreaming === true});
});
const report = () => parent.postMessage({type:'company-os:openui-height',height:document.body.getBoundingClientRect().height}, '*');
new ResizeObserver(report).observe(document.body);
window.addEventListener('load', report);
</script></body></html>`;
}
