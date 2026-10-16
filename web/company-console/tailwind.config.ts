import type { Config } from "tailwindcss";

/**
 * Company OS design language: Marina-led density and two-accent color (mint =
 * interaction/state, amber = money/rank), Geist type, Kumo surface vocabulary.
 * Semantic colors: CSS vars in `app/globals.css` (light + OS-preference dark).
 * Structural utilities: `pc-*` in globals.css @layer components.
 */
export default {
  content: ["./app/**/*.{js,ts,jsx,tsx}", "./ui/src/**/*.{js,ts,jsx,tsx}"],
  theme: {
    extend: {
      boxShadow: {
        /** Flat by design: depth is a 1px border plus a tint step (Marina has no shadows). */
        "pc-card": "none",
        /** A 1px mint hairline ring, not a glow. */
        "pc-glow": "0 0 0 1px color-mix(in srgb, var(--accent-mint) 28%, transparent)",
        /** Floating layers only (popover/menu): the faintest lift, invisible on dark. */
        "nd-elevate": "0 1px 2px rgb(0 0 0 / 0.06)",
      },
      fontFamily: {
        sans: ["var(--font-sans)", "system-ui", "sans-serif"],
        mono: ["var(--font-mono)", "Geist Mono", "ui-monospace", "monospace"],
        serif: ["var(--font-serif)", "Instrument Serif", "Georgia", "ui-serif", "serif"],
      },
      borderRadius: {
        lg: "var(--radius)",
        md: "calc(var(--radius) - 2px)",
        sm: "calc(var(--radius) - 4px)",
      },
      colors: {
        border: "var(--border)",
        input: "var(--input)",
        ring: "var(--ring)",
        background: "var(--background)",
        foreground: "var(--foreground)",
        primary: {
          DEFAULT: "var(--primary)",
          foreground: "var(--primary-foreground)",
        },
        secondary: {
          DEFAULT: "var(--secondary)",
          foreground: "var(--secondary-foreground)",
        },
        card: {
          DEFAULT: "var(--card)",
          foreground: "var(--card-foreground)",
        },
        popover: {
          DEFAULT: "var(--popover)",
          foreground: "var(--popover-foreground)",
        },
        muted: {
          DEFAULT: "var(--muted)",
          foreground: "var(--muted-foreground)",
        },
        accent: {
          DEFAULT: "var(--accent)",
          foreground: "var(--accent-foreground)",
        },
        destructive: {
          DEFAULT: "var(--destructive)",
          foreground: "var(--destructive-foreground)",
        },
        /* HSM / Nothing aliases (legacy class names in console) */
        panel: "var(--panel)",
        ink: "var(--ink)",
        line: "var(--line)",
        ok: "var(--positive)",
        warn: "var(--warning)",
        accentSignal: "var(--negative)",
        /** Company OS semantic accents (soft = tinted fill of the same hue). */
        mint: {
          DEFAULT: "var(--accent-mint)",
          foreground: "var(--accent-mint-fg)",
          soft: "var(--accent-mint-soft)",
        },
        money: {
          DEFAULT: "var(--accent-amber)",
          soft: "var(--accent-amber-soft)",
          line: "var(--accent-amber-line)",
        },
        positive: { DEFAULT: "var(--positive)", soft: "var(--positive-soft)" },
        negative: { DEFAULT: "var(--negative)", soft: "var(--negative-soft)" },
        warning: { DEFAULT: "var(--warning)", soft: "var(--warning-soft)" },
        info: { DEFAULT: "var(--info)", soft: "var(--info-soft)" },
        canvas: "var(--canvas)",
        surface: { DEFAULT: "var(--surface)", sunk: "var(--surface-sunk)" },
        fill: "var(--fill)",
        /** GitHub-dark admin chrome */
        admin: {
          bg: "var(--admin-bg)",
          panel: "var(--admin-panel)",
          border: "var(--admin-border)",
          muted: "var(--admin-muted)",
        },
      },
      keyframes: {
        "accordion-down": { from: { height: "0" }, to: { height: "var(--radix-accordion-content-height)" } },
        "accordion-up": { from: { height: "var(--radix-accordion-content-height)" }, to: { height: "0" } },
      },
      animation: {
        "accordion-down": "accordion-down 0.2s ease-out",
        "accordion-up": "accordion-up 0.2s ease-out",
      },
    },
  },
  plugins: [],
} satisfies Config;
