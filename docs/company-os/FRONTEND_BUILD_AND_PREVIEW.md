# Frontend build and preview commands

This repository has several frontend packages. A root `npm run build` or
unscoped `npx tsc` is ambiguous and can validate the wrong product.

| Surface | Package | Development | Build or compile |
| --- | --- | --- | --- |
| Company Console | `web/company-console` | `npm --prefix web/company-console run dev` | `npm --prefix web/company-console run build` |
| Company Console tests | `web/company-console` | — | `npm --prefix web/company-console test` |
| Desktop shell | `web/company-console-desktop` | `npm --prefix web/company-console-desktop run dev` | `npm --prefix web/company-console-desktop run compile` |
| Legacy web app | `web` | `npm --prefix web run dev` | `npm --prefix web run build` |
| Hosted handbook | `docs-site` | `npm --prefix docs-site run dev` | `npm --prefix docs-site run build` |
| Remotion company ad | `web/remotion-company-console-ad` | `npm --prefix web/remotion-company-console-ad run dev` | `npm --prefix web/remotion-company-console-ad run build` |

Use the nearest package manifest and lockfile as authority. Do not install a
different package manager or fetch a transient compiler simply because a
global executable is missing.

## Close visible changes through preview

For visible or interactive UI work:

1. Run the owning package's focused static check.
2. Reuse or start its canonical local preview and wait for readiness.
3. Navigate to the exact affected route.
4. Verify the acceptance behavior semantically and visually.
5. Record the route, viewport, check output, and observed behavior.

Use the repo-local `edit-to-preview-workflow` and
`browser-verification-loop` skills for this loop. A successful build proves
compilation; it does not by itself prove rendered or interactive behavior.
