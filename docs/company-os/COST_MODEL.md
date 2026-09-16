# Company OS whole-product cost model

**Status:** deterministic planning model; uncalibrated and not release authority  
**Model:** `company-os-planning-baseline-2026-09`  
**As of:** 2026-09-15  
**Currency / period:** USD per month

This model fills the arithmetic and evidence shape required to compare Company
OS at 1×, 10×, and 100×. It does not predict demand, prove an infrastructure
price, establish margin, or satisfy the AWS promotion gate by itself.

The versioned assumptions are in
[`config/company-os-cost-model.v1.json`](../../config/company-os-cost-model.v1.json).
They are explicitly `estimated` and `uncalibrated`. Replace provider prices,
workload coefficients, fixed infrastructure steps, retention, and labor inputs
with dated evidence before using the output for a release or commercial claim.

## Run the model

```bash
node scripts/company-os-cost-model.mjs
node scripts/company-os-cost-model.mjs \
  --write runs/company-os-cost-model/planning-baseline.json
```

The report is content-bound to the assumptions through `config_sha256`. It
includes:

- attempted, successful, and unsuccessful workflows;
- provider attempts and retry amplification;
- provider, compute, database, third-party API, retained storage, egress,
  observability, active human-review, and support cost;
- total monthly cost;
- cost per attempted and per successful workflow;
- a baseline and provider-degraded scenario at every scale.

## Current planning output

These numbers are deterministic results from the checked-in estimates, not
observations or quotes.

| Scale | Scenario | Attempted / successful | Monthly cost | Cost / attempted | Cost / successful |
|---|---|---:|---:|---:|---:|
| 1× | planning baseline | 25,000 / 23,000 | $21,312.45 | $0.852498 | $0.926628 |
| 1× | provider degraded | 25,000 / 18,750 | $30,301.575 | $1.212063 | $1.616084 |
| 10× | planning baseline | 250,000 / 230,000 | $211,124.50 | $0.844498 | $0.917933 |
| 10× | provider degraded | 250,000 / 187,500 | $301,015.75 | $1.204063 | $1.605417 |
| 100× | planning baseline | 2,500,000 / 2,300,000 | $2,101,245.00 | $0.840498 | $0.913585 |
| 100× | provider degraded | 2,500,000 / 1,875,000 | $3,000,157.50 | $1.200063 | $1.600084 |

Under these assumptions, active review and support labor dominate the cost
stack. That is a sensitivity result, not evidence that the assumed labor rates,
review rate, or support demand are correct.

## Backtest against later actuals

Actuals must bind the exact `model_id` and `config_sha256`, and the observed
workflow counts must match the modeled scale/scenario. That prevents comparing
different workload volumes as though they were forecast error.

```json
{
  "schema": "hsm.company_os.cost_model_actuals.v1",
  "model_id": "company-os-planning-baseline-2026-09",
  "config_sha256": "sha256:<digest emitted by the model>",
  "observed_as_of": "2026-10-15",
  "observations": [
    {
      "scale": 1,
      "scenario_id": "planning_baseline",
      "attempted_workflows": 25000,
      "successful_workflows": 23000,
      "monthly_total_cost_usd": 0
    }
  ]
}
```

Replace the example `monthly_total_cost_usd` with the reconciled observed cost,
then run:

```bash
node scripts/company-os-cost-model.mjs \
  --actuals path/to/company-os-cost-actuals.json \
  --write runs/company-os-cost-model/backtest.json
```

The comparison reports signed prediction error, absolute percentage error, and
predicted versus observed cost per successful workflow. It remains descriptive
evidence; a backtest does not approve the release or prove future accuracy.

## Required calibration evidence

Before promotion, replace estimates with a dated window covering:

1. tenant and workflow counts, provider attempts, success/loss, tokens, and retries;
2. deployed compute/database configuration and invoices;
3. object bytes, retention deletions, egress, and observability ingestion;
4. third-party API charges;
5. active review seconds and support hours, with approved loaded labor rates;
6. a distinct later observation window for the backtest.

The scale study remains authoritative about what is still missing:
[`company-os-scale-forecasting-study-2026-08-30.md`](../research/company-os-scale-forecasting-study-2026-08-30.md).
