/**
 * Fonts shipped in `public/fonts/pdf/` (SIL Open Font License, latin subset —
 * covers fr-CA accents): the offline tier of the font library and its
 * fallback. Served statically so a browser renderer can fetch the same files.
 */
export const PDF_FONT_PUBLIC_DIR = "public/fonts/pdf";

export interface BundledFontFile {
  family: string;
  file: string;
  fontStyle: "normal" | "italic";
  fontWeight: number;
}

export const pdfFontFiles: ReadonlyArray<BundledFontFile> = [
  { family: "Inter", file: "inter-400-normal.ttf", fontStyle: "normal", fontWeight: 400 },
  { family: "Inter", file: "inter-400-italic.ttf", fontStyle: "italic", fontWeight: 400 },
  { family: "Inter", file: "inter-500-normal.ttf", fontStyle: "normal", fontWeight: 500 },
  { family: "Inter", file: "inter-600-normal.ttf", fontStyle: "normal", fontWeight: 600 },
  { family: "Playfair Display", file: "playfair-display-400-normal.ttf", fontStyle: "normal", fontWeight: 400 },
  { family: "Playfair Display", file: "playfair-display-400-italic.ttf", fontStyle: "italic", fontWeight: 400 },
  { family: "Playfair Display", file: "playfair-display-600-normal.ttf", fontStyle: "normal", fontWeight: 600 },
];
