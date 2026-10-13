import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";
import { formatValue } from "./chart.mjs";
import { apportion, figureTicks, sankeyLayout, smoothPath, squarify, waterfallSteps } from "./figure-layout.mjs";

const h = React.createElement;
const W = 640;
const color = i => `var(--oui-f${(i % 6) + 1})`;
/** Sequential shade of the accent: t=0 faint, t=1 full. */
const shade = t => `color-mix(in srgb, var(--zeron-accent) ${Math.round(18 + 82 * Math.max(0, Math.min(1, t)))}%, var(--zeron-surface))`;
/** Ordered ramp for ordinal series: deep shade -> accent -> pale tint, distinct in both themes. */
const ramp = t => (t < 0.5
  ? `color-mix(in srgb, var(--zeron-accent) ${Math.round(40 + 120 * t)}%, var(--zeron-surface))`
  : `color-mix(in srgb, var(--zeron-accent) ${Math.round(100 - 110 * (t - 0.5))}%, #fff)`);
/** Pushes label positions apart so no two sit closer than `gap`, keeping their order. */
function separate(ys, gap = 15) {
  const order = ys.map((y, i) => ({ y, i })).sort((a, b) => a.y - b.y);
  for (let k = 1; k < order.length; k += 1) order[k].y = Math.max(order[k].y, order[k - 1].y + gap);
  const out = [];
  for (const item of order) out[item.i] = item.y;
  return out;
}
const signed = v =>(v > 0 ? `+${formatValue(v)}` : formatValue(v));
const pct = (v, total) => `${Math.round((v / (total || 1)) * 1000) / 10}%`;

function Legend({ items }) {
  return h("div", { className: "oui-fig-legend" }, items.map((item, i) => h("span", { key: i },
    h("i", { style: { background: item.color } }), item.name, item.extra ? h("b", null, item.extra) : null)));
}

function Frame({ height, label, children }) {
  return h("svg", { viewBox: `0 0 ${W} ${height}`, role: "img", "aria-label": label, className: "oui-fig-svg" }, children);
}

/** Shared y axis with dashed gridlines and round-number ticks. */
function yAxis(lo, hi, { top, bottom, left, right, height }) {
  const ticks = figureTicks(lo, hi);
  const min = ticks[0], max = ticks[ticks.length - 1];
  const y = v => top + (height - top - bottom) * (1 - (v - min) / (max - min || 1));
  const grid = ticks.map(t => h("g", { key: `g${t}` },
    h("line", { x1: left, x2: W - right, y1: y(t), y2: y(t), className: t === 0 ? "oui-fig-zero" : "oui-fig-grid" }),
    h("text", { x: left - 10, y: y(t) + 4, textAnchor: "end", className: "oui-fig-tick" }, formatValue(t))));
  return { y, grid, min, max };
}

function xLabels(labels, x, y, max = 12) {
  const every = Math.ceil(labels.length / max);
  return labels.map((label, i) => (i % every === 0
    ? h("text", { key: `x${i}`, x: x(i), y, textAnchor: "middle", className: "oui-fig-tick" }, label.slice(0, 14))
    : null));
}

function Columns({ labels, series, reference, title }) {
  const H = 320, box = { top: 28, bottom: 34, left: 48, right: 16, height: H };
  const all = series.flatMap(s => s.values).concat(reference ? [reference.value] : []);
  const { y, grid } = yAxis(Math.min(0, ...all), Math.max(0, ...all), box);
  const slot = (W - box.left - box.right) / labels.length;
  const x = i => box.left + slot * (i + 0.5);
  const bw = Math.min(56, (slot * 0.66) / series.length);
  const marks = series.flatMap((s, k) => s.values.map((v, i) => {
    const bx = x(i) - (bw * series.length) / 2 + k * bw;
    return h("g", { key: `${k}-${i}` },
      h("rect", { x: bx + 1, y: Math.min(y(v), y(0)), width: bw - 2, height: Math.max(1, Math.abs(y(v) - y(0))), rx: 6, style: { fill: color(k) } }, h("title", null, `${labels[i]} · ${s.name}: ${v}`)),
      series.length === 1 && labels.length <= 12 ? h("text", { x: bx + bw / 2, y: Math.min(y(v), y(0)) - 7, textAnchor: "middle", className: "oui-fig-value" }, formatValue(v)) : null);
  }));
  const ref = reference ? h("g", null,
    h("line", { x1: box.left, x2: W - box.right, y1: y(reference.value), y2: y(reference.value), className: "oui-fig-ref" }),
    h("text", { x: W - box.right, y: y(reference.value) - 7, textAnchor: "end", className: "oui-fig-tick" }, `${reference.label} ${formatValue(reference.value)}`)) : null;
  return h(React.Fragment, null,
    h(Frame, { height: H, label: title }, grid, marks, ref, xLabels(labels, x, H - 10)),
    series.length > 1 ? h(Legend, { items: series.map((s, k) => ({ name: s.name, color: color(k) })) }) : null);
}

