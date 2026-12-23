// Export the rendered chart, including its current theme and selected view. No new source read or model call.
const NS = 'http://www.w3.org/2000/svg';
const STYLES = ['fill','fill-opacity','stroke','stroke-width','stroke-opacity','stroke-dasharray','stroke-linecap','stroke-linejoin','opacity','font-family','font-size','font-weight','font-variant-numeric','letter-spacing','text-anchor','dominant-baseline','display','visibility','color','stop-color','stop-opacity','vector-effect'];
const element = (name, attrs = {}, text) => {
  const node = document.createElementNS(NS, name);
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, String(value));
  if (text !== undefined) node.textContent = text;
  return node;
};

/** Snapshot live SVG marks; resolve CSS while attached, so downloads work outside the app. */
export function snapshotSvg(original, data) {
  if (!original) return null;
  const copy = original.cloneNode(true), originals = [original, ...original.querySelectorAll('*')], copies = [copy, ...copy.querySelectorAll('*')];
  originals.forEach((node, index) => {
    const style = getComputedStyle(node), clone = copies[index];
    for (const key of STYLES) {
      const value = style.getPropertyValue(key);
      // Browsers turn fragment references into page URLs; exported gradients must remain local.
      if (value) clone.style.setProperty(key, value.replace(/url\(["']?[^)"']*#([^)'"\s]+)["']?\)/g, 'url(#$1)'));
    }
    clone.removeAttribute('tabindex');
    if (clone.getAttribute('role') === 'button') clone.removeAttribute('role');
    for (const attr of [...clone.attributes]) if (/^on/i.test(attr.name)) clone.removeAttribute(attr.name);
  });
  // Crosshair and selection overlays are transient; the underlying retained observations are exported.
  copy.querySelectorAll('.chart-cross').forEach(node => node.remove());
  const box = original.viewBox.baseVal, width = box.width || 640, height = box.height || 270;
  const palette = getComputedStyle(original.closest('.catalog-visual') || original);
  const color = name => palette.getPropertyValue(name).trim();
  const fg = color('--vt-fg') || color('--visual-fg') || '#222';
  const muted = color('--vt-muted') || color('--visual-muted') || '#666';
  const bg = color('--vt-bg') || color('--visual-bg') || '#fafafa';
  const root = element('svg', { xmlns: NS, viewBox: `0 0 ${width} ${height + 92}`, width, height: height + 92, role: 'img', 'aria-label': data.title || 'Research chart' });
  root.append(element('title', {}, data.title || 'Research chart'));
  const receipt = [data.source, data.observed_at ? `Observed ${data.observed_at}` : '', data.assumptions].filter(Boolean).join(' · ');
  root.append(element('desc', {}, receipt), element('metadata', {}, JSON.stringify({source:data.source, source_url:data.source_url, observed_at:data.observed_at, evidence_id:data.evidence_id, assumptions:data.assumptions, unit:data.unit})));
  root.append(element('rect', {width, height: height + 92, fill:bg}));
  root.append(element('text', {x:16, y:26, fill:fg, 'font-family':'system-ui, sans-serif', 'font-size':14, 'font-weight':600}, data.title || 'Research chart'));
  copy.setAttribute('x', '0'); copy.setAttribute('y', '40'); copy.setAttribute('width', width); copy.setAttribute('height', height);
  copy.style.width = `${width}px`; copy.style.height = `${height}px`; copy.style.maxHeight = 'none';
  root.append(copy);
  const lines = receipt.match(new RegExp(`.{1,${Math.max(35, Math.floor(width / 6.5))}}(?:\\s|$)|\\S+`, 'g')) || [];
  lines.slice(0, 2).forEach((line, index) => root.append(element('text', {x:16, y:height + 59 + index * 16, fill:muted, 'font-family':'system-ui, sans-serif', 'font-size':11}, line.trim())));
  return new XMLSerializer().serializeToString(root);
}

export function downloadFigure(text, title, format) {
  const svg = format === 'svg', url = URL.createObjectURL(new Blob([text], {type:svg ? 'image/svg+xml;charset=utf-8' : 'application/json;charset=utf-8'}));
  const link = document.createElement('a');
  link.href = url; link.download = `${String(title || 'research-chart').replace(/[^a-z0-9]+/gi, '-').replace(/^-|-$/g, '').slice(0, 90) || 'research-chart'}.${svg ? 'svg' : 'json'}`;
  document.body.append(link); link.click(); link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
