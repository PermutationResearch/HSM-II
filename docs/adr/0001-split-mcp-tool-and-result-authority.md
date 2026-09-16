---
status: accepted
---

# Split MCP tool behavior and result-envelope authority

Executable TypeScript definitions own MCP tool identity, behavior, inputs, authority classification, and handlers, while `schemas/company_os_result.v1.json` owns the cross-language result envelope. A single static manifest cannot faithfully express contextual confirmation and local handlers, while making a TypeScript-only schema authoritative would weaken portability for non-TypeScript consumers.