function Lines({ labels, series, reference, title }) {
  const H = 300, box = { top: 24, bottom: 34, left: 48, right: 90, height: H };
  const all = series.flatMap(s => s.values).concat(reference ? [reference.value] : []);
  const { y, grid } = yAxis(Math.min(...all), Math.max(...all), box);
  const x = i => box.left + ((W - box.left - box.right) * i) / Math.max(1, labels.length - 1);
  const labelYs = separate(series.map(s => y(s.values[s.values.length - 1])));
  const lines = series.map((s, k) => {
    const pts = s.values.map((v, i) => [x(i), y(v)]);
    const last = pts[pts.length - 1];
    return h("g", { key: k },
      h("path", { d: smoothPath(pts), className: "oui-fig-line", style: { stroke: color(k) } }),
      h("circle", { cx: last[0], cy: last[1], r: 4, style: { fill: color(k) } }),
      h("text", { x: last[0] + 10, y: labelYs[k] + 4, className: "oui-fig-endlabel", style: { fill: color(k) } }, `${s.name} ${formatValue(s.values[s.values.length - 1])}`));
  });
  const ref = reference ? h("line", { x1: box.left, x2: W - box.right, y1: y(reference.value), y2: y(reference.value), className: "oui-fig-ref" }) : null;
  return h(React.Fragment, null,
    h(Frame, { height: H, label: title }, grid, ref, lines, xLabels(labels, x, H - 10, 8)),
    series.length > 1 ? h(Legend, { items: series.map((s, k) => ({ name: s.name, color: color(k) })) }) : null);
}

function Lollipop({ labels, series, title }) {
  const values = series[0].values;
  const rowH = 40, top = 16, H = top + rowH * labels.length + 34, left = 120, right = 70;
  const ticks = figureTicks(Math.min(0, ...values), Math.max(...values));
  const min = ticks[0], max = ticks[ticks.length - 1];
  const x = v => left + ((W - left - right) * (v - min)) / (max - min || 1);
  const best = values.indexOf(Math.max(...values));
  return h(Frame, { height: H, label: title },
    ticks.map(t => h("g", { key: t },
      h("line", { x1: x(t), x2: x(t), y1: top - 6, y2: H - 30, className: t === 0 ? "oui-fig-zero" : "oui-fig-grid" }),
      h("text", { x: x(t), y: H - 10, textAnchor: "middle", className: "oui-fig-tick" }, formatValue(t)))),
    values.map((v, i) => {
      const cy = top + rowH * i + rowH / 2;
      return h("g", { key: i },
        h("text", { x: left - 14, y: cy + 4, textAnchor: "end", className: "oui-fig-label" }, labels[i]),
        h("line", { x1: x(Math.max(min, 0)), x2: x(v), y1: cy, y2: cy, className: i === best ? "oui-fig-stem is-top" : "oui-fig-stem" }),
        h("circle", { cx: x(v), cy, r: 9, className: "oui-fig-dot" }, h("title", null, `${labels[i]}: ${v}`)),
        h("text", { x: x(v) + 18, y: cy + 5, className: "oui-fig-value is-strong" }, formatValue(v)));
    }));
}

