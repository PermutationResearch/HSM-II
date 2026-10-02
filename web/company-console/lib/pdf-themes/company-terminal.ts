import type { InvoiceProfile } from "@/lib/company-documents/invoice-model";
import type { PdfcnTheme } from "@/types/pdf-themes";

import { documentPrimitives } from "./company-profile";

/**
 * Palette of the `terminal` document style, sampled from the Gestion Velora
 * invoices 110–113 (LibreOffice exports): near-black page, slate panels,
 * dashed slate rules, and a single blue accent for bracketed labels.
 */
export const TERMINAL_PALETTE = {
  accent: "#75A7E8",
  alert: "#E07A6B",
  page: "#0B0E12",
  panel: "#1A222C",
  review: "#D9A441",
  reviewPanel: "#231F16",
  rule: "#3B4652",
  subtle: "#9AA6B2",
  text: "#F2F5F7",
  textSecondary: "#C6CED8",
};

/**
 * Full-bleed page colour. Forme paints `Page.style` backgrounds inside the
 * margins only, but stretches `backgroundImage` over the whole page, so a
 * 1×1 PNG of `TERMINAL_PALETTE.page` (#0B0E12) colours every page edge to edge.
 */
export const TERMINAL_PAGE_BACKGROUND =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGPg5hMCAABTACy5cru6AAAAAElFTkSuQmCC";

/** pdfcn theme for the terminal style; pdfcn's Table and Divider read these tokens. */
export const companyTerminalTheme = (
  profile: InvoiceProfile,
  families: { body: string; display: string },
): PdfcnTheme => ({
  colors: {
    accent: TERMINAL_PALETTE.accent,
    background: TERMINAL_PALETTE.page,
    border: TERMINAL_PALETTE.rule,
    destructive: TERMINAL_PALETTE.alert,
    foreground: TERMINAL_PALETTE.text,
    info: TERMINAL_PALETTE.subtle,
    muted: TERMINAL_PALETTE.panel,
    mutedForeground: TERMINAL_PALETTE.subtle,
    primary: TERMINAL_PALETTE.accent,
    primaryForeground: TERMINAL_PALETTE.page,
    success: TERMINAL_PALETTE.accent,
    warning: TERMINAL_PALETTE.review,
  },
  name: `company-${profile.profileId}-terminal`,
  page: {
    orientation: "portrait",
    size: profile.pageSize === "A4" ? "A4" : profile.pageSize === "Legal" ? "LEGAL" : "LETTER",
  },
  primitives: documentPrimitives,
  spacing: {
    componentGap: 10,
    page: { marginBottom: 40, marginLeft: 44, marginRight: 44, marginTop: 40 },
    paragraphGap: 4,
    sectionGap: 16,
  },
  typography: {
    body: { fontFamily: families.body, fontSize: 8, lineHeight: 1.4 },
    heading: {
      fontFamily: families.display,
      fontSize: { h1: 20, h2: 16, h3: 13, h4: 11, h5: 10, h6: 9 },
      fontWeight: 700,
      lineHeight: 1.1,
    },
  },
});
