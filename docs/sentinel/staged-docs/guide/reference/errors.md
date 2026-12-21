# Unavailable and invalid evidence

Network failures, timeouts, missing credentials, non-success responses, invalid JSON, missing required fields, and out-of-range score/confidence should produce an unavailable observation. Display that state explicitly. Do not label missing evidence ready or trusted.

Existing authorization and approval policy remain in force during observation. The external server's HTTP error schema, quotas, retry guidance, and operational incident behavior require pilot verification; this guide does not invent status-code guarantees.