function Waterfall({ labels, series, title }) {
  const steps = waterfallSteps(series[0].values);
  const H = 320, box = { top: 30, bottom: 34, left: 48, right: 16, height: H };
  const { y, grid } = yAxis(Math.min(0, ...steps.map(s => Math.min(s.from, s.to))), Math.max(...steps.map(s => Math.max(s.from, s.to))), box);
  const slot = (W - box.left - box.right) / steps.length;
  const x = i => box.left + slot * (i + 0.5);
  const bw = Math.min(64, slot * 0.66);
  const fill = { total: "var(--oui-f4)", up: "var(--oui-f1)", down: "var(--oui-f3)" };
  const marks = steps.map((s, i) => {
    const top = Math.min(y(s.from), y(s.to));
    const next = steps[i + 1];
    return h("g", { key: i },
      h("rect", { x: x(i) - bw / 2, y: top, width: bw, height: Math.max(2, Math.abs(y(s.to) - y(s.from))), rx: 6, style: { fill: fill[s.kind] } }, h("title", null, `${labels[i]}: ${s.value}`)),
      h("text", { x: x(i), y: top - 8, textAnchor: "middle", className: s.kind === "total" ? "oui-fig-value is-strong" : "oui-fig-value" }, s.kind === "total" ? formatValue(s.value) : signed(s.value)),
      next ? h("line", { x1: x(i) + bw / 2, x2: x(i + 1) - bw / 2, y1: y(s.to), y2: y(s.to), className: "oui-fig-connector" }) : null);
  });
  return h(React.Fragment, null,
    h(Frame, { height: H, label: title }, grid, marks, xLabels(labels, x, H - 10)),
    h(Legend, { items: [{ name: "up", color: fill.up }, { name: "down", color: fill.down }, { name: "total", color: fill.total }] }));
}

function Treemap({ labels, series, title }) {
  const values = series[0].values;
  const total = values.reduce((a, b) => a + b, 0);
  const H = 380, gap = 4;
  const rects = squarify(values, 0, 0, W, H);
  const rank = [...values.keys()].sort((a, b) => values[b] - values[a]);
  return h(Frame, { height: H, label: title }, rects.map(r => {
    const t = 1 - (rank.indexOf(r.i) / Math.max(1, values.length)) * 0.75;
    const show = r.w > 74 && r.h > 46;
    return h("g", { key: r.i },
      h("rect", { x: r.x + gap, y: r.y + gap, width: Math.max(0, r.w - gap * 2), height: Math.max(0, r.h - gap * 2), rx: 10, style: { fill: shade(t) } }, h("title", null, `${labels[r.i]}: ${values[r.i]} (${pct(values[r.i], total)})`)),
      show ? h("text", { x: r.x + 18, y: r.y + 30, className: t > 0.6 ? "oui-fig-tile is-light" : "oui-fig-tile" }, labels[r.i].slice(0, Math.floor(r.w / 9))) : null,
      show ? h("text", { x: r.x + 18, y: r.y + 50, className: t > 0.6 ? "oui-fig-tilesub is-light" : "oui-fig-tilesub" }, pct(values[r.i], total)) : null);
  }));
}

function Waffle({ labels, series, title }) {
  const counts = apportion(series[0].values, 100);
  const cell = 26, gap = 6, size = 10 * cell + 9 * gap, ox = (W - size) / 2;
  const owner = counts.flatMap((n, i) => Array(n).fill(i));
  return h(React.Fragment, null,
    h(Frame, { height: size + 8, label: title }, owner.map((i, k) => h("rect", {
      key: k, x: ox + Math.floor(k / 10) * (cell + gap), y: 4 + (k % 10) * (cell + gap), width: cell, height: cell, rx: 6, style: { fill: color(i) },
    }))),
    h(Legend, { items: labels.map((name, i) => ({ name, color: color(i), extra: `${counts[i]}%` })) }));
}

