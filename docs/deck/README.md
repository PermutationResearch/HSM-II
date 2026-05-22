# Companion OS — YC Pitch Materials

Working brand: **Companion OS** (placeholder — see [naming note](#naming)).

## Files

| File | What it is |
|------|------------|
| [COMPANION_OS_YC_DECK.md](./COMPANION_OS_YC_DECK.md) | 12-slide YC seed deck, Marp-compatible markdown |
| [DEMO_NARRATIVE.md](./DEMO_NARRATIVE.md) | 90-second demo script with setup, beats, and Q&A |

## Render the deck

```bash
# Install Marp CLI once
npm install -g @marp-team/marp-cli

# Render to HTML (for sharing as a link)
marp docs/deck/COMPANION_OS_YC_DECK.md -o /tmp/deck.html

# Render to PDF (for email attachment)
marp docs/deck/COMPANION_OS_YC_DECK.md --pdf -o /tmp/deck.pdf

# Live preview while editing
marp -s docs/deck/
```

## Naming

The deck uses **Companion OS** as a working name because:

- "Company OS" is your repo's internal label but reads as generic to investors
- "Companion OS" captures the *AI-as-teammate* wedge that the pitch is built around

Other candidates worth thinking about before you commit:

- **Roster** — agents on a team roster
- **Hermes** — already in your codebase
- **Helm** — operator's seat
- **Stigmer** — owns the stigmergic-coordination IP

Do a `grep -rn "Companion OS\|\[BRAND\]" docs/deck/` and a find-replace once you pick.

## Placeholders still to fill

The deck has explicit `[TBD: …]` markers where I couldn't write copy without your input:

- **Slide 10 — Traction:** design partners, GitHub stars target, waitlist size
- **Slide 11 — Team:** founder bios, prior shipped systems, distribution edge
- **Slide 12 — Ask:** round size, ARR target, GitHub stars target

Everything else (slides 1–9 + appendix) is ready to send.

## How to use this with investors

1. Send slides 1–9 as the **first email** (problem, solution, why-now, why-we-win, pricing, GTM)
2. Bring slides 10–12 to the **first call** once you've filled in real numbers
3. Run the [demo narrative](./DEMO_NARRATIVE.md) in the **second meeting** — never the first
4. Drop the appendix only if they specifically ask "what's under the hood"
