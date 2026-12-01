# Authentication

All Sentinel API requests must include a bearer token in the `Authorization` header.

```
Authorization: Bearer snk_live_...
```

## Key types

| Prefix      | Environment | Use                                                         |
| ----------- | ----------- | ----------------------------------------------------------- |
| `snk_live_` | Production  | Live traffic                                                |
| `snk_test_` | Test        | Sandbox: scores are computed but decisions are not enforced |

## Scopes

Keys are issued with one or more scopes. Request only the scopes your integration needs.

| Scope            | Description                              |
| ---------------- | ---------------------------------------- |
| `score:read`     | Submit score requests and read decisions |
| `outcome:write`  | Report outcome events                    |
| `entity:read`    | Read entity reputation history           |
| `entity:write`   | Manually adjust entity scores            |
| `webhook:manage` | Create and delete webhook endpoints      |

## Key rotation

Keys do not expire automatically. Rotate them from the dashboard or via the Management API. A grace period of 30 seconds is applied on rotation; both old and new keys are accepted during this window.

## Rate limits

| Plan       | Requests / second | Burst  |
| ---------- | ----------------- | ------ |
| Starter    | 100               | 250    |
| Growth     | 1 000             | 5 000  |
| Enterprise | Custom            | Custom |

Rate limit headers are returned on every response:

```
X-RateLimit-Limit: 1000
X-RateLimit-Remaining: 873
X-RateLimit-Reset: 1746400000
```