function Heatmap({ labels, series, title }) {
  const left = 64, cellW = Math.min(36, (W - left - 8) / labels.length), cell = Math.min(cellW, 36);
  const H = series.length * (cell + 4) + 30;
  const max = Math.max(...series.flatMap(s => s.values), 1e-12);
  const every = Math.ceil(labels.length / 6);
  return h(React.Fragment, null,
    h(Frame, { height: H, label: title },
      series.map((s, r) => h("g", { key: r },
        series.length <= 8 || r % 2 === 0 ? h("text", { x: left - 12, y: r * (cell + 4) + cell / 2 + 5, textAnchor: "end", className: "oui-fig-tick" }, s.name.slice(0, 10)) : null,
        s.values.map((v, c) => h("rect", { key: c, x: left + c * (cell + 4), y: r * (cell + 4), width: cell, height: cell, rx: 6, style: { fill: v > 0 ? shade(v / max) : "var(--zeron-border)" } }, h("title", null, `${s.name} · ${labels[c]}: ${v}`))))),
      labels.map((label, c) => (c % every === 0 ? h("text", { key: c, x: left + c * (cell + 4), y: H - 8, className: "oui-fig-tick" }, label.slice(0, 8)) : null))),
    h("div", { className: "oui-fig-scale" }, "less", [0.1, 0.3, 0.55, 0.8, 1].map(t => h("i", { key: t, style: { background: shade(t) } })), "more"));
}

function Gauge({ series, min: minProp, max: maxProp, bands, title }) {
  const min = minProp ?? 0, max = maxProp ?? 100;
  const value = Math.max(min, Math.min(max, series[0].values[0]));
  const cx = W / 2, cy = 250, R = 200, r = 156;
  const angle = v => Math.PI - ((v - min) / (max - min)) * Math.PI;
  const at = (a, rad) => [cx + rad * Math.cos(a), cy - rad * Math.sin(a)];
  const ranges = bands?.length ? bands : [{ label: series[0].name, to: max }];
  const arcs = ranges.map((band, i) => {
    const from = i ? ranges[i - 1].to : min;
    const a0 = angle(from) - (i ? 0.012 : 0), a1 = angle(band.to) + (i < ranges.length - 1 ? 0.012 : 0);
    const [ox0, oy0] = at(a0, R), [ox1, oy1] = at(a1, R), [ix1, iy1] = at(a1, r), [ix0, iy0] = at(a0, r);
    const fill = ranges.length === 1 ? "var(--oui-f1)" : ["var(--oui-f4)", "var(--oui-f2)", "var(--oui-f1)", "var(--oui-f3)", "var(--oui-f5)", "var(--oui-f6)"][i];
    return { band, fill, d: `M${ox0},${oy0} A${R},${R} 0 0 1 ${ox1},${oy1} L${ix1},${iy1} A${r},${r} 0 0 0 ${ix0},${iy0} Z` };
  });
  const ticks = figureTicks(min, max, 5).filter(t => t >= min && t <= max);
  const needle = angle(value);
  const [nx, ny] = at(needle, r - 22);
  const [bx0, by0] = at(needle + Math.PI / 2, 7), [bx1, by1] = at(needle - Math.PI / 2, 7);
  return h(React.Fragment, null,
    h(Frame, { height: 360, label: title },
      arcs.map((a, i) => h("path", { key: i, d: a.d, style: { fill: a.fill } })),
      ticks.map(t => { const [tx, ty] = at(angle(t), r - 30); return h("text", { key: t, x: tx, y: ty + 4, textAnchor: "middle", className: "oui-fig-tick" }, formatValue(t)); }),
      h("path", { d: `M${bx0},${by0} L${nx},${ny} L${bx1},${by1} Z`, className: "oui-fig-needle" }),
      h("circle", { cx, cy, r: 13, className: "oui-fig-needle" }),
      h("circle", { cx, cy, r: 5, style: { fill: "var(--zeron-surface)" } }),
      h("text", { x: cx, y: cy + 66, textAnchor: "middle", className: "oui-fig-big" }, formatValue(series[0].values[0])),
      h("text", { x: cx, y: cy + 92, textAnchor: "middle", className: "oui-fig-tick" }, series[0].name)),
    ranges.length > 1 ? h(Legend, { items: arcs.map(a => ({ name: a.band.label, color: a.fill })) }) : null);
}

