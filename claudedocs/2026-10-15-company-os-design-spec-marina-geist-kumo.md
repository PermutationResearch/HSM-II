# Company OS design language spec (Marina-led, blended with Geist and Kumo)

Date observed: 2026-10-15. Marina values were read from computed styles and stylesheet rules in the live DOM
(https://monarch.fast/marina/leaderboard, viewport 1024x768, logged out, no cookies accepted). Geist and Kumo values come from
public docs; where a doc gave no number, this file says "not published" rather than guessing.
Evidence labels: [OBS] observed on Marina, [DOC] from public docs, [DESIGN] a choice made for Company OS (not an observation).

---------------------------------------------------------------------------------------------------

## 1. Marina leaderboard (primary reference)

Source: https://monarch.fast/marina/leaderboard . Dark only: the stylesheet has no light palette and `color-scheme` is `dark`. [OBS]
The site is built on the shadcn/Tailwind variable convention (`--background`, `--card`, `--primary`, `--border`, `--radius: .5rem`) plus a few page-local `--mi-*` variables. [OBS]

### 1.1 Fonts [OBS]
| Role | Family | Fallback | Where |
|---|---|---|---|
| UI / body | Geist (variable 100-900) | "Geist Fallback", ui-sans-serif, system-ui, sans-serif | everything by default |
| Numbers / hero stats / search input | Geist Mono (variable 100-900) | "Geist Mono Fallback", ui-monospace, monospace | `$358,245.12`, stat numbers, search, tab counts |
| Page title only | IBM Plex Sans 400 | "IBM Plex Sans Fallback" | the single `<h1>` "Wallet Leaderboard" |

Note the one serif-less contrast: h1 is IBM Plex Sans at weight 400, everything else is Geist. Table numerics use Geist (sans) with `font-variant-numeric: tabular-nums`, NOT mono; mono is reserved for hero KPIs.

### 1.2 Type scale (px / line-height / weight / tracking) [OBS]
| Use | Size | LH | Weight | Tracking | Case |
|---|---|---|---|---|---|
| Body root (`<body>`) | 16 | 24 | 400 | normal | |
| Main content base | 13 | 19.5 | 400 | normal | |
| h1 page title | 28 (stylesheet says 26 at wide widths, -0.01em) | 28 | 400 | normal | |
| Hero eyebrow ("OUTCOME CAMPAIGN") | 11 | n/a | 600 | 0.24em | UPPER, colored amber |
| Hero KPI (big number) | 30 mono | 34.5 | 400 | -0.3px | amber |
| Hero stat number | 21 mono | 31.5 (1.1 in CSS) | 400 | | foreground |
| Stat label | 10 | | 400 | 0.06em | UPPER, muted |
| Card title | 14 | | 700 | | |
| Card meta | 11 | | 400 | | muted |
| Section micro-label ("WALLETS") | 9 | 13.5 | 400 | 0.54px | UPPER, muted |
| Nav link | 14 | 20 | 500 | | |
| Button (primary CTA) | 14 | 20 | 600 | | |
| Segmented/filter button | 11 | 16.5 | 500 | | |
| Table header cell | 10 | 15 | 500 | 0.7px | UPPER, muted |
| Table body cell | 12 | 18 | 400 (reward cell 500) | | tabular-nums |
| Table helper sub-line (handle) | 12 | 16 | 500 | | |
| Breadcrumb / footnote | 12 | 18 | 400 | | muted |
| Search input | 12 mono | 18 | 400 | | |
| Status pill | 10 | | 600 | 0.05em | UPPER, 999px radius |

Density takeaway: the whole app lives at 10-14px. 12px table text on 53px rows is the signature.

### 1.3 Colors [OBS] (oklch is the source; hex is the sRGB conversion done in-browser)
| Token | oklch | Hex | Role |
|---|---|---|---|
| --background | oklch(8% .005 250) | #010202 | page (near-black, cold blue tint) |
| --card / --popover | oklch(12% .008 250) | #040608 | header bar, cards, hero base, popovers |
| header-cell bg | oklch(9% .00575 250) = mix(background 50%, card) | #020303 | table head strip |
| input bg | mix(background 60%, card) | #020304 | search, selects |
| --secondary / --muted | oklch(18% .01 250) | #0e1216 | muted fills |
| --border / --input | oklch(22% .012 250) | #161b20 | all 1px borders |
| row divider | border at 60% alpha | | `border-bottom: 1px solid oklch(22% .012 250 / .6)` |
| --foreground | oklch(95% .01 90) | #f1eee7 | text (warm off-white, hue 90) |
| --muted-foreground | oklch(55% .015 250) | #6b727a | labels, inactive nav |
| --primary / --accent / --ring | oklch(82% .15 165) | #4ae2ac | emerald mint: CTA fill, active tab text/underline, "positive", focus ring |
| active text on tint | oklch(85% .18 165) | ~#00f2b0 (out of sRGB gamut, clipped) | active segmented text |
| --mi-amber | oklch(86% .12 84) | #f6ca70 | rank 1-3, rewards, hero KPI, eyebrow, link hover |
| --mi-amber-soft | oklch(83% .14 84 / .14) | | amber tint fill |
| --mi-amber-line | oklch(83% .14 84 / .35) | | amber tint border |
| --destructive | oklch(55% .22 25) | #d40924 | danger |
| --chart-1 | oklch(82% .15 165) | #4ae2ac | series 1 (mint) |
| --chart-2 | oklch(65% .22 25) | #f94144 | series 2 (red; the "negative" color) |
| --chart-3 | oklch(68% .18 85) | #ca8c00 | series 3 (amber) |
| --chart-4 | oklch(55% .18 265) | #3c68d9 | series 4 (blue) |
| --chart-5 | oklch(60% .16 200) | #009aa6 | series 5 (teal) |

Semantic split that matters: MINT = state/interaction/"positive/live"; AMBER = money, rank, reward, emphasis. Red appears in tokens (chart-2, destructive) but no negative value was on screen (PnL column is "Locked"); negative styling is inferred from the tokens, not observed. [OBS + inference]

### 1.4 Radii, borders, shadows [OBS]
- Card / hero / table panel: radius 8px, 1px solid --border. No box-shadow anywhere. Depth comes from 1px borders and tint steps only.
- Buttons (primary, nav items): 8px. Inputs/selects/inner panels/stat hints: 6px (search wallet-page input 7px). Segmented group: 6px outer, 4px inner buttons. Formula chip: 4px. Pill: 999px. Logo tile: 8px.
- Overflow hidden on cards so the table head and rows clip to the 8px corner.

### 1.5 Spacing [OBS]
- Header: 73px tall total (logo 40x40 at y=16), bg --card, hairline bottom. Nav links 32px tall, padding 6/12, gap small, radius 8.
- Main: `max-width: 1440px`, padding 22px 40px 40px, vertical gap between blocks 18px.
- Hero: padding 18px 22px, radius 8, ~120px tall, flex with 20-24px gap, stats gap 30px.
- Card head: padding 11px 16px, 1px bottom border. Chart panels padding 12px 14px.
- Segmented group: padding 3px, gap 3px, 1px border, ~32px high; buttons 4px 10px, ~24.5px high.
- Table: cell padding 11px 14px; header row 46.5px; body row 53px (11+18+11 padding/line + 1px border = ~41px content, rows are 53 because of the two-line wallet cell reserving space; the wallet-detail table uses min-height 54px with 9px vertical padding and 18px grid gap).
- Inputs: 36px high (main), 34px (wallet page). Search box fixed 272px wide, icon at left 11px, padding-left 33px.

### 1.6 Table anatomy [OBS]
Columns: `#` (left) | Wallet (left, link) | Maker volume | Taker volume | Markets | Trading PnL | Rewards (all right-aligned, default sort desc with arrow, header turns mint when sorted).
- Header strip: slightly darker than card (50% mix toward background), 10px uppercase 0.7px tracking, muted. Sorted column header is mint.
- Body: no zebra, no row fill. Only a 60%-alpha 1px bottom divider between rows. No outer table border; the card provides it.
- Rank cells: plain integers, no badge or medal. Ranks 1-3 are amber (#f6ca70) at normal weight; 4+ are foreground. That is the entire rank treatment.
- Money cells: right-aligned, tabular-nums, compact format ($4.54M, $890.32K, $23.11K, $1M). The Rewards column (the ranking key) is weight 500 in amber for top rows and foreground afterwards; the 7th column is the widest (254px) so the key metric floats at the right edge.
- Identity: truncated address `0x257736…334897` (6 + ellipsis + 6), optional @handle on a second line at 12px/500. Links turn mint (`hover:!text-primary`).
- Locked state: inline lock icon (12px, 1.5 stroke) + word "Locked" in muted with a tooltip "Connect X to view PnL"; hover -> foreground. A gated column is shown, not hidden.
- Row hover: `color-mix(oklch 83% .14 84 at 4%, transparent)` (amber 4%) on the main board; wallet-detail rows use mint 3.5%, transition `background-color .12s`.
- Pagination: footer "1-10 of 5,231" muted on the left, a quiet text button "Show more wallets" (12px muted, hover amber 5% bg + foreground). No page numbers.
- Footnote under the card: 12px muted, defines the time basis ("Through 15 Oct, 09:40 UTC. Rewards use payout dates...").
- Empty state: padding 40px 16px, centered, 1px top border.
- Sticky head inside scroll areas: `position: sticky; top: 0; background: var(--card)`.

### 1.7 Layout [OBS]
1. Top bar (full width, --card): left = 40px rounded logo + "Monarch" wordmark + two product tabs (Marina, Leaderboard) where active = mint text on mint 10% fill, radius 8. Right = Careers / Articles / Docs (hidden under lg), two social icons, mint "Connect Wallet" button (36px, radius 8, 600).
2. Breadcrumb row: "Marina > Wallet Leaderboard" 12px muted; parent hovers to foreground.
3. Hero card: eyebrow "OUTCOME CAMPAIGN" (amber, 0.24em) / h1 / one-line muted subtitle. Background = --card plus two soft radial gradients (mint at top-left ~20%, amber at bottom-right ~13%) fading to transparent by 55%. [OBS]
4. Controls row: two segmented groups side by side (time: All time/30d/7d/24h; category: All/Sports/Price/Economics). Active segment = amber-or-mint soft fill (`oklch(82% .15 165 / .12)`) with mint text, others muted, no borders on the buttons.
5. KPI + chart card: left = big amber `$358,245.12` (30px mono) with muted caption "Paid to 3,394 wallets"; right = three right-aligned mono stats (Maker volume, Taker volume, Wallets) with 10px uppercase labels and a hover-hint tooltip; below = line chart (cumulative rewards, one series per top-5 wallet) and a scatter ("Quote Rewards vs Depth"), each in a card, with mini segmented toggles (Peak/Average, Linear/Log) in the card header.
6. Table card (section 1.6).
7. Floating "Join the discussion" card bottom-right (dismissible, mint CTA). Decline/skip it; not part of the design language.

### 1.8 Distinctive things (the 8 that make it feel like Marina)
1. Near-black, blue-tinted ground (#010202 / card #040608) with hairline borders only; zero shadows. Elevation is a +4% lightness step plus a 1px line.
2. Two-accent discipline: mint (#4ae2ac) is interaction/state, amber (#f6ca70) is money/rank. Almost no other color.
3. Warm off-white text (#f1eee7, hue 90) against cool-blue surfaces (hue 250): the warm/cool split is what keeps it from looking sterile.
4. Tiny, tracked, uppercase micro-labels (9-10px, 0.06-0.24em) over large mono numbers (21-30px). Label/number contrast does the hierarchy, not bold weights.
5. Geist Sans body + Geist Mono for headline numbers + a single IBM Plex Sans title: three faces, tightly assigned.
6. Rank shown only by color (top 3 amber), no medals or pills. Sorted column header turns mint.
7. Soft corner glows (radial mint + amber) on the hero card only; everything below is flat.
8. Hide-by-lock, not hide-by-remove: gated data stays in the grid as "Locked" with a tooltip; all timing/basis caveats are stated in a footnote.

Also notable: hover is a barely-there 3.5-5% tint plus text color shift; focus is a 2px mint outline with 2px offset (`outline: 2px solid color-mix(primary 65%)`); input focus swaps border to mint at 58% mix.

---------------------------------------------------------------------------------------------------

## 2. Vercel Geist

Sources: https://vercel.com/geist/introduction , /colors , /typography , /materials , /table , /badge , /empty-state , /command-menu , /button , /status-dot , /input

- Fonts: Geist Sans and Geist Mono. [DOC introduction] License: SIL Open Font License 1.1 (free to embed/modify/redistribute; keep the license notice). [DOC https://github.com/vercel/geist-font]
- Color system: 10 scales (gray, gray-alpha, blue, red, amber, green, teal, purple, pink) + 2 backgrounds. Each scale has 10 steps with fixed roles: 100 component bg, 200 hover bg, 300 active bg, 400 border, 500 hover border, 600 active border, 700 high-contrast bg, 800 hover high-contrast bg, 900 secondary text/icons, 1000 primary text/icons. Background 1 = default, Background 2 = secondary, "use sparingly". P3 colors used where supported. Hex values are NOT listed on the page (CSS vars `--ds-gray-100` etc.). [DOC colors]
  Adopt the step ROLES (bg / hover / active / border / hover-border / text) as Company OS's state model; do not copy hex values.
- Type classes: Headings 72/64/56/48/40/32/24/20/16/14; Labels 20/18/16/14/13/12 (single line, mono variants at 14/13/12); Copy 24/20/18/16/14/13 (multi-line, mono at 13); Buttons 16/14/12; "Subtle" and "Strong" are modifiers nested via `<strong>`. Pixel line-heights and tracking are not published. [DOC typography]
- Materials (radii): base and small 6px; medium and large 12px; tooltip 6px; menu 12px; modal 12px; fullscreen 16px. Shadows described only qualitatively (tooltip lightest, fullscreen largest). [DOC materials]
- Table: composable (Root/Header/Body/Row/Head/Cell/Footer/Colgroup); body variants `striped`, `bordered`, `interactive`, `virtualize`; Title Case noun headers (never sentences), `tabular-nums` or Geist Mono for numbers, "—" for unknown/not applicable, sortable headers are buttons with a decorative arrow, empty state sits OUTSIDE the table. Row height/hover not documented. [DOC table]
- Badge: colors gray/blue/purple/amber/red/pink/green/teal, each solid or `-subtle` (`contrast="low"`); sizes sm/md/lg; one badge per row; green=healthy, red=error, amber=warning, blue=info/production, gray=neutral; use `-subtle` on dense surfaces; don't add check/X icons; text must carry meaning, not just color. [DOC badge]
- Status Dot: deployment lifecycle only (QUEUED, BUILDING, READY, ERROR, CANCELED, DELETED); animates in QUEUED/BUILDING, stops at terminal states; sentence-case label; for any non-deployment status use a Badge. [DOC status-dot]
- Empty state: icon + Title Case title + sentence-case description that adds information + at most one primary and one secondary action (Title Case "Verb Noun"); variants blank slate / informational / educational / guide; filter-no-results quotes the user's query and suggests clearing; error variant includes a copyable request ID and Retry; permission/tier denials go full page. [DOC empty-state]
- Command menu: Cmd+K (Ctrl+K elsewhere), global; input + grouped list with Title Case 1-2 word headings; split into pages beyond ~30 items; default/recent items when empty; Up/Down/Enter/Esc, Backspace on empty input pops a page; labels are action verb phrases ("Deploy Project"); keybinds shown as Kbd. [DOC command-menu]
- Button: sizes tiny/small/medium(default)/large; variants default/secondary/tertiary/error/warning; Title Case Verb+Noun labels; disable only when impossible and explain why in a tooltip. Pixel heights not published. [DOC button]
- Input: small/medium/large; prefix/suffix; error as short sentence-case sentence ending in a period; validate on blur. Heights/radius/focus not published. [DOC input]

Takeaways for Company OS: copy the rules (step roles, one badge per row, tabular numbers, empty-state grammar, command menu behavior), not the pixels.

---------------------------------------------------------------------------------------------------

## 3. Cloudflare (Kumo)

Cloudflare's public design system is Kumo (React, built on Base UI, Tailwind, light + dark via `[data-mode="dark"]`), https://kumo-ui.com , source https://github.com/cloudflare/kumo (MIT-licensed per the repo license file, https://raw.githubusercontent.com/cloudflare/kumo/main/LICENSE; the file text itself did not name Kumo, so treat "MIT" as likely, verify before vendoring). I did not log into the Cloudflare dashboard; "dash look" claims below are limited to what Kumo documents.

Semantic token names and values [DOC https://raw.githubusercontent.com/cloudflare/kumo/main/packages/kumo/src/styles/theme-kumo.css]
| Token | Light | Dark |
|---|---|---|
| canvas (page) | oklch(98.75% 0 0) | oklch(10% 0 0) |
| elevated | oklch(98% 0 0) | oklch(12% 0 0) |
| recessed | oklch(96% 0 0) | oklch(15% 0 0) |
| base (card) | #fff | oklch(17% 0 0) |
| tint / overlay | oklch(97% 0 0) | oklch(26.9% 0 0) |
| fill / fill-hover | 92.2% / 96.5% | 26.9% / 37.1% |
| line | oklch(14.5% 0 0 / .1) | oklch(32% 0 0) |
| hairline | oklch(93.5% 0 0) | oklch(26.9% 0 0) |
| text default | oklch(21% .006 286) | oklch(97% 0 0) |
| text subtle | oklch(55.6% 0 0) | oklch(70.8% 0 0) |
| text placeholder | oklch(70.8% 0 0) | oklch(55.6% 0 0) |
| link/info text | oklch(42.4% .199 266) | oklch(70.7% .165 254.6) |
| success text | oklch(43.2% .095 167) | oklch(90.5% .093 164) |
| danger text | oklch(50.5% .213 27.5) | oklch(70.4% .191 22) |
| warning text | oklch(59.7% .144 57.5) | oklch(75% .183 56) |
| brand (blue) | oklch(57.7% .232 260) | same, 10% black mix |
| brand orange text | #f6821f | #f6821f |
| status fills + `*-tint` | info 68.5% .169 237, warning 73.9% .177 58, danger 63.7% .237 25, success 59.6% .145 163; tints at ~20-57% alpha (light) / 17-37% alpha (dark) | |
Notes: Kumo's neutrals are pure grey (chroma 0); text sizes are 12/13/14/16px (`--text-xs/sm/base/lg`); no radius or font tokens were found in this file. [DOC]

Patterns [DOC https://kumo-ui.com/components/table , /badge , /sidebar , /components-vs-blocks.md]
- Surface ladder: canvas < elevated < recessed < base (cards) with `fill`/`fill-hover` for controls. Compact table header = `elevated` background; sticky columns use `base` with a gradient fade at the scroll edge. Row variants: default / selected. Column resize via TanStack + `Table.ResizeHandle`. No row-hover token is documented.
- Badge: semantic (primary, secondary, error, success, warning, info), `outline`, `beta` (dashed border), color tokens (red/orange/green/teal/blue/purple/neutral/inverted), and a `dot` appearance (outlined badge + status dot for success/warning/error/neutral). That dot-pill is the status-pill pattern to borrow.
- Sidebar: Provider > Sidebar > Header (pinned) / Content (scrolls) / Footer (pinned); Groups with GroupLabel; MenuButton sizes base/sm with icon + tooltip + `active`; collapsible to icon-only, optional "peek" on hover, resizable (docs example 180 min / 240 default / 400 max), mobile drawer below the breakpoint; MenuBadge for "Beta".
- Blocks: PageHeader and ResourceList are copy-in compositions (not versioned primitives). Contents/density not documented on that page. [DOC components-vs-blocks]
- Data viz: ECharts time series, Sankey, geo maps ship with the library.

---------------------------------------------------------------------------------------------------

## 4. Synthesis: Company OS tokens

Principle: Marina leads the look (cold near-black surfaces, hairline borders, no shadows, mint + amber, 10-14px density, tiny uppercase labels over big mono numbers). Geist contributes the rules (state ladder, badge/empty/command/table grammar, Geist fonts, Title Case labels). Kumo contributes the vocabulary (canvas/elevated/recessed/base/tint, `*-tint` status fills, dot badge, pinned sidebar header/footer, icon-collapse sidebar) and the LIGHT theme structure, since Marina has no light mode.

### 4.1 Fonts and licensing
| Font | Use | License |
|---|---|---|
| Geist Sans | all UI | SIL OFL 1.1, free (self-host, bundle in the Rust binary too). Keep the OFL text in the repo. |
| Geist Mono | KPIs, ids, hashes, code, search | SIL OFL 1.1, free |
| IBM Plex Sans 400 | optional page title only | SIL OFL 1.1, free (Marina uses it; general knowledge of IBM Plex's OFL, not re-verified this session) |
Flags: Do NOT use Marina's logo/brand assets. Kumo is MIT-licensed code (verify per file); Geist components (`@vercel/geistcn`) were not checked for license; this spec copies patterns, not their code. Do not ship Cloudflare's brand orange (#f6821f) as our accent.
Recommendation: drop IBM Plex Sans in Company OS (it is a one-element flourish, and a third font costs a GPUI font load). Title = Geist 500 at 24-28px. [DESIGN]

### 4.2 CSS custom properties (light + dark)
Hex is authoritative for GPUI (it has no oklch). Dark = Marina-literal values lifted a few points so the desktop app does not crush to pure black; light is a [DESIGN] extrapolation using Kumo's surface ladder (Marina has none).

```css
:root {
  color-scheme: light;
  /* surfaces (Kumo ladder names) */
  --canvas:        #fafafa;   /* page */
  --surface:       #ffffff;   /* card, header bar, popover (Marina --card) */
  --surface-sunk:  #f4f4f5;   /* table head strip, input bg (Marina mix 50%) */
  --fill:          #ececee;   /* secondary / muted fill, segmented track */
  --border:        #e4e4e7;   /* all 1px borders */
  --border-soft:   #ececee;   /* row dividers (Marina 60% alpha) */
  /* text */
  --text:          #17181a;
  --text-muted:    #6b7078;   /* labels, inactive nav, helper */
  --text-faint:    #9a9fa6;   /* placeholder */
  /* accents */
  --accent:        #0b8f66;   /* interaction/state/positive (mint, darkened for AA on white) */
  --accent-fg:     #ffffff;   /* text on accent fill */
  --accent-soft:   color-mix(in oklab, var(--accent) 10%, transparent);
  --money:         #9a6700;   /* amber: rank, rewards, KPI (AA on white) */
  --money-soft:    color-mix(in oklab, #b7791f 14%, transparent);
  --money-line:    color-mix(in oklab, #b7791f 35%, transparent);
  /* status */
  --positive: #0b8f66;  --positive-soft: color-mix(in oklab, #0b8f66 12%, transparent);
  --negative: #d1242f;  --negative-soft: color-mix(in oklab, #d1242f 10%, transparent);
  --warning:  #9a6700;  --warning-soft:  color-mix(in oklab, #b7791f 14%, transparent);
  --info:     #2f5fd0;  --info-soft:     color-mix(in oklab, #2f5fd0 10%, transparent);
  /* chart series */
  --chart-1:#0b8f66; --chart-2:#d1242f; --chart-3:#b7791f; --chart-4:#2f5fd0; --chart-5:#00858f;
  /* shape */
  --radius-card: 8px;  --radius-control: 6px;  --radius-btn: 8px;  --radius-seg: 4px;  --radius-pill: 999px;
  --row-h: 48px;  --row-h-compact: 36px;  --head-h: 40px;  --control-h: 36px;  --control-h-sm: 28px;
  --font-sans: "Geist", ui-sans-serif, system-ui, sans-serif;
  --font-mono: "Geist Mono", ui-monospace, "SF Mono", Menlo, monospace;
  --ring: 2px solid color-mix(in oklab, var(--accent) 65%, transparent);
}
:root[data-theme="dark"], :root.dark {
  color-scheme: dark;
  --canvas:        #060809;   /* Marina #010202, lifted */
  --surface:       #0b0e11;   /* Marina #040608, lifted */
  --surface-sunk:  #080a0d;
  --fill:          #12171c;   /* Marina #0e1216 */
  --border:        #1c232a;   /* Marina #161b20, lifted for GPUI/AA */
  --border-soft:   rgba(28, 35, 42, 0.6);
  --text:          #f1eee7;   /* Marina, exact */
  --text-muted:    #7b828a;   /* Marina #6b727a, lifted for 4.5:1 on --surface */
  --text-faint:    #565c63;
  --accent:        #4ae2ac;   /* Marina, exact */
  --accent-fg:     #04120d;
  --money:         #f6ca70;   /* Marina, exact */
  --money-soft:    rgba(246, 202, 112, 0.14);
  --money-line:    rgba(246, 202, 112, 0.35);
  --positive: #4ae2ac;  --negative: #f94144;  --warning: #f6ca70;  --info: #6f95f0;
  --chart-1:#4ae2ac; --chart-2:#f94144; --chart-3:#ca8c00; --chart-4:#3c68d9; --chart-5:#009aa6;
}
/* "system" default: repeat the dark block under
   @media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { ... } } */
```
Dark-mode contrast of `--text-muted` was lifted by design; Marina's literal #6b727a on #040608 is ~4.0:1 and fails AA for 10px text. Not measured with a tool; verify with a contrast checker. [DESIGN]

### 4.3 Type scale (Geist, tabular numbers everywhere numeric)
| Token | Size/LH | Weight | Notes |
|---|---|---|---|
| title | 24/28 | 500 | page title, tracking -0.01em |
| kpi | 28/32 mono | 400 | amber, tracking -0.01em |
| stat | 20/24 mono | 400 | |
| card-title | 14/20 | 600 | |
| body | 13/20 | 400 | default content |
| table | 12/18 | 400 | tabular-nums |
| label | 10/14 | 500 | UPPERCASE, 0.06em, muted (column heads, stat labels) |
| eyebrow | 11/16 | 600 | UPPERCASE, 0.2em, amber |
| nav | 13/20 | 500 | (Marina 14; shrink one step for a denser sidebar) |
| control | 12/16 | 500 | segmented/filter buttons (Marina 11) |
Floor: 10px only for uppercase tracked labels; nothing running text below 12px. [DESIGN]

### 4.4 Component rules

Table / leaderboard
- Wrapper card: `--surface`, 1px `--border`, radius 8, overflow hidden, no shadow. Card header (title 14/600 + meta 11 muted left, filter/search right), padding 11x16, bottom border.
- Head row: height 40, bg `--surface-sunk`, label type (10px upper), sortable header is a button; the sorted column header uses `--accent`, others `--text-muted`; sort arrow decorative.
- Body row: height 48 (36 in compact mode), cell padding 11x14, bottom border `--border-soft`, no zebra, no per-row fill. Hover: `color-mix(--money 4%, transparent)` on leaderboards, `color-mix(--accent 3.5%, transparent)` on operational lists, transition 120ms background-color only.
- Alignment: text left, all numerics right, `font-variant-numeric: tabular-nums`. Compact number format: $4.54M, $890.32K, $23.11K, 5,231; full precision (2 dp) only for the hero KPI. Use "—" for not-applicable (Geist), "Locked" + 12px lock icon for gated (Marina).
- Rank column: first column, 40-48px wide, plain integer; ranks 1-3 in `--money`, rest `--text`. No medals.
- Key metric column last, right-aligned, weight 500, amber for ranked rows.
- Identity cells: truncated middle (`0x2577…4897`, 6+6) or name; optional second line 12/500 handle; link hover `--accent`.
- Footer: "1-10 of N" muted left; quiet "Show more" text button (muted, hover amber 5% bg); basis footnote under the card (12px muted).
- Empty: outside the table body, Geist empty-state grammar (section 2).

Leaderboard (specialization)
- Hero card above: `--surface` + two radial gradients (accent 20% at top-left, money 13% at bottom-right, both fading by 55%). Left: amber eyebrow, title, muted subtitle. Right: 2-3 mono stats with 10px labels, 30px gap, right-aligned, separated by 1px left borders at 75% `--border` in the compact variant.
- One time-window segmented control and one category segmented control above the board, in that order.
- Pair rank with a sparkline only when it carries information; the default board has none.

Status pill / badge
- Two forms. (1) Text pill (Marina statePill): 10px/600 UPPERCASE, tracking 0.05em, padding 2x8, radius 999, text in status color on `-soft` fill of the same hue. (2) Dot badge (Kumo/Geist): 6px dot + sentence-case 12px label, no fill, used inline in dense tables.
- Map: live/success/healthy -> `--positive`; upcoming/needs-approval/warning -> `--warning` (amber); failed/blocked -> `--negative`; info/running -> `--info`; ended/idle/draft -> `--text-muted` on `--fill`.
- One pill per row; label carries meaning (never color alone); animate the dot only for in-progress states, stop at terminal states (Geist).

Nav
- Left sidebar (Kumo structure) in `--surface`: pinned header (logo tile 32-40px radius 8 + wordmark), scrolling content with Group labels (10px upper muted), pinned footer (user/workspace). Width 232 expanded (docs example 240; range 180-400 resizable), 56 icon-only collapsed, tooltip on collapsed items, mobile drawer. Items 32px tall, padding 6x12, radius 8, 13/500; inactive `--text-muted`; hover `--fill`; active = `--accent` text on `--accent-soft` (Marina's active tab), no left bar.
- Top bar (73px in Marina; use 48-56px in the app): only for breadcrumb ("Parent > Page", 12px muted, parent hovers to foreground), search/command trigger (shows Cmd+K Kbd), and a single mint primary action.
- Command menu: Cmd+K, grouped actions with Title Case headings, verb-phrase items, Kbd hints, recents when empty, Esc to close (Geist rules).

Page header
- Order: breadcrumb (12px muted) -> hero or title block (eyebrow optional, title 24/500, one muted 13px subtitle) -> controls row (segmented groups left, primary action right) -> content. Block gap 18px, page padding 22x40x40, content max-width 1440.
- Hero card only on top-level dashboards or campaign pages; detail pages use a plain title row, no gradient.

Card
- `--surface`, 1px `--border`, radius 8, padding 12-16, NO shadow. Nested panel/KPI tile radius 6. Floating layers (popover, tooltip, stat hint): `--surface`, 1px border, radius 6 (tooltip) / 12 (menu, modal, per Geist), shadow-free in dark; in light add `0 1px 2px rgba(0,0,0,.06)` only. [DESIGN]
- Card head: title 14/600 + meta 11 muted; mini segmented toggles live in the head, right-aligned.

Button
- Primary: `--accent` fill, `--accent-fg` text, 14/600 (13/600 in dense UI), height 36 (28 small), padding 8x16, radius 8, hover = shift toward amber `--money` at ~87% L (Marina hover is amber `oklch(87% .13 84)`; adopt this unusual mint-to-amber hover only for the single hero CTA, otherwise darken 6%).
- Secondary: `--surface` fill, 1px `--border`, `--text`; hover `--fill`. Tertiary: text only, muted -> foreground on hover. Danger: `--negative` fill or text on `--negative-soft`.
- Amber CTA (campaign/hero): `--money-soft` fill, 1px `--money-line`, `--money` text, radius 6, padding 7x12, 12.5/600.
- Segmented: track 1px `--border` radius 6 padding 3 gap 3; buttons 4x10, 11-12/500, radius 4; off = muted, on = `--accent-soft` fill + accent text.
- Labels: Title Case Verb + Noun; disable only when impossible and explain via tooltip (Geist).
- Focus: 2px `--accent` at 65%, offset 2px. Press: opacity .8.

Input
- Height 36 (34 in dense lists, 28 small), padding 8x12 (+21 left when a leading icon sits at 11px), bg `--surface-sunk`, 1px `--border`, radius 6, text 12-13px; search and id/amount inputs use Geist Mono. Focus: border = accent mixed 58% into `--border`, no glow ring. Placeholder `--text-faint`. Error: short sentence ending in a period, validate on blur (Geist), border `--negative`.

### 4.5 GPUI (Zeron desktop) translation notes
- Use the hex tokens; GPUI colors are rgba/hsla, so convert `color-mix(...)` soft fills to precomputed rgba (alpha values given in the dark block). Dark theme is the default for the desktop app; ship light as the secondary.
- Bundle Geist Sans/Mono TTFs (OFL) via the font loader; there is no CSS fallback chain, so register a system-ui fallback explicitly.
- 1px borders: draw with `border_1()` at `--border`; skip shadows entirely (matches the spec and avoids GPUI shadow cost).
- Row heights 36/48, head 40, control 36/28 as pixel constants; tabular figures need a font feature (`tnum`) or monospace for number columns; if unavailable in GPUI text shaping, use Geist Mono for all numeric cells.
- Radial hero gradients: GPUI supports linear gradients only (verify); substitute one linear mint-to-transparent top-left wash at ~12% or drop it.

---------------------------------------------------------------------------------------------------

## 5. Citations

Marina (all [OBS], live DOM computed styles and stylesheet rules read 2026-10-15)
- https://monarch.fast/marina/leaderboard : every Marina value in section 1 (font stacks, `--background/--card/--primary/--border/--chart-*`, `--mi-amber*`, hero gradient, 53px rows, 11x14 cell padding, 10px/0.7px headers, row-hover rules `rowHover` amber 4% and wallet-row mint 3.5%, focus outline, segmented styles, status pill, breadcrumb, 1440px max-width, 73px header).

Geist
- https://vercel.com/geist/introduction : Geist Sans/Mono, system scope, grid.
- https://vercel.com/geist/colors : 10 scales x 10 steps and step roles; no hex published.
- https://vercel.com/geist/typography : heading/label/copy/button sizes and mono variants.
- https://vercel.com/geist/materials : radii 6/6/12/12/6/12/12/16.
- https://vercel.com/geist/table : table parts, variants, tabular-nums, "—", sortable headers, empty state outside.
- https://vercel.com/geist/badge : colors, subtle variant, one-badge-per-row, color meanings.
- https://vercel.com/geist/status-dot : deployment lifecycle states.
- https://vercel.com/geist/empty-state : structure, variants, copy rules.
- https://vercel.com/geist/command-menu : Cmd+K, grouping, behavior.
- https://vercel.com/geist/button , https://vercel.com/geist/input : sizes and variants (no pixel values published).
- https://github.com/vercel/geist-font : SIL OFL 1.1.

Cloudflare Kumo
- https://kumo-ui.com/installation.md , https://kumo-ui.com/components-vs-blocks.md : package, blocks (PageHeader, ResourceList).
- https://raw.githubusercontent.com/cloudflare/kumo/main/packages/kumo/src/styles/theme-kumo.css : all light/dark token values in section 3.
- https://kumo-ui.com/components/table , /badge , /sidebar : table, badge, sidebar behavior.
- https://raw.githubusercontent.com/cloudflare/kumo/main/LICENSE : MIT text (does not name Kumo; verify).
- https://github.com/cloudflare/kumo , https://kumo-ui.com : project homepage and source.

Not verified / open items
- Geist component pixel sizes and hex values (not published on the pages read).
- Cloudflare dashboard itself (not logged in; only Kumo docs used). `cf-ui` was not researched.
- Marina has no negative values on screen, no light theme, and no mobile layout was inspected (only 1024px width).
- Marina hover on rows was read from CSS rules, not triggered; the `campaign-leaderboard_pickRow` hover may differ from the `rowHover` rule.
- Light-theme hex values and the lifted dark values are [DESIGN] choices, not measurements; run a contrast check before shipping.
