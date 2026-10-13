# robinhoodtrenches teardown

## Architecture

- `SOURCE` `RECON/original-index.html`: one HTML document with four data regions—live tape, closed trades, traders, and a tabbed secondary table—plus a trader modal.
- `SOURCE` `RECON/original-style.css`: terminal palette and dense tabular layout; mobile breakpoint at 760px; no image or layout framework.
- `SOURCE` `RECON/original-app.js`: `/api/tape`, `/api/closed`, `/api/traders`, `/api/overview`, `/api/status`, `/api/tokens`, `/api/flow`, `/api/radar`, and `/api/trader/:handle`; WebSocket at `/ws` with polling fallback.
- `RUNTIME` `RECON/original-recon.json`: no detected framework, canvas, image, or video; 828 links, 3 inputs, and zero console/page errors at all three captured widths.
- `RUNTIME` `RECON/routes/original-route-map.json`: one public route.

## Visual grammar

- Black canvas; 12px JetBrains Mono; tabular numerals.
- Light inverse status strip, cyan section labels/links, green buys/profit, red sells/loss, magenta first-buy/stock annotations.
- No cards or decorative imagery. Hierarchy comes from color, boldness, row density, and whitespace.
- Large fills use a full-row dark tint; new fills flash the size cell; very large fills trigger a temporary inverse callout.

## Interaction model

- Number keys switch reporting windows.
- `s`, `t`, `f`, and `/` control sound, stock rows, follow mode, and filter focus.
- Filter narrows tape rows by handle/token.
- Leaderboard sort and active-only controls redraw trader rows.
- Trader handles open a detail modal; Escape closes it.
- Bottom tabs switch between token accumulation, follower chains, and fresh pools.

## Clone boundary

- `PARTIAL`: visual layout and client-side interaction are recreated.
- `PARTIAL`: local fixtures preserve one captured 24h state and simulate new rows without pretending to be live.
- `GUESS`: reporting-window depth in the offline clone is a presentation approximation because the historical backend was not copied.
- Excluded: database, chain listener, live WebSocket, polling service, trader-detail backend, analytics, and trading capabilities.

## Rights and safety

No public license was found. Captured sources remain in `RECON/` for audit evidence; the clone implementation was written separately. Original branding, handles, transaction identifiers, and outbound links make this unsuitable for public deployment without permission, fixture replacement, and rebranding.