function Radar({ labels, series, title }) {
  const cx = W / 2, cy = 215, R = 160, n = labels.length;
  const ticks = figureTicks(0, Math.max(...series.flatMap(s => s.values), 1e-12));
  const max = ticks[ticks.length - 1];
  const at = (i, v) => { const a = -Math.PI / 2 + (2 * Math.PI * i) / n; const rad = (v / max) * R; return [cx + rad * Math.cos(a), cy + rad * Math.sin(a)]; };
  const ring = v => labels.map((_, i) => at(i, v).join(",")).join(" ");
  const tint = ["var(--oui-f1)", "var(--oui-f4)", "var(--oui-f3)", "var(--oui-f2)"];
  return h(React.Fragment, null,
    h(Frame, { height: 430, label: title },
      ticks.slice(1).map(t => h("polygon", { key: t, points: ring(t), className: "oui-fig-web" })),
      labels.map((_, i) => { const [x, y] = at(i, max); return h("line", { key: i, x1: cx, y1: cy, x2: x, y2: y, className: "oui-fig-web" }); }),
      [...series].reverse().map((s, rk) => { const k = series.length - 1 - rk; return h("g", { key: k },
        h("polygon", { points: s.values.map((v, i) => at(i, v).join(",")).join(" "), className: "oui-fig-area", style: { fill: tint[k % 4], stroke: tint[k % 4] } }),
        s.values.map((v, i) => { const [x, y] = at(i, v); return h("circle", { key: i, cx: x, cy: y, r: 4.5, style: { fill: tint[k % 4] } }, h("title", null, `${s.name} · ${labels[i]}: ${v}`)); })); }),
      labels.map((label, i) => { const [x, y] = at(i, max * 1.16); return h("text", { key: i, x, y: y + 4, textAnchor: Math.abs(x - cx) < 8 ? "middle" : x > cx ? "start" : "end", className: "oui-fig-tick" }, label); })),
    h(Legend, { items: series.map((s, k) => ({ name: s.name, color: tint[k % 4] })) }));
}

function Bump({ labels, series, title }) {
  const n = series.length, left = 56, right = 110, top = 24, step = 52, H = top + step * (n - 1) + 54;
  const x = i => left + ((W - left - right) * i) / Math.max(1, labels.length - 1);
  const y = rank => top + (rank - 1) * step;
  const curve = values => values.reduce((d, v, i) => {
    if (!i) return `M${x(0)},${y(v)}`;
    const mx = (x(i - 1) + x(i)) / 2;
    return `${d} C${mx},${y(values[i - 1])} ${mx},${y(v)} ${x(i)},${y(v)}`;
  }, "");
  return h(Frame, { height: H, label: title },
    [...Array(n).keys()].map(k => h("text", { key: `r${k}`, x: left - 26, y: y(k + 1) + 5, textAnchor: "end", className: "oui-fig-tick" }, `#${k + 1}`)),
    series.map((s, k) => h("g", { key: k },
      h("path", { d: curve(s.values), className: "oui-fig-bump", style: { stroke: color(k) } }),
      s.values.map((v, i) => h("circle", { key: i, cx: x(i), cy: y(v), r: 7, className: "oui-fig-bumpdot", style: { fill: color(k) } }, h("title", null, `${s.name} · ${labels[i]}: #${v}`))),
      h("text", { x: x(labels.length - 1) + 22, y: y(s.values[s.values.length - 1]) + 5, className: "oui-fig-label is-strong" }, s.name))),
    xLabels(labels, x, H - 10, 4));
}

function Stacked({ labels, series, title }) {
  return h(React.Fragment, null,
    h("div", { className: "oui-fig-stack" }, labels.map((label, r) => {
      const total = series.reduce((sum, s) => sum + s.values[r], 0);
      return h("div", { key: r, className: "oui-fig-stackrow" },
        h("span", { className: "oui-fig-stacklabel" }, label),
        h("span", { className: "oui-fig-stackbar" }, series.map((s, k) => {
          const share = total ? s.values[r] / total : 0;
          const fill = ramp(series.length > 1 ? k / (series.length - 1) : 0.5);
          return share > 0 ? h("span", { key: k, title: `${s.name}: ${s.values[r]}`, style: { width: `${share * 100}%`, background: fill, color: k / Math.max(1, series.length - 1) > 0.6 ? "#101113" : "#fff" } }, share >= 0.16 ? pct(s.values[r], total) : "") : null;
        })));
    })),
    h(Legend, { items: series.map((s, k) => ({ name: s.name, color: ramp(series.length > 1 ? k / (series.length - 1) : 0.5) })) }));
}

