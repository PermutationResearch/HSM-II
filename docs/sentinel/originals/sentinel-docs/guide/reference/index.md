# API Reference

Base URL: `https://api.sentinel.ai/v1`

All requests require an `Authorization: Bearer <key>` header. Responses are JSON. Errors follow the [error codes](/guide/reference/errors) schema.

## Endpoints

| Method   | Path                    | Description                              |
| -------- | ----------------------- | ---------------------------------------- |
| `POST`   | `/score`                | Score a request and get a trust decision |
| `POST`   | `/outcome`              | Report the outcome of a scored request   |
| `GET`    | `/entity/:id`           | Fetch entity reputation                  |
| `GET`    | `/entity/:id/score`     | Fetch trust score only                   |
| `GET`    | `/entity/:id/probation` | Fetch probation status                   |
| `POST`   | `/webhooks`             | Register a webhook endpoint              |
| `DELETE` | `/webhooks/:id`         | Remove a webhook endpoint                |

## Versioning

The API is versioned via the URL path (`/v1/`). Breaking changes are introduced with a new version prefix. Non-breaking additions (new response fields, new optional request params) are added without a version bump.

## Pages

- [Score endpoint](/guide/reference/score)
- [Trust tiers](/guide/reference/trust-tiers)
- [Webhooks](/guide/reference/webhooks)
- [Error codes](/guide/reference/errors)
