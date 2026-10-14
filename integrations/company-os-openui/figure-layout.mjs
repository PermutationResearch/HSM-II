// Pure layout for Figure kinds: no React, safe for the server compiler.

/**
 * Squarified treemap. Returns one rectangle per positive value, tagged with its
 * original index, tiling (x, y, w, h) with aspect ratios kept near square.
 */
export function squarify(values, x, y, w, h) {
  const total = values.reduce((sum, v) => sum + Math.max(0, v), 0);
  if (total <= 0 || w <= 0 || h <= 0) return [];
  const items = values
    .map((v, i) => ({ i, area: (Math.max(0, v) / total) * w * h }))
    .filter(item => item.area > 0)
    .sort((a, b) => b.area - a.area);
  const out = [];
  const worst = (row, side) => {
    const sum = row.reduce((s, d) => s + d.area, 0);
    const max = Math.max(...row.map(d => d.area));
    const min = Math.min(...row.map(d => d.area));
    return Math.max((side * side * max) / (sum * sum), (sum * sum) / (side * side * min));
  };
  const place = (row, rect) => {
    const sum = row.reduce((s, d) => s + d.area, 0);
    if (rect.w >= rect.h) {
      const stripW = sum / rect.h;
      let yy = rect.y;
      for (const d of row) { const hh = d.area / stripW; out.push({ i: d.i, x: rect.x, y: yy, w: stripW, h: hh }); yy += hh; }
      return { x: rect.x + stripW, y: rect.y, w: rect.w - stripW, h: rect.h };
    }
    const stripH = sum / rect.w;
    let xx = rect.x;
    for (const d of row) { const ww = d.area / stripH; out.push({ i: d.i, x: xx, y: rect.y, w: ww, h: stripH }); xx += ww; }
    return { x: rect.x, y: rect.y + stripH, w: rect.w, h: rect.h - stripH };
  };
  let rect = { x, y, w, h };
  let row = [];
  for (const item of items) {
    const side = Math.min(rect.w, rect.h);
    if (!row.length || worst([...row, item], side) <= worst(row, side)) row.push(item);
    else { rect = place(row, rect); row = [item]; }
  }
  if (row.length) place(row, rect);
  return out;
}

/** Splits `cells` among shares by largest remainder, so counts always sum to `cells`. */
export function apportion(values, cells = 100) {
  const total = values.reduce((sum, v) => sum + Math.max(0, v), 0);
  if (total <= 0) return values.map(() => 0);
  const exact = values.map(v => (Math.max(0, v) / total) * cells);
  const counts = exact.map(Math.floor);
  let left = cells - counts.reduce((a, b) => a + b, 0);
  const order = exact.map((v, i) => ({ i, r: v - Math.floor(v) })).sort((a, b) => b.r - a.r);
  for (let k = 0; left > 0; k = (k + 1) % order.length, left -= 1) counts[order[k].i] += 1;
  return counts;
}

/** Waterfall bars from [start, ...changes]: totals at both ends, floating steps between. */
export function waterfallSteps(values) {
  const steps = [{ kind: "total", from: 0, to: values[0], value: values[0] }];
  let running = values[0];
  for (const change of values.slice(1)) {
    steps.push({ kind: change >= 0 ? "up" : "down", from: running, to: running + change, value: change });
    running += change;
  }
  steps.push({ kind: "total", from: 0, to: running, value: running });
  return steps;
}

/** Smooth SVG path through points (Catmull-Rom converted to cubic Béziers). */
export function smoothPath(points, tension = 0.5) {
  if (!points.length) return "";
  if (points.length === 1) return `M${points[0][0]},${points[0][1]}`;
  let d = `M${points[0][0]},${points[0][1]}`;
  for (let i = 0; i < points.length - 1; i += 1) {
    const p0 = points[i - 1] ?? points[i];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[i + 2] ?? p2;
    const c1 = [p1[0] + ((p2[0] - p0[0]) * tension) / 3, p1[1] + ((p2[1] - p0[1]) * tension) / 3];
    const c2 = [p2[0] - ((p3[0] - p1[0]) * tension) / 3, p2[1] - ((p3[1] - p1[1]) * tension) / 3];
    d += ` C${c1[0]},${c1[1]} ${c2[0]},${c2[1]} ${p2[0]},${p2[1]}`;
  }
  return d;
}

/**
 * Two-column sankey: nodes that only send sit left, the rest right. Node height
 * is proportional to its flow; each link is a band stacked in node order at
 * both ends. Returns nodes {i, x, y, h, value, side} and links {from, to, y0, y1, h}.
 */
export function sankeyLayout(nodeCount, links, { top = 0, height = 300, gap = 18 } = {}) {
  const out = new Array(nodeCount).fill(0);
  const inn = new Array(nodeCount).fill(0);
  for (const link of links) { out[link.from] += link.value; inn[link.to] += link.value; }
  const sides = out.map((o, i) => (o > 0 && inn[i] === 0 ? "left" : "right"));
  const column = side => [...Array(nodeCount).keys()].filter(i => sides[i] === side && out[i] + inn[i] > 0);
  const nodes = [];
  for (const side of ["left", "right"]) {
    const ids = column(side);
    const flow = ids.map(i => Math.max(out[i], inn[i]));
    const total = flow.reduce((a, b) => a + b, 0) || 1;
    const scale = (height - gap * Math.max(0, ids.length - 1)) / total;
    let y = top;
    ids.forEach((i, k) => { const h = flow[k] * scale; nodes[i] = { i, side, y, h, value: flow[k], share: flow[k] / total }; y += h + gap; });
  }
  const sendOffset = new Array(nodeCount).fill(0);
  const takeOffset = new Array(nodeCount).fill(0);
  const ordered = [...links].sort((a, b) => (nodes[a.from]?.y ?? 0) - (nodes[b.from]?.y ?? 0) || (nodes[a.to]?.y ?? 0) - (nodes[b.to]?.y ?? 0));
  const placed = ordered.map(link => {
    const source = nodes[link.from], target = nodes[link.to];
    const h0 = (link.value / Math.max(source.value, 1e-12)) * source.h;
    const h1 = (link.value / Math.max(target.value, 1e-12)) * target.h;
    const y0 = source.y + sendOffset[link.from];
    const y1 = target.y + takeOffset[link.to];
    sendOffset[link.from] += h0;
    takeOffset[link.to] += h1;
    return { ...link, y0, y1, h0, h1 };
  });
  return { nodes, links: placed };
}

/** Round-number ticks covering [lo, hi]. */
export function figureTicks(lo, hi, count = 4) {
  const span = hi - lo || Math.abs(hi) || 1;
  const raw = span / count;
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map(f => f * magnitude).find(s => s >= raw) ?? raw;
  const ticks = [];
  for (let v = Math.floor(lo / step) * step; v <= Math.ceil(hi / step) * step + step / 2; v += step) ticks.push(Math.round(v / step) * step);
  return ticks;
}
