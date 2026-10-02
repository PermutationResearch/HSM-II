import React, { useLayoutEffect, useRef, useState } from "react";
import { AbsoluteFill, Audio, Sequence, continueRender, delayRender, staticFile, useCurrentFrame } from "remotion";
import { GMONO, SANS } from "../v16/kit";
import BEATS from "./beats.json";

/**
 * Version XVII: "Struck objects." After Daniel White's cuelume film: every
 * Company OS action is a physical object built from stacked contour lines. A
 * clay dot drops and strikes it, the object flushes warm and settles, and one
 * synthesized struck sound plays (scripts/generate-company-os-v17-strikes.py,
 * driven by the same beats.json). Captions are real Company OS MCP tool names
 * (company_os_*) written as calls with simplified arguments. No voice.
 */

export const V17_FPS = BEATS.fps;
export const V17_DURATION_FRAMES = BEATS.end.total;

type V3 = [number, number, number];
type P2 = [number, number];
type Line = { pts: V3[]; closed: boolean; bright: number; heatAt: number; order: number; fill?: boolean; bias?: number };
type Model = { lines: Line[]; yaw: number; pitch: number; hits: V3[]; dy: number; k: number };

const BG = "#121110";
const BASE = [236, 232, 225];
const HOT = [222, 118, 80];
const CLAY = "#c96f4a";
const CX = 960;
const CY = 450;
const clamp01 = (v: number) => Math.max(0, Math.min(1, v));
const easeOut = (x: number) => 1 - (1 - clamp01(x)) ** 3;
const hash = (n: number) => { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };
const mixRgb = (a: number[], b: number[], k: number) => `rgb(${a.map((v, i) => Math.round(v + (b[i] - v) * k)).join(",")})`;

/* ------------------------------ geometry ------------------------------ */

function project([x, y, z]: V3, yaw: number, pitch: number, k = 1): V3 {
  const x1 = x * Math.cos(yaw) + z * Math.sin(yaw);
  const z1 = -x * Math.sin(yaw) + z * Math.cos(yaw);
  const y2 = y * Math.cos(pitch) + z1 * Math.sin(pitch);
  const z2 = -y * Math.sin(pitch) + z1 * Math.cos(pitch);
  const s = 1 / (1 - z2 / 3200);
  return [CX + x1 * s * k, CY + y2 * s * k, z2];
}
const rrect = (w: number, h: number, r: number, n = 10): P2[] => {
  const pts: P2[] = [];
  const corners: [number, number, number][] = [[w / 2 - r, -h / 2 + r, -Math.PI / 2], [w / 2 - r, h / 2 - r, 0], [-w / 2 + r, h / 2 - r, Math.PI / 2], [-w / 2 + r, -h / 2 + r, Math.PI]];
  for (const [cx, cy, a0] of corners) for (let i = 0; i <= n; i += 1) { const a = a0 + (i / n) * (Math.PI / 2); pts.push([cx + r * Math.cos(a), cy + r * Math.sin(a)]); }
  return pts;
};
const circle = (r: number, n = 64, cx = 0, cy = 0): P2[] => Array.from({ length: n }, (_, i) => [cx + r * Math.cos((i / n) * Math.PI * 2), cy + r * Math.sin((i / n) * Math.PI * 2)] as P2);
const arc = (cx: number, cy: number, r: number, a0: number, a1: number, n = 24): P2[] => Array.from({ length: n + 1 }, (_, i) => { const a = a0 + ((a1 - a0) * i) / n; return [cx + r * Math.cos(a), cy + r * Math.sin(a)] as P2; });
const shift = (pts: P2[], du: number, dv: number): P2[] => pts.map(([u, v]) => [u + du, v + dv]);
/** A shape standing upright facing the viewer, at depth d. */
const wall = (pts: P2[], d: number): V3[] => pts.map(([u, v]) => [u, v, d]);
/** A shape lying flat at height h, scaled about its centre. */
const ground = (pts: P2[], h: number, s = 1, du = 0, dv = 0): V3[] => pts.map(([u, v]) => [u * s + du, -h, v * s + dv]);
/** The first fraction p (by length) of an open polyline. */
function partial(pts: P2[], p: number): P2[] {
  if (p <= 0) return [];
  const seg = pts.slice(1).map((q, i) => Math.hypot(q[0] - pts[i][0], q[1] - pts[i][1]));
  let left = seg.reduce((a, b) => a + b, 0) * clamp01(p);
  const out: P2[] = [pts[0]];
  for (let i = 0; i < seg.length && left > 0; i += 1) {
    const k = Math.min(1, left / seg[i]);
    out.push([pts[i][0] + (pts[i + 1][0] - pts[i][0]) * k, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * k]);
    left -= seg[i];
  }
  return out;
}
const spring = (ts: number, tau: number, period: number) => (ts < 0 ? 0 : Math.exp(-ts / tau) * Math.cos(ts / period));

