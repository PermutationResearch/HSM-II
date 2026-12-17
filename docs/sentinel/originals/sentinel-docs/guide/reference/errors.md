# Error Codes

All errors return a JSON body with `error` and `code` fields, and an appropriate HTTP status code.

```json
{
  "error": "Invalid API key.",
  "code": "auth_invalid_key",
  "request_id": "req_err_4f2a"
}
```

## HTTP status codes

| Status | Meaning                                               |
| ------ | ----------------------------------------------------- |
| `200`  | Success                                               |
| `400`  | Bad request: malformed body or missing required field |
| `401`  | Unauthorized: invalid or missing API key              |
| `403`  | Forbidden: key lacks required scope                   |
| `404`  | Not found: entity or resource does not exist          |
| `422`  | Unprocessable: valid JSON but invalid field values    |
| `429`  | Rate limit exceeded                                   |
| `500`  | Internal server error                                 |
| `503`  | Service temporarily unavailable                       |

## Error codes

| Code                      | Status | Description                               |
| ------------------------- | ------ | ----------------------------------------- |
| `auth_missing_key`        | 401    | `Authorization` header not present        |
| `auth_invalid_key`        | 401    | Key not recognized or revoked             |
| `auth_insufficient_scope` | 403    | Key does not have the required scope      |
| `param_missing`           | 400    | Required parameter absent                 |
| `param_invalid`           | 422    | Parameter present but value is invalid    |
| `entity_not_found`        | 404    | No entity exists for the given identifier |
| `rate_limit_exceeded`     | 429    | Too many requests: back off and retry     |
| `internal_error`          | 500    | Unexpected server error                   |
| `service_unavailable`     | 503    | Sentinel is temporarily degraded          |

## Handling errors

Retry `500` and `503` errors with exponential backoff. Do not retry `4xx` errors: they indicate a client-side issue that will not resolve on retry.

```typescript
async function scoreWithRetry(params, retries = 3) {
  for (let i = 0; i < retries; i++) {
    const res = await sentinel.score(params);
    if (res.ok) return res.json();
    if (res.status < 500) throw new Error(await res.text()); // don't retry
    await sleep(1000 * 2 ** i); // exponential backoff
  }
  throw new Error("Sentinel unavailable after retries");
}
```
