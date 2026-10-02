import React from "react";
import { interpolate } from "remotion";
import { loadFont as loadGeist } from "@remotion/google-fonts/Geist";
import { loadFont as loadGeistMono } from "@remotion/google-fonts/GeistMono";
import { quart } from "../keynote/kit";
import { L, SANS, SERIF } from "../v3/kit";

/**
 * V5 kit. 150 BPM at 30 fps: 12 frames per beat, 48 per bar.
 * One motif runs through every cut — the line (the work's thread): first
 * the curved edge of a material, then a timeline, then a horizon.
 * Text is one colour per shot (ink or paper); colour lives in materials,
 * glows, and status dots only.
 */

const geist = loadGeist("normal", { weights: ["500", "600", "700"], subsets: ["latin"] });
const geistMono = loadGeistMono("normal", { weights: ["400", "500"], subsets: ["latin"] });

export const GEIST = `${geist.fontFamily}, ${SANS}`;
export const GMONO = `${geistMono.fontFamily}, 'SF Mono', Menlo, monospace`;
export { L, SANS, SERIF };

export const BEAT = 12;
export const BAR = 48;

export const INK = "#101010";
export const PAPER = "#f3f0e8";
export const PEARL = "#f5f5f7";

export const EDGE_Y = 650;
export const LINE_Y = 540;

export function q(t: number, delay: number, length = 8): number {
  return interpolate(t, [delay, delay + length], [0, 1], { extrapolateLeft: "clamp", extrapolateRight: "clamp", easing: quart });
}

export function snap(t: number, delay = 0, length = 6, distance = 16): React.CSSProperties {
  const v = q(t, delay, length);
  return {
    opacity: v,
    transform: `translate3d(0, ${(1 - v) * distance}px, 0)`,
    filter: v < 0.97 ? `blur(${(1 - v) * 9}px)` : undefined,
  };
}

/* ---------------- Relief materials (Act I) ---------------- */

export type Material = {
  base: string;
  sky: string;
  ink: string;
  freq: string;
  octaves?: number;
  relief: number;
  light?: "diffuse" | "specular";
  azimuth?: number;
  elevation?: number;
  pattern?: "lines" | "cells" | "ink";
  rim: string;
};

export const MATERIALS: Material[] = [
  { base: "#efe6d2", sky: "#171412", ink: PAPER, freq: "0.9", relief: 1.4, rim: "#fff4dc" },
  { base: "#c4623d", sky: "#efe6d2", ink: INK, freq: "0.022", relief: 6, rim: "#ffd2b8" },
  { base: "#d9d2c3", sky: "#22303a", ink: PAPER, freq: "0.5 0.018", relief: 2.2, rim: "#ffffff" },
  { base: "#557f38", sky: "#f1ead9", ink: INK, freq: "0.006 0.07", relief: 4, rim: "#d9f0a8" },
  { base: "#b8741a", sky: "#0e0c0a", ink: PAPER, freq: "0.012", relief: 5, light: "specular", rim: "#ffd27a" },
  { base: "#d8b98a", sky: "#7fa6c4", ink: INK, freq: "0.3", relief: 3, rim: "#fff1d6" },
  { base: "#3c4650", sky: "#e9e4d8", ink: INK, freq: "0.05", relief: 5, rim: "#aebccb" },
  { base: "#1f6e6a", sky: "#f0c9a0", ink: INK, freq: "0.016", relief: 4, light: "specular", rim: "#bdf2e6" },
  { base: "#2c5a85", sky: "#0d1b2a", ink: PAPER, freq: "0.02", relief: 1, pattern: "lines", rim: "#ffffff" },
  { base: "#8a3b1c", sky: "#121212", ink: PAPER, freq: "0.04", relief: 7, rim: "#ff9a6a" },
  { base: "#5d6b2f", sky: "#e8e1cf", ink: INK, freq: "0.12", relief: 4, rim: "#e3eeb0" },
  { base: "#e8e0cc", sky: "#5e2718", ink: PAPER, freq: "0.03", relief: 3, pattern: "cells", rim: "#ffffff" },
  { base: "#a0582b", sky: "#10151a", ink: PAPER, freq: "0.02", relief: 5, light: "specular", rim: "#ffc08a" },
  { base: "#efe6d2", sky: "#efe6d2", ink: INK, freq: "0.012", relief: 1, pattern: "ink", rim: "#1b1b1b" },
  { base: "#8f86a8", sky: "#f3efe6", ink: INK, freq: "0.03", relief: 5, rim: "#e7defc" },
  { base: "#c9a23c", sky: "#0b0b0b", ink: PAPER, freq: "0.06", relief: 4, light: "specular", rim: "#ffe8a0" },
  { base: "#9a9690", sky: "#1d2126", ink: PAPER, freq: "0.55", relief: 2, rim: "#ffffff" },
  { base: "#d6c7a8", sky: "#2a1a12", ink: PAPER, freq: "0.08 0.4", relief: 3, rim: "#fff0cf" },
];