/* ------------------------------ the objects ------------------------------ */

function request(ts: number, t: number): Model {
  const n = 14, lines: Line[] = [];
  const body = rrect(400, 260, 20);
  for (let k = 0; k < n; k += 1) lines.push({ pts: wall(body, (k - (n - 1) / 2) * 4), closed: true, bright: k / (n - 1), heatAt: (n - 1 - k) * 0.8, fill: true, order: k });
  const front = ((n - 1) / 2) * 4;
  lines.push({ pts: wall([[-186, -122], [0, 22], [186, -122]], front), closed: false, bright: 1, heatAt: 0, order: n, bias: 1 });
  lines.push({ pts: wall(circle(18, 40, 0, 22), front), closed: true, bright: 1, heatAt: 2, order: n, bias: 2, fill: true });
  return { lines, yaw: 0.5 * Math.sin(t / 110) - 0.2, pitch: 0.14, hits: [[0, -130, front]], dy: 20 + (ts > 0 ? 16 * Math.exp(-ts / 12) * Math.sin(ts / 3.5) : 0), k: 1.6 };
}

function task(ts: number, t: number): Model {
  const n = 18, lines: Line[] = [];
  const sp = 7 * (1 - 0.4 * spring(ts, 9, 4.5));
  const base = rrect(330, 330, 48);
  for (let k = 0; k < n; k += 1) lines.push({ pts: ground(base, k * sp, 1 - 0.17 * (k / (n - 1)) ** 1.4), closed: true, bright: k / (n - 1), heatAt: (n - 1 - k) * 0.7, order: k });
  const top = (n - 1) * sp;
  const detail = (pts: P2[], closed: boolean, heatAt: number) => lines.push({ pts: ground(pts, top), closed, bright: 1, heatAt, order: n, bias: 1 });
  detail(rrect(56, 56, 12, 6).map(([u, v]) => [u - 80, v - 56] as P2), true, 0);
  detail(rrect(56, 56, 12, 6).map(([u, v]) => [u - 80, v + 44] as P2), true, 4);
  detail([[-30, -66], [96, -66]], false, 2);
  detail([[-30, -44], [50, -44]], false, 3);
  detail([[-30, 34], [84, 34]], false, 5);
  detail([[-30, 56], [30, 56]], false, 6);
  const check = partial([[-96, -58], [-84, -44], [-60, -72]], (ts - 14) / 14);
  if (check.length > 1) detail(check, false, 14);
  return { lines, yaw: 0.72 + 0.25 * Math.sin(t / 140), pitch: 0.62, hits: [[-80, -top, -56]], dy: 70, k: 1.55 };
}

