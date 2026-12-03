# Evidence delivery and events

The Company OS integration has an outbox for verified outcomes. Delivery must retain retries until the external service accepts the event with a valid receipt. An HTTP success without an acceptance receipt does not prove evidence was recorded. Idempotency and receipt behavior require end-to-end server verification.

No customer webhook subscription API, SDK, real-time SIEM export, or event delivery SLA is promised here. Define and test customer-facing event schemas and delivery semantics separately if pilot needs justify them.
