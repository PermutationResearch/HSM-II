// Recipe schema v1 for PhysicHeroMaker.
// A recipe is the single portable description of a hero: it round-trips
// through the engine (applyRecipe/exportRecipe), the workbench, URL hashes,
// and <physic-hero recipe="..."> attributes. Runs in Node (no DOM, no GPU).

import { DOT_MODES, PHYSIC_HERO_PRESETS, QUALITY_TIERS } from "./presets.js";

export const RECIPE_VERSION = 1;
export const RECIPE_PREFIX = "phr1.";

const POINTER_NAMES = ["glob", "bend", "ripple", "orbit", "repel", "spark"];
const QUALITY_NAMES = ["auto", ...Object.keys(QUALITY_TIERS)];

function clampNumber(value, min, max, fallback) {
  const num = Number(value);
  if (!Number.isFinite(num)) return fallback;
  return Math.max(min, Math.min(max, num));
}

function round3(value) {
  return Math.round(value * 1000) / 1000;
}

function normalizeColor(color, fallback) {
  if (!Array.isArray(color) || color.length !== 3) return [...fallback];
  return color.map((channel, i) => round3(clampNumber(channel, 0, 2, fallback[i])));
}

export function defaultRecipe(presetId = "metaballs") {
  const preset = PHYSIC_HERO_PRESETS[presetId] || PHYSIC_HERO_PRESETS.metaballs;
  return {
    v: RECIPE_VERSION,
    seed: preset.id,
    preset: preset.id,
    quality: "auto",
    dots: preset.dotMode,
    palette: {
      a: [...preset.paletteA],
      b: [...preset.paletteB],
      c: [...preset.paletteC],
    },
    view: {
      mode: preset.viewMode ?? 0,
      scale: preset.viewScale ?? 1,
      distance: preset.cameraDistance,
      orbit: preset.cameraOrbit ?? 0,
    },
    tuning: { seed: 0, warp: 0, twist: 0, fieldScale: 1 },
    motion: { speed: 1, pointer: "bend", strength: 1 },
  };
}

// Fill gaps, clamp every number, and drop unknown names. Never throws:
// a hostile or stale recipe degrades to the nearest valid one.
export function normalizeRecipe(input = {}) {
  const presetId = PHYSIC_HERO_PRESETS[input.preset] ? input.preset : "metaballs";
  const base = defaultRecipe(presetId);
  const recipe = {
    v: RECIPE_VERSION,
    seed: String(input.seed ?? base.seed).slice(0, 160) || base.seed,
    preset: presetId,
    quality: QUALITY_NAMES.includes(input.quality) ? input.quality : "auto",
    dots: input.dots in DOT_MODES ? input.dots : base.dots,
    palette: {
      a: normalizeColor(input.palette?.a, base.palette.a),
      b: normalizeColor(input.palette?.b, base.palette.b),
      c: normalizeColor(input.palette?.c, base.palette.c),
    },
    view: {
      mode: Math.round(clampNumber(input.view?.mode, 0, 4, base.view.mode)),
      scale: round3(clampNumber(input.view?.scale, 0.5, 1.6, base.view.scale)),
      distance: round3(clampNumber(input.view?.distance, 3.5, 7, base.view.distance)),
      orbit: round3(clampNumber(input.view?.orbit, -1.5, 1.5, base.view.orbit)),
    },
    tuning: {
      seed: round3(clampNumber(input.tuning?.seed, 0, 1, 0)),
      warp: round3(clampNumber(input.tuning?.warp, 0, 1, 0)),
      twist: round3(clampNumber(input.tuning?.twist, -1, 1, 0)),
      fieldScale: round3(clampNumber(input.tuning?.fieldScale, 0.4, 2.6, 1)),
    },
    motion: {
      speed: round3(clampNumber(input.motion?.speed, 0, 3, 1)),
      pointer: POINTER_NAMES.includes(input.motion?.pointer) ? input.motion.pointer : "bend",
      strength: round3(clampNumber(input.motion?.strength, 0, 2, 1)),
    },
  };
  return recipe;
}

// Strict validation for tooling and tests: reports problems instead of fixing them.
export function validateRecipe(input) {
  const errors = [];
  if (!input || typeof input !== "object") return { ok: false, errors: ["recipe must be an object"] };
  if (input.v !== RECIPE_VERSION) errors.push(`unsupported recipe version: ${input.v}`);
  if (!PHYSIC_HERO_PRESETS[input.preset]) errors.push(`unknown preset: ${input.preset}`);
  if (input.dots !== undefined && !(input.dots in DOT_MODES)) errors.push(`unknown dot mode: ${input.dots}`);
  if (input.quality !== undefined && !QUALITY_NAMES.includes(input.quality)) errors.push(`unknown quality: ${input.quality}`);
  if (input.motion?.pointer !== undefined && !POINTER_NAMES.includes(input.motion.pointer)) {
    errors.push(`unknown pointer effect: ${input.motion.pointer}`);
  }
  for (const key of ["a", "b", "c"]) {
    const color = input.palette?.[key];
    if (color !== undefined && (!Array.isArray(color) || color.length !== 3 || color.some((c) => !Number.isFinite(Number(c))))) {
      errors.push(`palette.${key} must be [r, g, b]`);
    }
  }
  return { ok: errors.length === 0, errors };
}

function toBase64Url(text) {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  bytes.forEach((byte) => {
    binary += String.fromCharCode(byte);
  });
  const b64 = typeof btoa === "function" ? btoa(binary) : Buffer.from(binary, "binary").toString("base64");
  return b64.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(encoded) {
  const b64 = encoded.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (encoded.length % 4)) % 4);
  const binary = typeof atob === "function" ? atob(b64) : Buffer.from(b64, "base64").toString("binary");
  const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
  return new TextDecoder().decode(bytes);
}

// "phr1.eyJ2IjoxLCJw..." — safe in URL hashes, query params, and attributes.
export function encodeRecipe(recipe) {
  return RECIPE_PREFIX + toBase64Url(JSON.stringify(normalizeRecipe(recipe)));
}

// Accepts an encoded string (with or without the phr1. prefix, optionally a
// full URL whose hash carries one) or a JSON string. Returns null on garbage.
export function decodeRecipe(text) {
  if (!text || typeof text !== "string") return null;
  let payload = text.trim();
  const hashIndex = payload.indexOf("#" + RECIPE_PREFIX);
  if (hashIndex >= 0) payload = payload.slice(hashIndex + 1);
  if (payload.startsWith(RECIPE_PREFIX)) payload = payload.slice(RECIPE_PREFIX.length);
  try {
    const json = payload.startsWith("{") ? payload : fromBase64Url(payload);
    const parsed = JSON.parse(json);
    return normalizeRecipe(parsed);
  } catch {
    return null;
  }
}