function limit(ts: number, t: number): Model {
  const lift = ts < 0 ? 46 : ts < 5 ? 46 * (1 - ts / 5) : 7 * Math.exp(-(ts - 5) / 8) * Math.abs(Math.sin((ts - 5) / 3));
  const n = 12, lines: Line[] = [];
  const OY = 40;
  const body = shift(rrect(300, 230, 34), 0, 60 + OY);
  const C = -150 - lift + OY, L = -40 - lift + OY;
  const shackle: P2[] = [[-92, L], ...arc(0, C, 92, Math.PI, Math.PI * 2), [92, L], [62, L], ...arc(0, C, 62, Math.PI * 2, Math.PI), [-62, L]];
  for (let k = 0; k < n; k += 1) {
    const d = (k - (n - 1) / 2) * 5;
    lines.push({ pts: wall(body, d), closed: true, bright: k / (n - 1), heatAt: 3 + (n - 1 - k) * 0.6, fill: true, order: k });
    if (k >= 3 && k <= 8) lines.push({ pts: wall(shackle, d), closed: true, bright: k / (n - 1), heatAt: (8 - k) * 0.5, fill: true, order: k, bias: -0.5 });
  }
  const front = ((n - 1) / 2) * 5;
  lines.push({ pts: wall(circle(18, 32, 0, 40 + OY), front), closed: true, bright: 1, heatAt: 5, order: n, bias: 1, fill: true });
  lines.push({ pts: wall(shift(rrect(12, 40, 6, 4), 0, 74 + OY), front), closed: true, bright: 1, heatAt: 5, order: n, bias: 1.5, fill: true });
  return { lines, yaw: 0.4 * Math.sin(t / 120) + 0.25, pitch: 0.1, hits: [[0, -150 - 46 + OY - 92, 0]], dy: 10, k: 1.12 };
}

function approve(ts: number, t: number): Model {
  const n = 16, lines: Line[] = [];
  const sp = 6 * (1 - 0.6 * spring(ts, 8, 4));
  const base = rrect(480, 180, 90, 14);
  for (let k = 0; k < n; k += 1) lines.push({ pts: ground(base, k * sp, 1 - 0.1 * (k / (n - 1)) ** 1.4), closed: true, bright: k / (n - 1), heatAt: (n - 1 - k) * 0.7, order: k });
  const top = (n - 1) * sp;
  const check = partial([[-54, 0], [-14, 34], [60, -38]], (ts - 6) / 16);
  if (check.length > 1) lines.push({ pts: ground(check, top), closed: false, bright: 1, heatAt: 6, order: n, bias: 1 });
  return { lines, yaw: 0.5 + 0.2 * Math.sin(t / 150), pitch: 0.66, hits: [[0, -top, 0]], dy: 50, k: 1.5 };
}

const SLIP: P2[] = [[-210, -62], [190, -62], ...Array.from({ length: 11 }, (_, i) => [190 + (i % 2) * 20, -62 + i * 12.4] as P2), [-210, 62]];
const SLIPS = [{ h: 0, du: 70, dv: 70 }, { h: 44, du: 0, dv: 0 }, { h: 88, du: -70, dv: -70 }];
function receipt(ts: number, t: number): Model {
  const hits = BEATS.beats[4].hits;
  const slide = 190 * easeOut((ts - 40) / 45);
  const lines: Line[] = [];
  SLIPS.forEach(({ h, du, dv }, j) => {
    const heatAt = hits[2 - j];
    for (let k = 0; k < 5; k += 1) lines.push({ pts: ground(SLIP, h + k * 3, 1, du + (j === 2 ? slide : 0), dv), closed: true, bright: 0.45 + 0.55 * (k / 4), heatAt, fill: true, order: j * 5 + k });
  });
  const tops: V3[] = [2, 1, 0].map((j) => [SLIPS[j].du, -(SLIPS[j].h + 12), SLIPS[j].dv]);
  return { lines, yaw: 0.5 + 0.15 * Math.sin(t / 130), pitch: 0.55, hits: tops, dy: 40, k: 1.5 };
}

