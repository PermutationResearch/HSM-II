# Private pilot quickstart

Obtain the server URL and key from the deployment owner. No public service endpoint is advertised by this guide. Keep the initial pilot in observation mode and retain existing authorization.

```bash
# Set these through your server-side secret/configuration system.
# SENTINEL_BASE_URL is the deployment owner's actual base URL.
# SENTINEL_API_KEY is a privately provisioned key.
curl --get "$SENTINEL_BASE_URL/api/sentinel/reputation" \
  --header "x-api-key: $SENTINEL_API_KEY" \
  --data-urlencode 'query=tool:acme:search:v1'
```

Illustrative native response, not a live observation:

```json
{
  "combinedScore": 35,
  "confidence": 0.5,
  "evidenceStatus": "thin_file",
  "reasonCodes": ["example_insufficient_verified_history"],
  "modelVersion": "example-model-version"
}
```

A positive score with thin evidence remains a review candidate. `wouldRoute` is derived by the Company OS adapter; it is not a required external response field. Do not gate actions using score alone.

Validate completed work → verified outcome → accepted receipt → reputation update → advisory route using your pilot deployment. The external verified-outcome endpoint and its authentication/idempotency behavior require server verification before publishing a customer example.

See [authentication](authentication.md), [the native contract](reference/score.md), and [review routing](reference/trust-tiers.md).
