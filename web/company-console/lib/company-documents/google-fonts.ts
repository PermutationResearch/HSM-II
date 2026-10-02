/**
 * Curated Google Fonts (all SIL OFL 1.1) for company documents, served as
 * static woff2 by Fontsource. Weights are limited to the 300–700 range the
 * document blocks use. Verified against api.fontsource.org on 2026-09-29.
 *
 * Regenerate rather than hand-edit when adding families; every entry must
 * exist on Fontsource with a latin subset.
 */
export type FontCategory = "sans" | "serif" | "mono" | "display";

export interface GoogleFontEntry {
  category: FontCategory;
  family: string;
  /** Fontsource package id: https://cdn.jsdelivr.net/fontsource/fonts/<id>@latest/… */
  id: string;
  italic: boolean;
  weights: number[];
  note?: string;
}

export const GOOGLE_FONTS: ReadonlyArray<GoogleFontEntry> = [
  { category: "sans", family: "Inter", id: "inter", italic: true, weights: [300, 400, 500, 600, 700], note: "Current Company OS UI and Velora deck body face." },
  { category: "sans", family: "Geist", id: "geist", italic: true, weights: [300, 400, 500, 600, 700], note: "Vercel. Also bundled with the geist npm package." },
  { category: "sans", family: "IBM Plex Sans", id: "ibm-plex-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Source Sans 3", id: "source-sans-3", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Work Sans", id: "work-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "DM Sans", id: "dm-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Manrope", id: "manrope", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Figtree", id: "figtree", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Public Sans", id: "public-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Lato", id: "lato", italic: true, weights: [300, 400, 700] },
  { category: "sans", family: "Open Sans", id: "open-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Roboto", id: "roboto", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Montserrat", id: "montserrat", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Poppins", id: "poppins", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Nunito Sans", id: "nunito-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Barlow", id: "barlow", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Outfit", id: "outfit", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Plus Jakarta Sans", id: "plus-jakarta-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Karla", id: "karla", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Red Hat Text", id: "red-hat-text", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Libre Franklin", id: "libre-franklin", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Albert Sans", id: "albert-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Hanken Grotesk", id: "hanken-grotesk", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Instrument Sans", id: "instrument-sans", italic: true, weights: [400, 500, 600, 700] },
  { category: "sans", family: "Onest", id: "onest", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Space Grotesk", id: "space-grotesk", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Archivo", id: "archivo", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Schibsted Grotesk", id: "schibsted-grotesk", italic: true, weights: [400, 500, 600, 700] },
  { category: "sans", family: "Rubik", id: "rubik", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Mulish", id: "mulish", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Raleway", id: "raleway", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Noto Sans", id: "noto-sans", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "sans", family: "Arimo", id: "arimo", italic: true, weights: [400, 500, 600, 700], note: "Metric-compatible with Arial, Helvetica and Liberation Sans." },
  { category: "sans", family: "Carlito", id: "carlito", italic: true, weights: [400, 700], note: "Metric-compatible with Calibri (same line breaks)." },
  { category: "serif", family: "Playfair Display", id: "playfair-display", italic: true, weights: [400, 500, 600, 700], note: "Velora service-deck display face." },
  { category: "serif", family: "Source Serif 4", id: "source-serif-4", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Libre Baskerville", id: "libre-baskerville", italic: true, weights: [400, 500, 600, 700] },
  { category: "serif", family: "Lora", id: "lora", italic: true, weights: [400, 500, 600, 700] },
  { category: "serif", family: "Merriweather", id: "merriweather", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "EB Garamond", id: "eb-garamond", italic: true, weights: [400, 500, 600, 700] },
  { category: "serif", family: "Cormorant Garamond", id: "cormorant-garamond", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Crimson Pro", id: "crimson-pro", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Newsreader", id: "newsreader", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Fraunces", id: "fraunces", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "DM Serif Display", id: "dm-serif-display", italic: true, weights: [400] },
  { category: "serif", family: "Instrument Serif", id: "instrument-serif", italic: true, weights: [400], note: "Company Console display face." },
  { category: "serif", family: "Literata", id: "literata", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Spectral", id: "spectral", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "PT Serif", id: "pt-serif", italic: true, weights: [400, 700] },
  { category: "serif", family: "Libre Caslon Text", id: "libre-caslon-text", italic: true, weights: [400, 700] },
  { category: "serif", family: "Bodoni Moda", id: "bodoni-moda", italic: true, weights: [400, 500, 600, 700] },
  { category: "serif", family: "Noto Serif", id: "noto-serif", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "serif", family: "Tinos", id: "tinos", italic: true, weights: [400, 700], note: "Metric-compatible with Times New Roman and Liberation Serif." },
  { category: "serif", family: "Caladea", id: "caladea", italic: true, weights: [400, 700], note: "Metric-compatible with Cambria." },
  { category: "serif", family: "Gelasio", id: "gelasio", italic: true, weights: [400, 500, 600, 700], note: "Metric-compatible with Georgia." },
  { category: "mono", family: "Geist Mono", id: "geist-mono", italic: true, weights: [300, 400, 500, 600, 700], note: "Vercel. Also bundled with the geist npm package." },
  { category: "mono", family: "JetBrains Mono", id: "jetbrains-mono", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "IBM Plex Mono", id: "ibm-plex-mono", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Source Code Pro", id: "source-code-pro", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Fira Code", id: "fira-code", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Fira Mono", id: "fira-mono", italic: false, weights: [400, 500, 700] },
  { category: "mono", family: "Roboto Mono", id: "roboto-mono", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Space Mono", id: "space-mono", italic: true, weights: [400, 700] },
  { category: "mono", family: "DM Mono", id: "dm-mono", italic: true, weights: [300, 400, 500] },
  { category: "mono", family: "Courier Prime", id: "courier-prime", italic: true, weights: [400, 700] },
  { category: "mono", family: "Inconsolata", id: "inconsolata", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Cousine", id: "cousine", italic: true, weights: [400, 700], note: "Metric-compatible with Courier New and Liberation Mono." },
  { category: "mono", family: "Red Hat Mono", id: "red-hat-mono", italic: true, weights: [300, 400, 500, 600, 700] },
  { category: "mono", family: "Martian Mono", id: "martian-mono", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "display", family: "Bricolage Grotesque", id: "bricolage-grotesque", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "display", family: "Syne", id: "syne", italic: false, weights: [400, 500, 600, 700] },
  { category: "display", family: "Unbounded", id: "unbounded", italic: false, weights: [300, 400, 500, 600, 700] },
  { category: "display", family: "Bebas Neue", id: "bebas-neue", italic: false, weights: [400] },
  { category: "display", family: "Anton", id: "anton", italic: false, weights: [400] },
  { category: "display", family: "Abril Fatface", id: "abril-fatface", italic: false, weights: [400] },
  { category: "display", family: "Italiana", id: "italiana", italic: false, weights: [400] },
  { category: "display", family: "Marcellus", id: "marcellus", italic: false, weights: [400] },
  { category: "display", family: "Cinzel", id: "cinzel", italic: false, weights: [400, 500, 600, 700] },
];