function replay(ts: number, t: number): Model {
  const N = BEATS.ringCount, R = 210, r = 60;
  const spinAt = (f: number, s: number) => 0.0035 * f - (s > 0 ? 0.9 * (1 - Math.exp(-s / 25)) : 0);
  const spin = spinAt(t, ts);
  const spinStrike = spinAt(BEATS.strike, 0);
  let front = 0;
  for (let j = 1; j < N; j += 1) if (Math.sin((2 * Math.PI * j) / N + spinStrike) > Math.sin((2 * Math.PI * front) / N + spinStrike)) front = j;
  const lines: Line[] = [];
  for (let j = 0; j < N; j += 1) {
    const a = (2 * Math.PI * j) / N + spin;
    const pts: V3[] = Array.from({ length: 40 }, (_, i) => { const p = (i / 40) * Math.PI * 2; return [(R + r * Math.cos(p)) * Math.cos(a), -r * Math.sin(p), (R + r * Math.cos(p)) * Math.sin(a)]; });
    lines.push({ pts, closed: true, bright: (Math.sin(a) + 1) / 2, heatAt: ((j - front + N) % N) * BEATS.ringGap, order: j });
  }
  const af = (2 * Math.PI * front) / N + spinStrike;
  return { lines, yaw: 0, pitch: 0.5, hits: [[R * Math.cos(af), -r, R * Math.sin(af)]], dy: 20, k: 1.45 };
}

function memory(ts: number, t: number): Model {
  const n = 26, R = 215, lines: Line[] = [];
  for (let k = 0; k < n; k += 1) {
    const u = -1.36 + (2.72 * k) / (n - 1);
    const wobble = ts > 0 ? 0.07 * Math.exp(-ts / 22) * Math.sin(ts / 3.4 - (n - 1 - k) * 0.45) : 0;
    lines.push({ pts: ground(circle(R * Math.cos(u) * (1 + wobble), 72), R * Math.sin(u)), closed: true, bright: 0.55 + 0.45 * (k / (n - 1)), heatAt: (n - 1 - k) * 1.1, order: k });
  }
  return { lines, yaw: 0, pitch: 0.3 + 0.05 * Math.sin(t / 70), hits: [[0, -R * Math.sin(1.36), 0]], dy: 20, k: 1.3 };
}

const BUILD: Record<string, (ts: number, t: number) => Model> = { request, task, limit, approve, receipt, replay, memory };

/* ------------------------------ rendering ------------------------------ */

const heatOf = (ts: number, at: number) => (ts >= at ? Math.exp(-(ts - at) / 30) : 0);

const Render: React.FC<{ model: Model; ts: number; build: number; scatter: number }> = ({ model, ts, build, scatter }) => {
  const maxOrder = Math.max(...model.lines.map((line) => line.order));
  const drawn = model.lines.map((line, i) => {
    const pts = line.pts.map((p) => project(p, model.yaw, model.pitch, model.k));
    const z = pts.reduce((a, p) => a + p[2], 0) / pts.length + (line.bias ?? 0);
    return { line, pts, z, i };
  }).sort((a, b) => a.z - b.z);
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      {drawn.map(({ line, pts, i }) => {
        const vis = clamp01(build * (maxOrder + 8) - line.order);
        if (vis <= 0) return null;
        const heat = heatOf(ts, line.heatAt);
        const sx = (hash(i) * 2 - 1) * 90 * scatter, sy = (hash(i + 7) * 2 - 1) * 60 * scatter + model.dy * model.k;
        const d = pts.map((p, j) => `${j ? "L" : "M"}${(p[0] + sx).toFixed(1)},${(p[1] + sy).toFixed(1)}`).join("") + (line.closed ? "Z" : "");
        const bright = 0.3 + 0.7 * line.bright;
        return (
          <path key={i} d={d} fill={line.fill ? BG : "none"} stroke={mixRgb(BASE, HOT, heat)} strokeOpacity={Math.min(1, bright + heat) * vis * (1 - scatter)}
            fillOpacity={vis * (1 - scatter)} strokeWidth={1.5 + heat * 0.9} strokeLinejoin="round" strokeLinecap="round" />
        );
      })}
    </svg>
  );
};

