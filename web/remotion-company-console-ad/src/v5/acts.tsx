import React from "react";
import { Bot, Brain, Check, FileText, MessageCircle, RotateCcw, Sparkles, UserCheck } from "lucide-react";
import { Button, Card, Chip, Glyph, IconTile, Person, Pointer, Status, Step, typedText } from "../v3/kit";
import {
  EDGE_Y,
  EdgeWord,
  GEIST,
  GMONO,
  Grain,
  Grid,
  INK,
  L,
  LINE_Y,
  MATERIALS,
  PAPER,
  PEARL,
  Relief,
  SANS,
  SERIF,
  Vignette,
  q,
  snap,
} from "./kit";

type P = { t: number; g: number };

/* ============================== ACT I · materials ============================== */

export const ACT1_WORDS = [
  "Every", "piece", "of work", "starts", "somewhere.", "somewhere.",
  "Then", "it", "moves", "between", "people,", "tools,",
  "and agents.", "and agents.", "And", "quietly,", "it", "drifts.",
];

export const MaterialCut: React.FC<P & { index: number }> = ({ t, g, index }) => {
  // A word held across beats keeps the material it started on: one word, one background.
  let first = index;
  while (first > 0 && ACT1_WORDS[first - 1] === ACT1_WORDS[index]) first -= 1;
  const m = MATERIALS[first];
  const held = first !== index;
  const heldT = t + (index - first) * 12;
  const drift = ACT1_WORDS[index] === "drifts." ? Math.max(0, t - 2) * 0.9 : 0;
  return (
    <>
      <Relief m={m} id={`m${first}`} push={1 + g * 0.0011} />
      <EdgeWord text={ACT1_WORDS[index]} t={heldT} color={m.ink} enter={!held} blur={drift} />
      <Grain frame={g} />
      <Vignette strength={0.35} />
    </>
  );
};

/** Two beats: the word dissolves and the curved edge flattens into the line. */
export const Flatten: React.FC<P> = ({ t, g }) => {
  const k = q(t, 0, 22);
  const lineY = EDGE_Y + (LINE_Y - EDGE_Y) * q(t, 8, 16);
  return (
    <>
      <div style={{ position: "absolute", inset: 0, background: "#000" }} />
      <div style={{ position: "absolute", inset: 0, opacity: 1 - q(t, 4, 14) }}>
        <Relief m={MATERIALS[16]} id="flat" push={1 + g * 0.0011} flatten={k} fade={k} />
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: lineY - 1, height: 2, background: "#fff", opacity: q(t, 6, 10), boxShadow: "0 0 18px rgba(255,255,255,.6)" }} />
    </>
  );
};

/* ============================== ACT II · the line ============================== */

const NODES = [
  { x: 360, label: "TASK #482", sub: "Pay Northwind invoice" },
  { x: 620, label: "OWNER", sub: "Lena K." },
  { x: 880, label: "AGENT", sub: "Finance agent" },
  { x: 1140, label: "TOOLS", sub: "email · ledger" },
  { x: 1400, label: "APPROVAL", sub: "required" },
  { x: 1660, label: "RECEIPT", sub: "sha256 · 9c1e…4a" },
];

type Frame = { dark: boolean; zoom: number; focus: number; upto: number; pop?: number; approved?: boolean; pulse?: boolean; word?: string };

export const ACT2: Frame[] = [
  { dark: true, zoom: 1, focus: 960, upto: -1, pulse: true },
  { dark: true, zoom: 2.6, focus: 360, upto: 0, pop: 0 },
  { dark: false, zoom: 1.5, focus: 490, upto: 1, pop: 1 },
  { dark: true, zoom: 2.6, focus: 880, upto: 2, pop: 2 },
  { dark: false, zoom: 2.6, focus: 1140, upto: 3, pop: 3 },
  { dark: true, zoom: 1.7, focus: 1400, upto: 4, pop: 4 },
  { dark: false, zoom: 2.8, focus: 1400, upto: 4, approved: true },
  { dark: true, zoom: 2.6, focus: 1660, upto: 5, pop: 5, approved: true },
  { dark: true, zoom: 1, focus: 1010, upto: 5, pulse: true, approved: true },
  { dark: true, zoom: 1, focus: 1010, upto: 5, approved: true, word: "Owned." },
  { dark: false, zoom: 1, focus: 1010, upto: 5, approved: true, word: "Traced." },
  { dark: true, zoom: 1, focus: 1010, upto: 5, approved: true, word: "Kept." },
];

