import React from "react";
import { interpolate, spring } from "remotion";
import type { LucideIcon } from "lucide-react";
import { loadFont as loadSerif } from "@remotion/google-fonts/InstrumentSerif";
import { loadFont as loadInter } from "@remotion/google-fonts/Inter";
import { loadFont as loadMono } from "@remotion/google-fonts/GeistMono";
import { quart } from "../keynote/kit";

/**
 * V3 design system: the Company Console's own light theme and type
 * (Instrument Serif display, Inter UI, Geist Mono). Text is always ink or
 * grey; emphasis is carried by italic serif, never by colour. Colour appears
 * only as small status dots.
 */

const serif = loadSerif("normal", { weights: ["400"], subsets: ["latin"] });
loadSerif("italic", { weights: ["400"], subsets: ["latin"] });
const inter = loadInter("normal", { weights: ["400", "500", "600"], subsets: ["latin"] });
const mono = loadMono("normal", { weights: ["400"], subsets: ["latin"] });

export const SERIF = `${serif.fontFamily}, Georgia, serif`;
export const SANS = `${inter.fontFamily}, -apple-system, 'Helvetica Neue', Arial, sans-serif`;
export const MONO = `${mono.fontFamily}, 'SF Mono', Menlo, monospace`;

/** Console light tokens (web/company-console/app/globals.css). */
export const L = {
  paper: "#f6f6f3",
  surface: "#ffffff",
  raised: "#f3f1ec",
  border: "#e3e0d8",
  borderStrong: "#c6c2b8",
  ink: "#11100d",
  text: "#1b1a17",
  secondary: "#666257",
  tertiary: "#8a857a",
  // status dots only, never text
  ok: "#4a9e5c",
  wait: "#d4a843",
  alert: "#d71921",
  info: "#2f6fdb",
} as const;

export const SHADOW = "0 1px 2px rgba(17,16,13,.05), 0 18px 48px rgba(17,16,13,.09)";

export function e(t: number, delay: number, length = 18): number {
  return interpolate(t, [delay, delay + length], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: quart });
}

export function lift(t: number, fps: number, delay: number, distance = 24): React.CSSProperties {
  const k = t < delay ? 0 : spring({ frame: t - delay, fps, config: { damping: 26, stiffness: 110, mass: 0.9 } });
  const blur = Math.max(0, 1 - k) * 8;
  return {
    opacity: Math.min(1, Math.max(0, k)),
    transform: `translate3d(0, ${(1 - k) * distance}px, 0)`,
    filter: blur > 0.3 ? `blur(${blur}px)` : undefined,
  };
}

export function typedText(text: string, t: number, start: number, cps = 1.6): string {
  return text.slice(0, Math.max(0, Math.floor((t - start) * cps)));
}