/** The clay dot: falls onto the first hit, hops between hits, bounces off the last. */
const Dot: React.FC<{ targets: { x: number; y: number }[]; hits: number[]; ts: number; settle?: boolean }> = ({ targets, hits, ts, settle }) => {
  const first = hits[0], last = hits[hits.length - 1];
  let x: number, y: number, opacity = 1, squash = 0;
  if (ts < first - 16) return null;
  if (ts <= first) {
    const p = (ts - (first - 16)) / 16;
    x = targets[0].x; y = targets[0].y - 520 * (1 - p * p);
  } else if (ts <= last) {
    let i = 0;
    while (i < hits.length - 1 && ts > hits[i + 1]) i += 1;
    const a = targets[i], b = targets[i + 1], q = (ts - hits[i]) / (hits[i + 1] - hits[i]);
    x = a.x + (b.x - a.x) * q; y = a.y + (b.y - a.y) * q - 36 * 4 * q * (1 - q);
  } else if (settle) {
    x = targets[targets.length - 1].x; y = targets[targets.length - 1].y;
  } else {
    const q = (ts - last) / 18;
    if (q > 1) return null;
    x = targets[targets.length - 1].x + q * 30; y = targets[targets.length - 1].y - 44 * 4 * q * (1 - q) * 1.2; opacity = 1 - q;
  }
  for (const h of hits) if (ts >= h && ts < h + 4) squash = 1 - (ts - h) / 4;
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      <ellipse cx={x} cy={y - 11 + squash * 3} rx={11 + squash * 4} ry={11 - squash * 4} fill={CLAY} opacity={opacity} />
    </svg>
  );
};

const Caption: React.FC<{ fn: string; arg: string; f: number }> = ({ fn, arg, f }) => {
  const parts: [string, string][] = [["company_os.", "#6f6a62"], [fn, "#ebe7df"], ["(", "#8a8478"], [arg, "#ffffff"], [")", "#8a8478"]];
  const total = parts.reduce((a, [s]) => a + s.length, 0);
  const shown = Math.floor(clamp01((f - 4) / (total * 1.1)) * total);
  const exit = clamp01((f - 178) / 16);
  const mark = easeOut((f - BEATS.strike) / 12);
  let seen = 0;
  return (
    <div style={{ position: "absolute", left: 0, right: 0, top: 860, textAlign: "center", fontFamily: GMONO, fontSize: 54, letterSpacing: "-0.01em", opacity: 1 - exit, transform: `translateY(${exit * 26}px)`, whiteSpace: "pre" }}>
      {parts.map(([text, color], pi) => {
        const start = seen;
        seen += text.length;
        const chars = text.split("").map((ch, ci) => (
          <span key={ci} style={{ position: "relative", visibility: start + ci < shown ? "visible" : "hidden" }}>
            {start + ci === shown && f >= 4 ? <span style={{ position: "absolute", left: 0, top: 6, width: 4, height: 52, background: "#ebe7df", visibility: "visible" }} /> : null}
            {ch}
          </span>
        ));
        return (
          <span key={pi} style={{ color, position: "relative" }}>
            {pi === 3 ? <span style={{ position: "absolute", left: -6, right: -6, top: "8%", bottom: "4%", borderRadius: 6, background: "rgba(201,111,74,.5)", transformOrigin: "0 50%", transform: `scaleX(${mark})` }} /> : null}
            <span style={{ position: "relative" }}>{chars}</span>
          </span>
        );
      })}
    </div>
  );
};

const Beat: React.FC<{ index: number }> = ({ index }) => {
  const f = useCurrentFrame();
  const spec = BEATS.beats[index];
  const build = BUILD[spec.id];
  const ts = f - BEATS.strike;
  const model = build(ts, f);
  const targets = spec.hits.map((h, i) => {
    const m = build(h, BEATS.strike + h);
    const [x, y] = project(m.hits[Math.min(i, m.hits.length - 1)], m.yaw, m.pitch, m.k);
    return { x, y: y + m.dy * m.k };
  });
  const scatter = easeOut((f - 180) / 20);
  return (
    <AbsoluteFill>
      <Render model={model} ts={ts} build={clamp01((f + 12) / 28)} scatter={scatter} />
      {scatter < 0.2 ? <Dot targets={targets} hits={spec.hits} ts={ts} /> : null}
      <Caption fn={spec.fn} arg={spec.arg} f={f} />
    </AbsoluteFill>
  );
};

/* ------------------------------ end: the wordmark ------------------------------ */

