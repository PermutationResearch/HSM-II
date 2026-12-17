# Private candidate assembly and schema replay

Source worktree: `/private/tmp/zeron-private-integration-source-01a13466`, clean at `ed7d3ca0c51dbcf4d26a368d94150195503cf869`.

Prepare command (executed, passed):

```bash
node /Users/cno/hyper-stigmergic-morphogenesisII/scripts/company-os-integrate.mjs prepare --base 9ac1990911670f8e085c0340a42c848ada35e134 --pick 8c23589495b5e272014aaeff4306bab428479775 --pick d2d4c2092158d7e7ee9ef007effb9b395119dbd5 --pick ed7d3ca0c51dbcf4d26a368d94150195503cf869 --out /private/tmp/zeron-private-integration-candidate-01a13466-C2
```

Exact prepared tree: `cade1450f3d228361008ae89bb129d0ae60c3a7f`.493 baseline migrations;494 candidate migrations. Sole new migration `20261013110000__desktop_ui_state_recovery.sql`; applied001 remains unchanged. Prepared manifest copied as `private-candidate-prepared.json`.

Schema verification command (executed; consult copied receipt for final result):

```bash
node /Users/cno/hyper-stigmergic-morphogenesisII/scripts/company-os-integrate.mjs verify --candidate /private/tmp/zeron-private-integration-candidate-01a13466-C2 --schema-only > /private/tmp/zeron-private-integration-candidate-01a13466-C2/schema-verify-console.log 2>&1
```

The framework owns and removes its disposable PostgreSQL cluster. No operating database is targeted. No application build or runtime acceptance check is included. `schema_verified` must not be called full integration.

Final result: **schema_verified**,2026-10-13T11:25:26.333Z. All12framework gates passed, including fresh494 replay,493baseline replay,1forward upgrade, and temporary cluster cleanup. Build/runtime checks not run. Verification lock removed normally. Host free2,020,100KiB after cleanup.