function Sankey({ labels, links, title }) {
  const H = 360, x0 = 160, x1 = W - 176, nodeW = 12;
  const { nodes, links: bands } = sankeyLayout(labels.length, links, { top: 20, height: H - 40, gap: 22 });
  const leftIds = nodes.filter(n => n?.side === "left").map(n => n.i);
  const tone = i => (nodes[i].side === "left" ? color(leftIds.indexOf(i)) : "var(--oui-f4)");
  return h(Frame, { height: H, label: title },
    bands.map((b, k) => {
      const sx = x0 + nodeW, tx = x1, mx = (sx + tx) / 2;
      return h("path", { key: k, className: "oui-fig-flow", style: { fill: tone(b.from) },
        d: `M${sx},${b.y0} C${mx},${b.y0} ${mx},${b.y1} ${tx},${b.y1} L${tx},${b.y1 + b.h1} C${mx},${b.y1 + b.h1} ${mx},${b.y0 + b.h0} ${sx},${b.y0 + b.h0} Z` },
      h("title", null, `${labels[b.from]} → ${labels[b.to]}: ${b.value}`));
    }),
    nodes.filter(Boolean).map(n => {
      const left = n.side === "left";
      const nx = left ? x0 : x1;
      return h("g", { key: n.i },
        h("rect", { x: nx, y: n.y, width: nodeW, height: Math.max(2, n.h), rx: 4, style: { fill: tone(n.i) } }),
        h("text", { x: left ? nx - 12 : nx + nodeW + 12, y: n.y + n.h / 2 - 2, textAnchor: left ? "end" : "start", className: "oui-fig-label is-strong" }, labels[n.i]),
        h("text", { x: left ? nx - 12 : nx + nodeW + 12, y: n.y + n.h / 2 + 16, textAnchor: left ? "end" : "start", className: "oui-fig-tick" }, pct(n.share, 1)));
    }));
}

function Ridgeline({ labels, series, title }) {
  const left = 64, right = 16, spacing = 32, amp = 64, top = amp + 6, H = top + spacing * (series.length - 1) + 40;
  const max = Math.max(...series.flatMap(s => s.values), 1e-12);
  const x = i => left + ((W - left - right) * i) / Math.max(1, labels.length - 1);
  return h(Frame, { height: H, label: title },
    series.map((s, r) => {
      const base = top + r * spacing;
      const pts = s.values.map((v, i) => [x(i), base - (v / max) * amp]);
      const line = smoothPath(pts);
      return h("g", { key: r },
        h("path", { d: `${line} L${x(labels.length - 1)},${base} L${x(0)},${base} Z`, style: { fill: shade(0.18 + (0.3 * r) / Math.max(1, series.length - 1)) } }),
        h("path", { d: line, className: "oui-fig-ridge" }),
        h("text", { x: left - 12, y: base + 4, textAnchor: "end", className: "oui-fig-tick" }, s.name.slice(0, 8)));
    }),
    xLabels(labels, x, H - 8, 6));
}

function Rose({ labels, series, title }) {
  const values = series[0].values;
  const cx = W / 2, cy = 230, R = 178, inner = 14, n = labels.length;
  const max = Math.max(...values, 1e-12);
  const step = (2 * Math.PI) / n;
  const pt = (a, rad) => `${cx + rad * Math.cos(a)},${cy + rad * Math.sin(a)}`;
  return h(Frame, { height: 470, label: title },
    [0.25, 0.5, 0.75, 1].map(f => h("circle", { key: f, cx, cy, r: inner + (R - inner) * f, className: "oui-fig-web", style: { fill: "none" } })),
    values.map((v, i) => {
      const a0 = -Math.PI / 2 - step / 2 + i * step + 0.02, a1 = a0 + step - 0.04;
      const rad = inner + Math.sqrt(v / max) * (R - inner);
      return h("path", { key: i, d: `M${pt(a0, inner)} L${pt(a0, rad)} A${rad},${rad} 0 0 1 ${pt(a1, rad)} L${pt(a1, inner)} Z`, style: { fill: shade(0.35 + 0.65 * (v / max)) } }, h("title", null, `${labels[i]}: ${v}`));
    }),
    labels.map((label, i) => { const a = -Math.PI / 2 + i * step; const lx = cx + (R + 26) * Math.cos(a), ly = cy + (R + 26) * Math.sin(a); return h("text", { key: i, x: lx, y: ly + 4, textAnchor: Math.abs(lx - cx) < 8 ? "middle" : lx > cx ? "start" : "end", className: "oui-fig-tick" }, label); }));
}