const WORD = "Company OS";
const SIZE = 210;
const BASELINE = 560;
const End: React.FC = () => {
  const f = useCurrentFrame();
  const ref = useRef<SVGTextElement>(null);
  const [handle] = useState(() => delayRender("measure the V17 wordmark"));
  const [letters, setLetters] = useState<{ x: number; right: number; top: number; index: number }[] | null>(null);
  useLayoutEffect(() => {
    document.fonts.ready.then(() => {
      const el = ref.current;
      if (el) {
        const found: { x: number; right: number; top: number; index: number }[] = [];
        for (let i = 0; i < WORD.length; i += 1) {
          if (WORD[i] === " ") continue;
          const box = el.getExtentOfChar(i);
          found.push({ x: box.x + box.width / 2, right: box.x + box.width, top: BASELINE - (/[A-Z]/.test(WORD[i]) ? 0.73 : 0.55) * SIZE, index: i });
        }
        setLetters(found);
      }
      continueRender(handle);
    });
  }, [handle]);
  const { firstHit, hitGap, settle, subline } = BEATS.end;
  const hits = letters ? letters.map((_, i) => firstHit + i * hitGap) : [];
  const heat = (charIndex: number) => {
    const i = letters?.findIndex((l) => l.index === charIndex) ?? -1;
    return i < 0 ? 0 : heatOf(f, hits[i]) * 0.9;
  };
  const LAYERS = 12;
  const tagline = "AI that works for your company.";
  const typed = Math.floor(clamp01((f - subline) / (tagline.length * 1.3)) * tagline.length);
  const lastLetter = letters?.[letters.length - 1];
  const settleTarget = lastLetter ? { x: lastLetter.right + 30, y: BASELINE } : null;
  return (
    <AbsoluteFill>
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        {Array.from({ length: LAYERS }, (_, n) => LAYERS - 1 - n).map((layer) => {
          const vis = clamp01((f - (LAYERS - 1 - layer) * 3) / 8);
          const bright = 0.25 + 0.75 * (1 - layer / (LAYERS - 1));
          return (
            <text key={layer} ref={layer === 0 ? ref : undefined} x={960 - 20} y={BASELINE} textAnchor="middle" fontFamily={SANS} fontWeight={600} fontSize={SIZE} letterSpacing="-0.02em"
              transform={`translate(${-layer * 1.5}, ${layer * 1.1})`} fill={layer === 0 ? BG : "none"} strokeWidth={1.3} strokeLinejoin="round" opacity={vis}>
              {WORD.split("").map((ch, i) => {
                const h = heat(i);
                return <tspan key={i} stroke={mixRgb(BASE, HOT, h)} strokeOpacity={Math.min(1, bright + h)}>{ch}</tspan>;
              })}
            </text>
          );
        })}
      </svg>
      {letters && settleTarget ? (
        <Dot targets={[...letters.map((l) => ({ x: l.x, y: l.top })), settleTarget]} hits={[...hits, settle]} ts={f} settle />
      ) : null}
      <div style={{ position: "absolute", left: 0, right: 0, top: 690, textAlign: "center", fontFamily: GMONO, fontSize: 32, color: "#8d877d", whiteSpace: "pre" }}>
        {tagline.split("").map((ch, i) => <span key={i} style={{ visibility: i < typed ? "visible" : "hidden" }}>{ch}</span>)}
      </div>
    </AbsoluteFill>
  );
};

/* ------------------------------ the film ------------------------------ */

export const CompanyOSV17: React.FC = () => (
  <AbsoluteFill style={{ background: BG }}>
    <Audio src={staticFile("company-os-v17/strikes.wav")} />
    {BEATS.beats.map((spec, i) => (
      <Sequence key={spec.id} from={i * BEATS.beat} durationInFrames={BEATS.beat}>
        <Beat index={i} />
      </Sequence>
    ))}
    <Sequence from={BEATS.end.start} durationInFrames={BEATS.end.total - BEATS.end.start}>
      <End />
    </Sequence>
  </AbsoluteFill>
);