export const LineCut: React.FC<P & { frame: Frame }> = ({ t, frame }) => {
  const fg = frame.dark ? "#fff" : "#000";
  const dim = frame.dark ? "rgba(255,255,255,.45)" : "rgba(0,0,0,.45)";
  const zoom = frame.zoom * (1 + t * 0.004);
  const pulseX = frame.pulse ? 200 + ((t / 12) * 1560) : -100;
  return (
    <>
      <Grid dark={frame.dark} zoom={zoom} offsetX={frame.focus} />
      <div style={{ position: "absolute", left: 960, top: LINE_Y, width: 0, height: 0, transform: `scale(${zoom}) translateX(${-frame.focus}px)`, transformOrigin: "0 0" }}>
        <div style={{ position: "absolute", left: -2000, width: 6000, top: -1, height: 2, background: fg }} />
        {frame.pulse ? <div style={{ position: "absolute", left: pulseX - 80, width: 160, top: -2, height: 4, background: `linear-gradient(90deg, transparent, ${fg}, transparent)`, filter: "blur(1px)" }} /> : null}
        {NODES.map((node, index) => {
          if (index > frame.upto) return null;
          const popping = frame.pop === index;
          const s = popping ? 0.4 + 0.6 * q(t, 0, 5) + 0.25 * Math.sin(Math.PI * q(t, 0, 7)) : 1;
          const lit = frame.pulse ? pulseX > node.x - 40 : true;
          const isApproval = index === 4;
          const dot = isApproval ? (frame.approved ? "#4a9e5c" : "#d4a843") : fg;
          return (
            <div key={node.label} style={{ position: "absolute", left: node.x, top: 0 }}>
              <div style={{ position: "absolute", left: -10, top: -10, width: 20, height: 20, borderRadius: "50%", border: `2px solid ${fg}`, background: frame.dark ? "#000" : "#fff", transform: `scale(${s})` }}>
                <div style={{ position: "absolute", inset: 3, borderRadius: "50%", background: lit ? dot : "transparent" }} />
              </div>
              {frame.word ? null : (
                <div style={{ position: "absolute", left: -120, width: 240, bottom: 26, textAlign: "center", ...(popping ? snap(t, 1, 5, 8) : {}) }}>
                  <div style={{ fontFamily: GMONO, fontSize: 15, letterSpacing: "0.14em", color: dim }}>{node.label}</div>
                  <div style={{ marginTop: 4, fontFamily: GEIST, fontSize: 21, fontWeight: 500, color: fg, whiteSpace: "nowrap" }}>
                    {isApproval && frame.approved ? "approved · 14:14" : node.sub}
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
      {frame.word ? (
        <div style={{ position: "absolute", left: 0, right: 0, top: LINE_Y - 250, textAlign: "center", fontFamily: GEIST, fontSize: 200, fontWeight: 700, letterSpacing: "-0.06em", color: fg, ...snap(t, 0, 4, 30) }}>
          {frame.word}
        </div>
      ) : null}
      <div style={{ position: "absolute", left: 64, top: 56, fontFamily: GMONO, fontSize: 14, letterSpacing: "0.16em", color: dim }}>COMPANY OS · WORK RECORD</div>
      <div style={{ position: "absolute", right: 64, top: 56, fontFamily: GMONO, fontSize: 14, letterSpacing: "0.16em", color: dim }}>{`×${frame.zoom.toFixed(1)}`}</div>
    </>
  );
};

/** Many tasks rushing along the line: scale. */
export const Stream: React.FC<P & { dark: boolean; speed: number; index: number }> = ({ t, dark, speed, index }) => {
  const fg = dark ? "#fff" : "#000";
  const dim = dark ? "rgba(255,255,255,.5)" : "rgba(0,0,0,.5)";
  const offset = (index * 12 + t) * speed;
  const names = ["October payroll", "Renew insurance", "Vendor onboarding", "Customer refund", "Board deck", "Price update", "Hire: ops lead", "Q3 close", "Sales follow-up", "Contract review"];
  return (
    <>
      <Grid dark={dark} offsetX={offset} />
      <div style={{ position: "absolute", left: 0, right: 0, top: LINE_Y - 1, height: 2, background: fg }} />
      {Array.from({ length: 22 }, (_, i) => {
        const x = ((i * 300 - offset) % 6600 + 6600) % 6600 - 300;
        return (
          <div key={i} style={{ position: "absolute", left: x, top: LINE_Y, filter: `blur(${Math.min(2.5, speed / 45)}px)` }}>
            <div style={{ position: "absolute", left: -11, top: -11, width: 22, height: 22, borderRadius: "50%", border: `2px solid ${fg}`, background: dark ? "#000" : "#fff" }} />
            <div style={{ position: "absolute", left: -140, width: 280, bottom: 30, textAlign: "center", fontFamily: GMONO, fontSize: 17, letterSpacing: "0.12em", color: dim }}>{`TASK #${483 + i + index * 7}`}</div>
            <div style={{ position: "absolute", left: -140, width: 280, top: 26, textAlign: "center", fontFamily: GEIST, fontSize: 26, fontWeight: 500, color: fg, whiteSpace: "nowrap" }}>{names[(i + index) % names.length]}</div>
          </div>
        );
      })}
      <div style={{ position: "absolute", left: 64, top: 56, fontFamily: GMONO, fontSize: 14, letterSpacing: "0.16em", color: dim }}>EVERY TASK · EVERY TEAM</div>
    </>
  );
};

export const Flash: React.FC<{ t: number }> = ({ t }) => (
  <div style={{ position: "absolute", inset: 0, background: "#fff" }}>
    <div style={{ position: "absolute", left: 0, right: 0, top: LINE_Y - 1, height: 2, background: "#000", opacity: 1 - q(t, 0, 10) }} />
  </div>
);

/* ============================== ACT III · product macros ============================== */

const PearlBg: React.FC<{ t: number }> = ({ t }) => (
  <>
    <div style={{ position: "absolute", inset: 0, background: `radial-gradient(70% 60% at ${60 + Math.sin(t / 30) * 3}% 20%, #ffffff 0%, ${PEARL} 55%, #e9e9ee 100%)` }} />
    <div style={{ position: "absolute", left: 0, right: 0, top: LINE_Y, height: 1, background: "rgba(0,0,0,.06)" }} />
  </>
);

/** Shallow depth of field: a blurred copy under a sharp copy masked to a focus ellipse. */
const DepthOfField: React.FC<{ children: React.ReactNode; fx: number; fy: number; style?: React.CSSProperties }> = ({ children, fx, fy, style }) => (
  <div style={{ position: "absolute", inset: 0, ...style }}>
    <div style={{ position: "absolute", inset: 0, filter: "blur(7px)", opacity: 0.9 }}>{children}</div>
    <div style={{ position: "absolute", inset: 0, WebkitMaskImage: `radial-gradient(38% 34% at ${fx}% ${fy}%, #000 55%, transparent 100%)`, maskImage: `radial-gradient(38% 34% at ${fx}% ${fy}%, #000 55%, transparent 100%)` }}>{children}</div>
  </div>
);

const Super: React.FC<{ word: string; sub: string; t: number }> = ({ word, sub, t }) => (
  <div style={{ position: "absolute", left: 120, top: 700, zIndex: 5 }}>
    <div style={{ fontFamily: SANS, fontSize: 124, fontWeight: 600, letterSpacing: "-0.055em", color: INK, lineHeight: 1, ...snap(t, 0, 5, 24) }}>{word}</div>
    <div style={{ marginTop: 16, fontFamily: SANS, fontSize: 30, color: L.secondary, ...snap(t, 3, 6, 12) }}>{sub}</div>
  </div>
);

const Macro: React.FC<{ t: number; scale: number; x: number; y: number; rx?: number; ry?: number; children: React.ReactNode }> = ({ t, scale, x, y, rx = 8, ry = -14, children }) => (
  <div style={{ position: "absolute", inset: 0, perspective: 1600 }}>
    <div style={{ position: "absolute", left: x, top: y, transformOrigin: "0 0", transform: `rotateX(${rx}deg) rotateY(${ry + t * 0.25}deg) scale(${scale * (1 + t * 0.006)})` }}>{children}</div>
  </div>
);

export const MACROS = ["owned", "assisted", "approved", "recorded", "remembered", "answered", "recovered"] as const;

export const MacroCut: React.FC<{ t: number; kind: (typeof MACROS)[number] }> = ({ t, kind }) => {
  const copy: Record<(typeof MACROS)[number], [string, string]> = {
    owned: ["Owned.", "Every task has one owner."],
    assisted: ["Assisted.", "Agents do the legwork."],
    approved: ["Approved.", "People make the call."],
    recorded: ["Recorded.", "Every step, with its reason."],
    remembered: ["Remembered.", "What one task learns, the next one knows."],
    answered: ["Answered.", "Ask in plain words. Get the evidence."],
    recovered: ["Recovered.", "Anyone can pick it up."],
  };
  const [word, sub] = copy[kind];
  return (
    <>
      <PearlBg t={t} />
      <DepthOfField fx={kind === "answered" ? 50 : kind === "recorded" ? 64 : 62} fy={kind === "answered" ? 30 : 40}>
        {kind === "owned" ? (
          <Macro t={t} scale={1.9} x={820} y={140}>
            <Card style={{ position: "relative", width: 520, padding: "26px 28px" }}>
              <div style={{ fontFamily: SANS, fontSize: 13, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>TASK #482</div>
              <div style={{ marginTop: 8, fontFamily: SANS, fontSize: 28, fontWeight: 600, color: L.ink }}>Pay Northwind invoice</div>
              <div style={{ marginTop: 18, display: "flex", alignItems: "center", gap: 12, ...snap(t, 4, 6, 10) }}>
                <Person initials="LK" size={40} />
                <span style={{ fontFamily: SANS, fontSize: 20, color: L.ink }}>Lena K.</span>
                <span style={{ fontFamily: SANS, fontSize: 16, color: L.secondary }}>Owner</span>
              </div>
            </Card>
          </Macro>
        ) : null}
        {kind === "assisted" ? (
          <Macro t={t} scale={1.75} x={760} y={150}>
            <Card style={{ position: "relative", width: 560, padding: "22px 26px" }}>
              <div style={{ display: "flex", alignItems: "center", gap: 10 }}><Glyph icon={Bot} size={20} /><span style={{ fontFamily: SANS, fontSize: 19, fontWeight: 600, color: L.ink }}>Finance agent</span></div>
              {["Read the email", "Found PO-2291", "Invoice matches"].map((step, index) => (
                <div key={step} style={{ display: "flex", alignItems: "center", gap: 14, height: 56, borderTop: `1px solid ${L.border}`, marginTop: index ? 0 : 12 }}>
                  <Step t={t} start={index * 6 - 4} done={index * 6 + 1} size={26} />
                  <span style={{ fontFamily: SANS, fontSize: 22, color: L.ink }}>{step}</span>
                </div>
              ))}
            </Card>
          </Macro>
        ) : null}
        {kind === "approved" ? (
          <Macro t={t} scale={2.3} x={860} y={250} ry={-8}>
            <div style={{ position: "relative", width: 420 }}>
              {t < 11 ? <Button primary pressed={t >= 9 ? 1 : 0} style={{ height: 70, fontSize: 26, padding: "0 32px" }}><Glyph icon={UserCheck} size={24} color={PAPER} />Approve $4,200</Button> : (
                <Button primary style={{ height: 70, fontSize: 26, padding: "0 32px", boxShadow: "0 0 50px rgba(74,158,92,.45)" }}><Glyph icon={Check} size={24} color={PAPER} />Approved</Button>
              )}
              <Pointer t={t} x={150 + 60 * (1 - q(t, 0, 8))} y={50 + 60 * (1 - q(t, 0, 8))} show={1} clickAt={9} />
            </div>
          </Macro>
        ) : null}
        {kind === "recorded" ? (
          <Macro t={t} scale={1.7} x={780} y={120}>
            <Card style={{ position: "relative", width: 560, height: 330, overflow: "hidden", padding: "0 24px" }}>
              <div style={{ transform: `translateY(${-t * 5}px)` }}>
                {["09:12 · Invoice received", "09:13 · Matched to PO-2291", "09:13 · Approval requested", "14:14 · Lena K. approved", "14:15 · Payment scheduled", "14:15 · Task closed"].map((line) => (
                  <div key={line} style={{ display: "flex", alignItems: "center", gap: 12, height: 64, borderBottom: `1px solid ${L.border}` }}>
                    <Glyph icon={Check} size={18} />
                    <span style={{ fontFamily: SANS, fontSize: 21, color: L.ink }}>{line}</span>
                  </div>
                ))}
              </div>
            </Card>
          </Macro>
        ) : null}
        {kind === "remembered" ? (
          <Macro t={t} scale={1.8} x={780} y={170}>
            <Card style={{ position: "relative", width: 560, padding: "24px 26px" }}>
              <div style={{ fontFamily: SANS, fontSize: 13, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>TASK #519 · NEXT MONTH</div>
              <div style={{ marginTop: 8, fontFamily: SANS, fontSize: 26, fontWeight: 600, color: L.ink }}>Pay Northwind · November</div>
              <div style={{ marginTop: 16, height: 40, transform: `translate(${(1 - q(t, 2, 10)) * 260}px, ${(1 - q(t, 2, 10)) * -120}px)`, opacity: q(t, 0, 4) }}>
                <Chip icon={Brain} style={{ fontSize: 18, background: L.surface, borderColor: L.borderStrong }}>Context: net-30 terms</Chip>
              </div>
            </Card>
          </Macro>
        ) : null}
        {kind === "answered" ? (
          <Macro t={t} scale={1.45} x={700} y={170}>
            <div style={{ position: "relative", width: 620, display: "flex", flexDirection: "column", gap: 16 }}>
              <div style={{ alignSelf: "flex-end", padding: "14px 18px", borderRadius: "18px 18px 4px 18px", background: L.ink, color: PAPER, fontFamily: SANS, fontSize: 20 }}>What's holding up payroll?</div>
              <div style={{ display: "flex", gap: 12 }}>
                <IconTile icon={Sparkles} size={40} />
                <div>
                  <div style={{ fontFamily: SANS, fontSize: 22, color: L.ink, minHeight: 30 }}>{typedText("Two new hires need confirming.", t, 2, 3)}</div>
                  <div style={{ marginTop: 10, display: "flex", gap: 8, opacity: q(t, 13, 5) }}>
                    <Chip icon={FileText}>payroll-oct.xlsx</Chip>
                    <Chip icon={MessageCircle}>Omar D.</Chip>
                  </div>
                </div>
              </div>
            </div>
          </Macro>
        ) : null}
        {kind === "recovered" ? (
          <Macro t={t} scale={1.8} x={800} y={170}>
            <Card style={{ position: "relative", width: 540, padding: "24px 26px" }}>
              <div style={{ fontFamily: SANS, fontSize: 26, fontWeight: 600, color: L.ink }}>October payroll</div>
              <div style={{ marginTop: 16, display: "flex", alignItems: "center", gap: 12 }}>
                <Person initials={t < 8 ? "OD" : "SR"} size={38} faded={t < 8 ? q(t, 2, 6) : 0} />
                <span style={{ fontFamily: SANS, fontSize: 20, color: L.ink }}>{t < 8 ? "Omar D." : "Sam R. picked it up"}</span>
              </div>
              <div style={{ marginTop: 18, display: "flex", gap: 10, ...snap(t, 10, 6, 10) }}>
                <Button primary><Glyph icon={RotateCcw} size={16} color={PAPER} />Continue</Button>
                <Status color={L.ok}>Nothing lost</Status>
              </div>
            </Card>
          </Macro>
        ) : null}
      </DepthOfField>
      <Super word={word} sub={sub} t={t} />
    </>
  );
};

export const Hero: React.FC<{ t: number }> = ({ t }) => {
  const orbit = -20 + q(t, 0, 70) * 26;
  const window = (
    <div style={{ width: 1100, height: 600, borderRadius: 20, background: L.surface, border: `1px solid ${L.border}`, boxShadow: "0 50px 120px rgba(0,0,0,.18)", overflow: "hidden", fontFamily: SANS }}>
      <div style={{ height: 46, display: "flex", alignItems: "center", gap: 8, padding: "0 18px", background: L.paper, borderBottom: `1px solid ${L.border}` }}>
        {[0, 1, 2].map((dot) => <span key={dot} style={{ width: 11, height: 11, borderRadius: "50%", background: L.borderStrong }} />)}
        <span style={{ marginLeft: 12, fontSize: 15, color: L.secondary }}>Company OS · Task #482</span>
      </div>
      <div style={{ display: "flex", height: 554 }}>
        <div style={{ width: 200, borderRight: `1px solid ${L.border}`, padding: 18, display: "flex", flexDirection: "column", gap: 12, fontSize: 16, color: L.secondary }}>
          {["Inbox", "Tasks", "Agents", "Approvals", "Memory", "Receipts"].map((item, index) => <span key={item} style={{ color: index === 1 ? L.ink : L.secondary, fontWeight: index === 1 ? 600 : 400 }}>{item}</span>)}
        </div>
        <div style={{ flex: 1, padding: "26px 30px" }}>
          <div style={{ fontSize: 13, fontWeight: 600, letterSpacing: "0.08em", color: L.tertiary }}>TASK #482</div>
          <div style={{ marginTop: 6, fontSize: 32, fontWeight: 600, letterSpacing: "-0.03em", color: L.ink }}>Pay Northwind invoice</div>
          <div style={{ marginTop: 14, display: "flex", gap: 10 }}><Status color={L.ok}>Approved</Status><Status color={L.info}>Payment scheduled</Status></div>
          <div style={{ marginTop: 26, position: "relative", height: 2, background: L.border }}>
            {[0, 1, 2, 3, 4, 5].map((i) => <span key={i} style={{ position: "absolute", left: `${i * 19}%`, top: -7, width: 16, height: 16, borderRadius: "50%", background: L.ink }} />)}
          </div>
          <div style={{ marginTop: 26, display: "flex", flexDirection: "column", gap: 12, fontSize: 18, color: L.text }}>
            {["Invoice received · 09:12", "Matched to PO-2291 · 09:13", "Approved by Lena K. · 14:14", "Receipt issued · 14:15"].map((line) => <span key={line}>{line}</span>)}
          </div>
        </div>
      </div>
    </div>
  );
  return (
    <>
      <PearlBg t={t} />
      <div style={{ position: "absolute", inset: 0, perspective: 2200 }}>
        <div style={{ position: "absolute", left: 330, top: 230, transformStyle: "preserve-3d", transform: `rotateX(12deg) rotateY(${orbit}deg) scale(${1.08 + q(t, 0, 60) * 0.08})` }}>
          {window}
          <div style={{ position: "absolute", left: 0, top: 612, transform: "scaleY(-1)", opacity: 0.12, WebkitMaskImage: "linear-gradient(to top, #000, transparent 40%)", maskImage: "linear-gradient(to top, #000, transparent 40%)" }}>{window}</div>
        </div>
      </div>
      <div style={{ position: "absolute", left: 0, right: 0, top: 90, textAlign: "center", fontFamily: SANS, fontSize: 64, fontWeight: 600, letterSpacing: "-0.045em", color: INK, ...snap(t, 26, 8, 16) }}>
        All of it, in one place.
      </div>
    </>
  );
};

/* ============================== FINALE ============================== */

export const HorizonGlow: React.FC<{ rise: number; strength: number }> = ({ rise, strength }) => (
  <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
    <defs>
      <radialGradient id="v5-hz" cx="50%" cy="0%" r="75%">
        <stop offset="0" stopColor="#f6c08a" stopOpacity={0.95 * strength} />
        <stop offset="0.14" stopColor="#e2683b" stopOpacity={0.75 * strength} />
        <stop offset="0.38" stopColor="#557fa3" stopOpacity={0.4 * strength} />
        <stop offset="1" stopColor="#000" stopOpacity="0" />
      </radialGradient>
      <filter id="v5-hz-blur"><feGaussianBlur stdDeviation="20" /></filter>
    </defs>
    <rect width="1920" height="1080" fill="#050607" />
    <ellipse cx="960" cy={1540 - rise} rx="1560" ry="640" fill="url(#v5-hz)" filter="url(#v5-hz-blur)" />
    <ellipse cx="960" cy={1552 - rise} rx="1560" ry="640" fill="#050607" />
  </svg>
);

/** The line bends back into a horizon. */
/** Rim of the dark planet that HorizonGlow draws (cx 960, cy 1552 - rise, rx 1560, ry 640). */
function rimY(x: number, rise: number): number {
  const u = (x - 960) / 1560;
  return 1552 - rise - 640 * Math.sqrt(Math.max(0, 1 - u * u));
}

/** The flat line bends onto the horizon's rim, then settles into a faint rim light. */
export const Bend: React.FC<{ t: number }> = ({ t }) => {
  const k = q(t, 0, 40);
  const rise = k * 120;
  const points: string[] = [];
  for (let x = -60; x <= 1980; x += 30) {
    const y = LINE_Y + (rimY(x, rise) - LINE_Y) * k;
    points.push(`${x},${y.toFixed(1)}`);
  }
  const settle = q(t, 30, 20);
  return (
    <>
      <HorizonGlow rise={rise} strength={k} />
      <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
        <defs>
          <linearGradient id="bend-fade" x1="0" x2="1" y1="0" y2="0">
            <stop offset="0" stopColor="#fff" stopOpacity={0.15 + 0.85 * (1 - settle)} />
            <stop offset="0.5" stopColor="#fff" stopOpacity="1" />
            <stop offset="1" stopColor="#fff" stopOpacity={0.15 + 0.85 * (1 - settle)} />
          </linearGradient>
        </defs>
        <polyline points={points.join(" ")} stroke="url(#bend-fade)" strokeWidth={2 - settle} fill="none" opacity={1 - settle * 0.55} />
      </svg>
    </>
  );
};

export const EndCard: React.FC<{ t: number }> = ({ t }) => (
  <>
    <HorizonGlow rise={120 + t * 0.3} strength={1} />
    <Grain frame={t} opacity={0.05} />
    <div style={{ position: "absolute", left: 0, right: 0, top: 370, textAlign: "center", color: PAPER }}>
      <div style={{ display: "inline-flex", alignItems: "center", gap: 28, ...snap(t, 2, 14, 22) }}>
        <div style={{ width: 72, height: 72, borderRadius: 19, background: PAPER, transform: "rotate(-8deg)" }} />
        <span style={{ fontFamily: SERIF, fontSize: 176, lineHeight: 1 }}>Company OS</span>
      </div>
      <div style={{ marginTop: 30, fontFamily: SANS, fontSize: 34, letterSpacing: "-0.02em", ...snap(t, 20, 12, 12) }}>Your company's work, in one place.</div>
    </div>
  </>
);
