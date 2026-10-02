# PDF fonts

The **bundled** tier of the Company OS font library
(`lib/company-documents/font-library.ts`): OFL fonts that are always available
offline and serve as the fallback. Static latin-subset TrueType builds from
Fontsource.

| File | Family | License |
| --- | --- | --- |
| `inter-*.ttf` | Inter | SIL Open Font License 1.1 — https://github.com/rsms/inter |
| `playfair-display-*.ttf` | Playfair Display | SIL Open Font License 1.1 — https://github.com/clauseggers/Playfair |

Other families are not stored here. The library reads them from Vercel's
`geist` package, from fonts installed on the machine (never copied into the
repository), or downloads them from Google Fonts into
`$COMPANY_OS_FONT_CACHE` (default `~/.cache/company-os/fonts`).

Forme embeds only TrueType-flavoured fonts. It silently replaces woff/woff2
and CFF (`.otf` "OTTO") fonts with its own face, so the library rejects them.
