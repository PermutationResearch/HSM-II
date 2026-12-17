// Product cases on pinned snapshots (owner, 2026-11-10). Owner-written: each case names a pinned research_workspace
// snapshot (snapshot.id), a question that names it, and the figures the engine computed from that snapshot. This file
// is part of the critic (learning/critic.mjs): the loop never edits it, and agents never write cases into it. Drafts
// come from `node web/market-desk/scripts/research/product-eval.mjs draft` and are reviewed by the owner before they
// are copied here. Scored per product by learning/product-score.mjs; never blended across products.
//   { id, product: 'trenches'|'pinechart'|'thelma', snapshot_id, question, expected: [{ label, value, path }] }
// Installation explicitly delegated by the owner on 2026-11-16; reviewed questions and expected values are unchanged.
export const PRODUCT_CASES = Object.freeze([
  {
    "id": "trenches-coverage-2026-11-16",
    "product": "trenches",
    "snapshot_id": "72c08a4e724804214cd8a3df6dc7439be3d06d5ab43de436a804ac27da078785",
    "author": "owner",
    "question": "Using research_workspace snapshot 72c08a4e724804214cd8a3df6dc7439be3d06d5ab43de436a804ac27da078785 (trenches), evaluated at 2026-11-16T02:20:40.000Z: how many observations does it hold, how many had an outcome known by then, and what is the mean outcome? Use exactly these identity feature specs: [{\"id\":\"pool_quote_gap_bps\"},{\"id\":\"virtual_usd_reserve\"},{\"id\":\"estimated_flow_15m_usd\"}]. Use unit modeled_return_pct: Independent hypothetical one-hour round-trip net return. This is coverage, not evidence of strategy alpha.",
    "expected": [
      {
        "label": "observations",
        "value": 119,
        "path": "coverage.input"
      },
      {
        "label": "outcome eligible",
        "value": 119,
        "path": "coverage.outcome_eligible"
      },
      {
        "label": "mean outcome",
        "value": -1.1940792722442937,
        "path": "label_baseline.mean"
      }
    ],
    "evaluated_at": 1794795640,
    "features": [
      {
        "id": "pool_quote_gap_bps"
      },
      {
        "id": "virtual_usd_reserve"
      },
      {
        "id": "estimated_flow_15m_usd"
      }
    ],
    "outcome": {
      "unit": "modeled_return_pct",
      "description": "Independent hypothetical one-hour round-trip net return"
    },
    "mapping_sha256": "3ceb505187f79c5438fac04f0eaf49e521376e2e19a21e1c51583e64adc3a7e7",
    "source_sha256": "e7113a3bc683b40de27d1e230b28841c064b0ba41de25e6ee104c057b0c2800a"
  },
  {
    "id": "thelma-coverage-2026-11-16",
    "product": "thelma",
    "snapshot_id": "b4749f939ed6e2991eb5a1a71b9285e9a46289b1d9adb1a6c8797e01a33a3b6b",
    "author": "owner",
    "question": "Using research_workspace snapshot b4749f939ed6e2991eb5a1a71b9285e9a46289b1d9adb1a6c8797e01a33a3b6b (thelma), evaluated at 2026-11-16T02:20:40.000Z: how many observations does it hold, how many had an outcome known by then, and what is the mean outcome? Use exactly these identity feature specs: [{\"id\":\"predicted_return_pct\"},{\"id\":\"target_weight\"},{\"id\":\"current_weight\"}]. Use unit percent: raw return over 21 trading days after the decision (no benchmark in this ledger). This is coverage, not evidence of strategy alpha.",
    "expected": [
      {
        "label": "observations",
        "value": 208,
        "path": "coverage.input"
      },
      {
        "label": "outcome eligible",
        "value": 208,
        "path": "coverage.outcome_eligible"
      },
      {
        "label": "mean outcome",
        "value": -1.7821990384615403,
        "path": "label_baseline.mean"
      }
    ],
    "evaluated_at": 1794795640,
    "features": [
      {
        "id": "predicted_return_pct"
      },
      {
        "id": "target_weight"
      },
      {
        "id": "current_weight"
      }
    ],
    "outcome": {
      "unit": "percent",
      "description": "raw return over 21 trading days after the decision (no benchmark in this ledger)"
    },
    "mapping_sha256": "3ceb505187f79c5438fac04f0eaf49e521376e2e19a21e1c51583e64adc3a7e7",
    "source_sha256": "7d1feec240656a4d6d92e9b0b74afac59c2d11f18b86157f5d2609f685178b16"
  }
]);