const R = 1800;

/** A lit relief material below a curved edge. `flatten` straightens the edge into the line. */
export const Relief: React.FC<{ m: Material; id: string; push: number; flatten?: number; fade?: number }> = ({ m, id, push, flatten = 0, fade = 0 }) => {
  const radius = R + flatten * flatten * 400000;
  const lit = m.light === "specular" ? (
    <feSpecularLighting in="n" surfaceScale={m.relief} specularConstant="1.1" specularExponent="18" lightingColor="#ffffff" result="l">
      <feDistantLight azimuth={m.azimuth ?? 225} elevation={m.elevation ?? 38} />
    </feSpecularLighting>
  ) : (
    <feDiffuseLighting in="n" surfaceScale={m.relief} diffuseConstant="1.05" lightingColor="#ffffff" result="l">
      <feDistantLight azimuth={m.azimuth ?? 225} elevation={m.elevation ?? 42} />
    </feDiffuseLighting>
  );
  return (
    <svg width="1920" height="1080" style={{ position: "absolute", inset: 0 }}>
      <defs>
        <filter id={`mat-${id}`} x="0" y="0" width="100%" height="100%" colorInterpolationFilters="sRGB">
          <feTurbulence type="fractalNoise" baseFrequency={m.freq} numOctaves={m.octaves ?? 4} seed={id.length * 13 + 3} result="n" />
          {lit}
          <feFlood floodColor={m.base} result="c" />
          {m.light === "specular" ? (
            <feComposite in="l" in2="c" operator="arithmetic" k1="0" k2="0.55" k3="1" k4="-0.12" />
          ) : (
            <feBlend in="c" in2="l" mode="multiply" />
          )}
        </filter>
        <filter id={`ink-${id}`} x="0" y="0" width="100%" height="100%">
          <feTurbulence type="fractalNoise" baseFrequency="0.009" numOctaves="5" seed="11" />
          <feColorMatrix type="saturate" values="0" />
          <feComponentTransfer>
            <feFuncR type="discrete" tableValues="0.1 0.1 0.94 0.94 0.94" />
            <feFuncG type="discrete" tableValues="0.1 0.1 0.9 0.9 0.9" />
            <feFuncB type="discrete" tableValues="0.1 0.1 0.82 0.82 0.82" />
          </feComponentTransfer>
        </filter>
        <pattern id={`lines-${id}`} width="120" height="120" patternUnits="userSpaceOnUse" patternTransform="rotate(14)">
          <path d="M0 0 V120 M36 0 V120 M0 52 H120" stroke="#f7f7f2" strokeWidth="2.6" opacity="0.8" />
        </pattern>
        <pattern id={`cells-${id}`} width="84" height="74" patternUnits="userSpaceOnUse">
          <circle cx="42" cy="37" r="28" fill="none" stroke="#3b6f62" strokeWidth="2.5" />
          <circle cx="42" cy="37" r="10" fill="#4aa58c" opacity="0.75" />
          <circle cx="0" cy="0" r="28" fill="none" stroke="#3b6f62" strokeWidth="2.5" />
          <circle cx="84" cy="74" r="28" fill="none" stroke="#3b6f62" strokeWidth="2.5" />
        </pattern>
        <clipPath id={`edge-${id}`}>
          <circle cx="960" cy={EDGE_Y + radius} r={radius} />
        </clipPath>
        <filter id={`glow-${id}`}><feGaussianBlur stdDeviation="7" /></filter>
      </defs>
      <rect width="1920" height="1080" fill={m.sky} />
      <g transform={`translate(960 ${EDGE_Y}) scale(${push}) translate(-960 ${-EDGE_Y})`}>
        <g clipPath={`url(#edge-${id})`} opacity={1 - fade}>
          {m.pattern === "ink" ? (
            <rect width="1920" height="1080" filter={`url(#ink-${id})`} />
          ) : (
            <rect width="1920" height="1080" filter={`url(#mat-${id})`} />
          )}
          {m.pattern === "lines" ? <rect width="1920" height="1080" fill={`url(#lines-${id})`} /> : null}
          {m.pattern === "cells" ? <rect width="1920" height="1080" fill={`url(#cells-${id})`} /> : null}
        </g>
        <circle cx="960" cy={EDGE_Y + radius} r={radius} fill="none" stroke={m.rim} strokeWidth="10" opacity={0.55} filter={`url(#glow-${id})`} />
        <circle cx="960" cy={EDGE_Y + radius} r={radius} fill="none" stroke={m.rim} strokeWidth="1.6" opacity={0.85} />
      </g>
    </svg>
  );
};