const RENDER = { columns: Columns, lollipop: Lollipop, waterfall: Waterfall, treemap: Treemap, waffle: Waffle, heatmap: Heatmap, gauge: Gauge, radar: Radar, bump: Bump, stacked: Stacked, sankey: Sankey, ridgeline: Ridgeline, rose: Rose, lines: Lines };

export const Figure = defineComponent({
  ...catalogByName.get("Figure"),
  component: ({ props }) => {
    const draw = RENDER[props.kind];
    const ready = draw && Array.isArray(props.labels) && Array.isArray(props.series);
    return h("figure", { className: "oui-figure" },
      h("h3", null, props.title),
      ready ? h(draw, { ...props, links: props.links ?? [] }) : null,
      h("figcaption", null, props.caption));
  },
});

export const Checklist = defineComponent({
  ...catalogByName.get("Checklist"),
  component: ({ props }) => {
    const groups = props.groups ?? [];
    const items = groups.flatMap(g => g.items);
    const done = items.filter(item => item.state === "done").length;
    const mark = state => h("span", { className: `oui-check is-${state}`, "aria-hidden": true }, state === "done" ? "✓" : "");
    return h("section", { className: "oui-checklist", "aria-label": props.title },
      h("header", null, h("span", { className: "oui-check-title" }, props.title), h("span", { className: "oui-check-count" }, `${done}/${items.length}`)),
      groups.map((group, g) => {
        const groupDone = group.items.filter(item => item.state === "done").length;
        return h("div", { key: g, className: "oui-check-group" },
          h("div", { className: "oui-check-grouphead" },
            h("span", { className: "oui-check-ring", style: { "--progress": `${(groupDone / group.items.length) * 360}deg` } }),
            h("span", { className: "oui-check-grouptitle" }, group.title),
            h("span", { className: "oui-check-count" }, `${groupDone}/${group.items.length}`)),
          h("ul", null, group.items.map((item, i) => h("li", { key: i, className: `is-${item.state}` }, mark(item.state), h("span", null, item.text)))));
      }));
  },
});