/** Serif headline; *word* renders in italic. Words rise in one by one. */
export const Headline: React.FC<{ lines: readonly string[]; t: number; start?: number; size?: number; align?: "left" | "center" }> = ({
  lines,
  t,
  start = 0,
  size = 84,
  align = "left",
}) => {
  let index = 0;
  return (
    <div style={{ fontFamily: SERIF, fontSize: size, lineHeight: 1.02, letterSpacing: "-0.02em", color: L.ink, textAlign: align }}>
      {lines.map((line, lineIndex) => (
        <div key={lineIndex}>
          {line.split(" ").map((raw, wordIndex) => {
            const italic = raw.includes("*");
            const word = raw.replace(/\*/g, "");
            const k = e(t, start + index++ * 4, 24);
            return (
              <span key={wordIndex} style={{ display: "inline-block", overflow: "hidden", verticalAlign: "top", paddingBottom: "0.1em", marginRight: "0.22em" }}>
                <span style={{ display: "inline-block", fontStyle: italic ? "italic" : "normal", transform: `translateY(${(1 - k) * 100}%)`, opacity: Math.min(1, k * 1.5) }}>{word}</span>
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
};

export const Card: React.FC<{ children?: React.ReactNode; style?: React.CSSProperties; focus?: number }> = ({ children, style, focus = 0 }) => (
  <div
    style={{
      position: "absolute",
      background: L.surface,
      border: `1px solid ${focus > 0.5 ? L.borderStrong : L.border}`,
      borderRadius: 20,
      boxShadow: focus > 0 ? `${SHADOW}, 0 0 0 ${4 * focus}px rgba(17,16,13,.05)` : SHADOW,
      fontFamily: SANS,
      color: L.text,
      ...style,
    }}
  >
    {children}
  </div>
);

export const Label: React.FC<{ children: React.ReactNode; style?: React.CSSProperties }> = ({ children, style }) => (
  <div style={{ fontFamily: SANS, fontSize: 13, fontWeight: 600, letterSpacing: "0.08em", textTransform: "uppercase", color: L.tertiary, ...style }}>{children}</div>
);

export const Glyph: React.FC<{ icon: LucideIcon; size?: number; color?: string; stroke?: number }> = ({ icon: I, size = 20, color = L.ink, stroke = 1.7 }) => (
  <I size={size} color={color} strokeWidth={stroke} style={{ flexShrink: 0 }} />
);

export const IconTile: React.FC<{ icon: LucideIcon; size?: number }> = ({ icon, size = 44 }) => (
  <div style={{ width: size, height: size, borderRadius: size * 0.28, display: "grid", placeItems: "center", background: L.raised, border: `1px solid ${L.border}`, flexShrink: 0 }}>
    <Glyph icon={icon} size={size * 0.48} />
  </div>
);

export const Person: React.FC<{ initials: string; size?: number; faded?: number }> = ({ initials, size = 40, faded = 0 }) => (
  <div style={{ width: size, height: size, borderRadius: "50%", display: "grid", placeItems: "center", background: L.raised, border: `1px solid ${L.borderStrong}`, fontFamily: SANS, fontSize: size * 0.36, fontWeight: 600, color: L.ink, opacity: 1 - faded * 0.6, flexShrink: 0 }}>
    {initials}
  </div>
);

export const Dot: React.FC<{ color: string; size?: number }> = ({ color, size = 8 }) => (
  <span style={{ display: "inline-block", width: size, height: size, borderRadius: "50%", background: color, flexShrink: 0 }} />
);

export const Status: React.FC<{ color: string; children: React.ReactNode }> = ({ color, children }) => (
  <span style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "5px 12px", borderRadius: 999, border: `1px solid ${L.border}`, background: L.paper, fontFamily: SANS, fontSize: 14, fontWeight: 500, color: L.text, whiteSpace: "nowrap" }}>
    <Dot color={color} size={7} />
    {children}
  </span>
);

export const Chip: React.FC<{ icon?: LucideIcon; children: React.ReactNode; style?: React.CSSProperties }> = ({ icon, children, style }) => (
  <span style={{ display: "inline-flex", alignItems: "center", gap: 8, padding: "7px 13px", borderRadius: 10, border: `1px solid ${L.border}`, background: L.paper, fontFamily: SANS, fontSize: 15, color: L.text, whiteSpace: "nowrap", ...style }}>
    {icon ? <Glyph icon={icon} size={15} color={L.secondary} /> : null}
    {children}
  </span>
);

export const Button: React.FC<{ children: React.ReactNode; primary?: boolean; icon?: LucideIcon; pressed?: number; style?: React.CSSProperties }> = ({ children, primary, icon, pressed = 0, style }) => (
  <span
    style={{
      display: "inline-flex",
      alignItems: "center",
      gap: 8,
      height: 46,
      padding: "0 20px",
      borderRadius: 12,
      background: primary ? L.ink : L.surface,
      border: `1px solid ${primary ? L.ink : L.borderStrong}`,
      color: primary ? L.paper : L.ink,
      fontFamily: SANS,
      fontSize: 16,
      fontWeight: 600,
      transform: `scale(${1 - pressed * 0.04})`,
      whiteSpace: "nowrap",
      ...style,
    }}
  >
    {icon ? <Glyph icon={icon} size={17} color={primary ? L.paper : L.ink} /> : null}
    {children}
  </span>
);

/** Check that draws itself once `done` passes; a quiet spinner before. */
export const Step: React.FC<{ t: number; start: number; done: number; size?: number }> = ({ t, start, done, size = 22 }) => {
  if (t < start) return <span style={{ width: size, height: size, borderRadius: "50%", border: `1.5px solid ${L.border}`, flexShrink: 0 }} />;
  if (t < done) {
    return (
      <svg width={size} height={size} viewBox="0 0 20 20" style={{ flexShrink: 0, transform: `rotate(${t * 12}deg)` }}>
        <circle cx="10" cy="10" r="8" fill="none" stroke={L.border} strokeWidth="2" />
        <path d="M10 2 A8 8 0 0 1 18 10" fill="none" stroke={L.ink} strokeWidth="2" strokeLinecap="round" />
      </svg>
    );
  }
  const k = e(t, done, 10);
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" style={{ flexShrink: 0 }}>
      <circle cx="10" cy="10" r="9" fill={L.ink} />
      <path d="M6 10.4 L8.8 13 L14 7.4" fill="none" stroke={L.paper} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" pathLength={1} strokeDasharray="1" strokeDashoffset={1 - k} />
    </svg>
  );
};

export const Pointer: React.FC<{ x: number; y: number; show: number; clickAt?: number; t: number }> = ({ x, y, show, clickAt, t }) => {
  const k = clickAt === undefined ? 1 : Math.max(0, Math.min(1, (t - clickAt) / 18));
  const rippling = clickAt !== undefined && t >= clickAt && k < 1;
  return (
    <>
      {rippling ? <div style={{ position: "absolute", left: x - 30 * k, top: y - 30 * k, width: 60 * k, height: 60 * k, borderRadius: "50%", border: `2px solid ${L.ink}`, opacity: (1 - k) * 0.6, zIndex: 30 }} /> : null}
      <svg width="28" height="34" viewBox="0 0 27 34" style={{ position: "absolute", left: x - 3, top: y - 2, opacity: show, zIndex: 31, filter: "drop-shadow(0 3px 6px rgba(0,0,0,.25))" }}>
        <path d="M2 1v25l6.8-6.6 4.4 10.3 4.5-2-4.5-10.1 9.1-.8L2 1Z" fill={L.ink} stroke={L.surface} strokeWidth="1.8" />
      </svg>
    </>
  );
};

export const PaperStage: React.FC<{ frame: number }> = ({ frame }) => (
  <div style={{ position: "absolute", inset: 0, background: L.paper, overflow: "hidden" }}>
    <div
      style={{
        position: "absolute",
        inset: -40,
        backgroundImage: `radial-gradient(${L.borderStrong} 1px, transparent 1.2px)`,
        backgroundSize: "28px 28px",
        transform: `translate(${(frame * 0.08) % 28}px, 0)`,
        opacity: 0.45,
        WebkitMaskImage: "radial-gradient(ellipse 75% 70% at 70% 50%, #000 10%, transparent 75%)",
        maskImage: "radial-gradient(ellipse 75% 70% at 70% 50%, #000 10%, transparent 75%)",
      }}
    />
    <div style={{ position: "absolute", inset: 0, background: "radial-gradient(ellipse 60% 70% at 72% 50%, rgba(255,255,255,.7), transparent 70%)" }} />
  </div>
);

export type V3SceneProps = { t: number; fps: number; dur: number; beats: readonly number[]; ends: readonly number[] };