/** The serif word riding just above the edge. */
export const EdgeWord: React.FC<{ text: string; t: number; color: string; enter?: boolean; blur?: number }> = ({ text, t, color, enter = true, blur = 0 }) => {
  const v = enter ? q(t, 0, 5) : 1;
  return (
    <div
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: EDGE_Y - 150,
        textAlign: "center",
        fontFamily: SERIF,
        fontSize: 132,
        lineHeight: 1,
        letterSpacing: "-0.01em",
        color,
        opacity: v * (1 - Math.min(1, blur / 30)),
        filter: v < 0.97 || blur > 0 ? `blur(${(1 - v) * 10 + blur}px)` : undefined,
        transform: `translate3d(0, ${(1 - v) * 20 - t * 0.5}px, 0)`,
        textShadow: color === PAPER ? "0 2px 30px rgba(0,0,0,.5)" : "0 2px 30px rgba(255,255,255,.35)",
      }}
    >
      {text}
    </div>
  );
};

/* ---------------- Vercel stage (Act II) ---------------- */

export const Grid: React.FC<{ dark: boolean; zoom?: number; offsetX?: number }> = ({ dark }) => {
  return (
    <div
      style={{
        position: "absolute",
        inset: 0,
        background: dark ? "#000" : "#fff",
        backgroundImage: dark
          ? "radial-gradient(70% 60% at 50% 50%, rgba(255,255,255,.05), transparent 70%)"
          : "radial-gradient(70% 60% at 50% 50%, rgba(0,0,0,.035), transparent 70%)",
      }}
    />
  );
};

export const Grain: React.FC<{ frame: number; opacity?: number }> = ({ frame, opacity = 0.07 }) => (
  <svg width="1920" height="1080" style={{ position: "absolute", inset: 0, opacity, mixBlendMode: "overlay", pointerEvents: "none" }}>
    <filter id="v5-grain">
      <feTurbulence type="fractalNoise" baseFrequency="0.85" numOctaves="2" seed={frame % 40} />
    </filter>
    <rect width="1920" height="1080" filter="url(#v5-grain)" />
  </svg>
);

export const Vignette: React.FC<{ strength?: number }> = ({ strength = 0.45 }) => (
  <div style={{ position: "absolute", inset: 0, pointerEvents: "none", boxShadow: `inset 0 0 260px rgba(0,0,0,${strength})` }} />
);
