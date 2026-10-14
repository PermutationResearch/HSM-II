# Authentication

The current Company OS native adapter sends `x-api-key` to its configured reputation server. Keep the key server-side; do not embed it in browser code or URL query parameters. The adapter disables redirects to avoid sending credentials to another origin.

Set `HSM_REPUTATION_API_URL` to an operator-provided base URL and `HSM_REPUTATION_API_KEY` to its provisioned key. There is no verified self-service key dashboard, key-prefix convention, rotation grace period, or published plan-based rate limit in this consumer contract. The pilot server's tenant isolation, scopes, rotation, quotas, and outcome authorization must be verified before customer onboarding.
