/** Palette and type for the product-UI Company OS explainer. */
export const C = {
  ink: "#07090b",
  inkSoft: "#0c1013",
  surface: "#11161a",
  surfaceHi: "#171d22",
  raised: "#1c2328",
  line: "#2a3339",
  lineSoft: "#1d2429",
  paper: "#f4f3ef",
  muted: "#aeb6ba",
  dim: "#7d878c",
  mint: "#98ddc1",
  blue: "#aec5cd",
  sky: "#8fb6f2",
  lavender: "#bdb6d6",
  amber: "#e2c48e",
  rose: "#e6a4a9",
} as const;

export type Tone = "mint" | "blue" | "sky" | "lavender" | "amber" | "rose" | "dim";

export const tone = (name: Tone): string => C[name];

export const FONT =
  "-apple-system, BlinkMacSystemFont, 'SF Pro Display', 'SF Pro Text', Inter, 'Helvetica Neue', Arial, sans-serif";
export const MONO = "'SF Mono', SFMono-Regular, ui-monospace, Menlo, Consolas, monospace";

export const W = 1920;
export const H = 1080;
