---
name: stencil-ledger
description: Reconcile Issues and Agent delivery exports, counting statuses and identifying duplicate delivery identifiers.
---

Work from a redacted CSV export or a disposable database copy. Use `tools/stencil/run stencil group status deliveries.csv` then `tools/stencil/run stencil duplicates delivery_id deliveries.csv`. Expect an array of labels and counts in first-seen order. Check blank identifiers separately. A repeated identifier can represent a retry. Compare its timestamps and final outcome before classifying it.

Validate row widths with `bcsv`. For simple line-based fixtures use `bawk2`, `bsort` and `bwc` through the same runner. Quoted CSV can contain embedded newlines. Compare totals with a SELECT on the copy using `bsqlite`. Report discrepancies without changing the ledger.