export const figureStyle = `.oui-figure{display:grid;gap:12px;--oui-f1:var(--zeron-accent);--oui-f2:color-mix(in srgb,var(--zeron-accent) 45%,#fff);--oui-f3:color-mix(in srgb,var(--zeron-accent) 50%,var(--zeron-surface));--oui-f4:var(--zeron-muted);--oui-f5:color-mix(in srgb,var(--zeron-accent) 20%,#fff);--oui-f6:color-mix(in srgb,var(--zeron-muted) 50%,var(--zeron-surface))}.oui-figure h3{margin:0}.oui-figure figcaption{font-size:12px;color:var(--zeron-muted)}.oui-figure .oui-fig-svg{max-height:480px;overflow:visible}.oui-fig-grid{stroke:var(--zeron-border);stroke-width:1}.oui-fig-zero{stroke:var(--zeron-muted);stroke-width:1}.oui-fig-ref{stroke:var(--zeron-muted);stroke-width:1.5;stroke-dasharray:3 4}.oui-fig-connector{stroke:var(--zeron-muted);stroke-width:1.5;stroke-dasharray:2 4}.oui-fig-tick{fill:var(--zeron-muted);font-size:12px;font-variant-numeric:tabular-nums}.oui-fig-label{fill:var(--zeron-muted);font-size:13px}.oui-fig-label.is-strong,.oui-fig-value.is-strong{fill:var(--zeron-text);font-weight:650}.oui-fig-value{fill:var(--zeron-muted);font-size:13px;font-variant-numeric:tabular-nums}.oui-fig-value.is-strong{font-size:15px}.oui-fig-big{fill:var(--zeron-text);font-size:46px;font-weight:700;font-variant-numeric:tabular-nums}.oui-fig-line{fill:none;stroke-width:2.5;stroke-linejoin:round;stroke-linecap:round}.oui-fig-endlabel{font-size:12px;font-weight:600}.oui-fig-stem{stroke:var(--zeron-muted);stroke-width:3;stroke-linecap:round}.oui-fig-stem.is-top{stroke:var(--zeron-accent)}.oui-fig-dot{fill:var(--zeron-accent);stroke:var(--zeron-surface);stroke-width:2}.oui-fig-tile{fill:var(--zeron-text);font-size:14px;font-weight:650}.oui-fig-tilesub{fill:var(--zeron-text);opacity:.7;font-size:13px;font-variant-numeric:tabular-nums}.oui-fig-tile.is-light,.oui-fig-tilesub.is-light{fill:#fff}.oui-fig-needle{fill:var(--zeron-text)}.oui-fig-web{fill:none;stroke:var(--zeron-border);stroke-width:1}.oui-fig-area{fill-opacity:.22;stroke-width:2.5}.oui-fig-bump{fill:none;stroke-width:5;stroke-linecap:round}.oui-fig-bumpdot{stroke:var(--zeron-surface);stroke-width:2.5}.oui-fig-flow{fill-opacity:.48}.oui-fig-ridge{fill:none;stroke:var(--zeron-accent);stroke-width:2}.oui-fig-legend{display:flex;flex-wrap:wrap;gap:6px 18px;font-size:13px;color:var(--zeron-muted)}.oui-fig-legend span{display:inline-flex;align-items:center;gap:7px}.oui-fig-legend i{width:12px;height:12px;border-radius:4px}.oui-fig-legend b{color:var(--zeron-text);font-weight:650}.oui-fig-scale{display:flex;align-items:center;gap:4px;font-size:12px;color:var(--zeron-muted)}.oui-fig-scale i{width:14px;height:14px;border-radius:4px}.oui-fig-stack{display:grid;gap:10px}.oui-fig-stackrow{display:grid;grid-template-columns:minmax(80px,22%) 1fr;align-items:center;gap:12px;font-size:13px}.oui-fig-stacklabel{font-weight:600}.oui-fig-stackbar{display:flex;height:30px;border-radius:5px;overflow:hidden;gap:2px}.oui-fig-stackbar span{display:flex;align-items:center;justify-content:center;font-size:12px;font-weight:600;color:#fff;min-width:0;overflow:hidden}.oui-checklist{display:grid;gap:14px;padding:4px 0}.oui-checklist header{display:flex;gap:12px;align-items:baseline;font-size:16px}.oui-check-title{font-weight:600}.oui-check-count{color:var(--zeron-muted);font-variant-numeric:tabular-nums;font-size:13px}.oui-check-group{display:grid;gap:8px}.oui-check-grouphead{display:grid;grid-template-columns:20px 1fr auto;align-items:center;gap:10px;font-size:15px}.oui-check-ring{width:16px;height:16px;border-radius:50%;background:conic-gradient(#6fcf97 var(--progress),var(--zeron-border) 0);-webkit-mask:radial-gradient(circle,transparent 5px,#000 6px);mask:radial-gradient(circle,transparent 5px,#000 6px)}.oui-checklist ul{list-style:none;margin:0;padding:0 0 0 30px;display:grid;gap:9px}.oui-checklist li{display:grid;grid-template-columns:22px 1fr;gap:10px;align-items:center;font:13px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--zeron-text)}.oui-checklist li.is-done span:last-child{color:var(--zeron-muted);text-decoration:line-through}.oui-check{width:18px;height:18px;border-radius:50%;border:1.5px solid var(--zeron-muted);display:inline-flex;align-items:center;justify-content:center;font-size:11px;font-weight:700}.oui-check.is-done{background:#6fcf97;border-color:#6fcf97;color:#101113}.oui-check.is-active{border-color:var(--zeron-accent);box-shadow:inset 0 0 0 3px var(--zeron-surface),inset 0 0 0 9px var(--zeron-accent)}`;
