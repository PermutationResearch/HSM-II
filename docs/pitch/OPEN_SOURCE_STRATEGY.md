# HSM-II Open Source Strategy

## The Enterprise Pattern

Companies like Composio, Supabase, PostHog, and Neon all follow the same playbook:

**Public (open-source):**
- SDK / client libraries (how developers integrate)
- API documentation
- Example projects / quickstarts
- Self-host instructions (limited community edition)
- Schema / protocol definitions

**Private (proprietary):**
- Core engine / business logic
- Enterprise features (SSO, audit, RBAC, multi-tenant)
- Cloud infrastructure / deployment
- HITL learning algorithms
- Billing / licensing system

---

## Proposed Repository Structure

### Public: `github.com/hsm-ii/company-os-sdk`

What's here:
```text
company-os-sdk/
├── README.md                    # "The OS for AI agents" + quickstart
├── LICENSE                      # Apache 2.0 or MIT for SDK
├── docs/
│   ├── getting-started.md
│   ├── concepts/
│   │   ├── workflow-contracts.md    # Goal/Risk/Abort explained
│   │   ├── context-policies.md     # How context governance works
│   │   ├── hitl-learning.md        # How the system earns autonomy
│   │   └── openapi-connector.md    # Universal tool connectivity
│   ├── api-reference/
│   │   ├── workflows.md
│   │   ├── contracts.md
│   │   ├── context-policies.md
│   │   ├── hitl.md
│   │   └── connectors.md
│   └── self-host/
│       └── community-edition.md
├── sdks/
│   ├── python/                     # pip install hsm-company-os
│   │   ├── hsm_os/
│   │   │   ├── client.py           # API client
│   │   │   ├── contracts.py        # Contract builder helpers
│   │   │   ├── workflows.py        # Workflow management
│   │   │   └── types.py            # Typed models
│   │   ├── pyproject.toml
│   │   └── README.md
│   ├── typescript/                 # npm install @hsm-ii/company-os
│   │   ├── src/
│   │   │   ├── client.ts
│   │   │   ├── contracts.ts
│   │   │   ├── workflows.ts
│   │   │   └── types.ts
│   │   ├── package.json
│   │   └── README.md
│   └── rust/                       # crate: hsm-company-os
│       ├── src/
│       │   ├── lib.rs
│       │   └── client.rs
│       └── Cargo.toml
├── examples/
│   ├── python/
│   │   ├── basic_workflow.py
│   │   ├── openapi_ingest.py
│   │   ├── contract_enforcement.py
│   │   └── hitl_learning.py
│   ├── typescript/
│   │   ├── basic-workflow.ts
│   │   ├── langchain-integration.ts
│   │   └── crewai-integration.ts
│   └── curl/
│       └── quickstart.sh           # Raw curl commands
├── integrations/
│   ├── langchain/                  # LangChain adapter
│   ├── crewai/                     # CrewAI adapter
│   ├── autogen/                    # AutoGen adapter
│   └── eliza/                      # ElizaOS adapter
├── openapi-specs/
│   └── company-os-api.yaml         # Our own OpenAPI spec (dogfooding)
└── CONTRIBUTING.md
```

### Private: `github.com/hsm-ii/company-os` (this repo, made private)

What stays private:
```text
company-os/                          # This current repo
├── src/
│   ├── company_os/
│   │   ├── openapi_connector.rs     # Core connector engine
│   │   ├── workflow_state.rs        # State machine
│   │   ├── workflow_contract.rs     # Contract enforcement
│   │   ├── context_policy.rs       # Context governance
│   │   ├── hitl_scheduler.rs       # HITL learning algorithm
│   │   └── ...                     # All other core modules
│   └── ...
├── migrations/                      # Schema (some published in docs)
├── infrastructure/                  # Deployment, Docker, K8s
└── scripts/                         # Internal tooling
```

### Private: `github.com/hsm-ii/company-os-cloud`

Cloud-specific:
```text
company-os-cloud/
├── terraform/                      # Infrastructure as code
├── billing/                        # Stripe integration, metering
├── auth/                           # SSO, RBAC, multi-tenant isolation
├── observability/                  # Grafana dashboards, alerts
└── deploy/                         # CI/CD, blue-green, canary
```

---

## What Goes Public vs Private — Decision Matrix

| Component | Public? | Rationale |
|-----------|---------|-----------|
| API contract (OpenAPI spec) | Yes | Developers need to know how to call us |
| SDK client libraries | Yes | Lower adoption friction |
| Contract schema definition | Yes | Let people understand the model |
| Context policy schema | Yes | Transparency builds trust |
| HITL preference schema | Yes | People need to configure it |
| Core Rust engine | **No** | This is the product |
| Learning algorithm | **No** | Competitive moat |
| Context scoring logic | **No** | Differentiator |
| SSRF protection details | **No** | Security-through-obscurity (partial) |
| Enterprise auth/RBAC | **No** | Enterprise tier feature |
| Multi-tenant isolation | **No** | Cloud infrastructure |
| Billing/metering | **No** | Business logic |

---

## Community Edition vs Enterprise

### Community Edition (self-hostable, limited)

- Workflow state machine (full)
- OpenAPI connector (full)
- Context policies (basic: 3 policies max per company)
- HITL scheduler (basic: no learning, manual-only preferences)
- Contracts (full schema, basic evaluation)
- Single-tenant only
- No SSO
- Community support

### Enterprise (cloud or self-hosted licensed)

- Everything in Community
- Unlimited context policies
- HITL learning algorithm (auto-adjusting preferences)
- Multi-tenant isolation
- SSO (SAML, OIDC)
- Audit log export
- SLA + dedicated support
- Workflow marketplace access
- Advanced contract evaluation (custom check functions)

---

## Licensing

| Component | License |
|-----------|---------|
| SDKs + client libraries | MIT |
| Documentation | CC BY 4.0 |
| Examples + integrations | MIT |
| Community Edition binary | BSL (Business Source License) — converts to Apache 2.0 after 3 years |
| Core engine source | Proprietary |
| Cloud platform | Proprietary (SaaS) |

**BSL model** (same as Sentry, CockroachDB, HashiCorp):
- Free to use for any purpose
- Cannot offer it as a hosted service competing with us
- Converts to full open source after 3 years
- Builds trust without giving away the business

---

## GitHub Profile Strategy

### `github.com/hsm-ii` organization

**Pinned repos (in order):**
1. `company-os-sdk` — "SDKs and docs for HSM-II Company OS" (stars target)
2. `company-os-examples` — "Integration examples for LangChain, CrewAI, AutoGen"
3. `awesome-agent-contracts` — "Curated list of workflow contract templates by industry"
4. `openapi-connector-specs` — "Pre-verified OpenAPI specs for popular APIs"

**Profile README:**
> ## The Operating System for AI Agents
>
> HSM-II Company OS gives your AI agents context governance, workflow contracts,
> and human-in-the-loop approvals — so corrections from use are recorded,
> reviewed, and never applied silently.
>
> [Get Started](../company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md) ·
> [API Reference](../company-os/ONE_RUNTIME_API.md) · Book a Demo

---

## Migration Plan (from current state)

### Week 1: Separate concerns
- [ ] Make current repo private
- [ ] Create `hsm-ii` GitHub org
- [ ] Create `company-os-sdk` public repo
- [ ] Write OpenAPI spec for our own API (dogfood the connector)

### Week 2: SDK development
- [ ] Python SDK (typed client, contract builder)
- [ ] TypeScript SDK (same)
- [ ] Publish to PyPI and npm

### Week 3: Documentation + examples
- [ ] Getting started guide
- [ ] Concept docs (contracts, policies, HITL)
- [ ] Integration examples (LangChain, CrewAI)
- [ ] Self-host community edition docs

### Week 4: Launch public presence
- [ ] Polish README with diagrams
- [ ] Record demo GIF for repo header
- [ ] Submit to HackerNews / Reddit
- [ ] Start collecting GitHub stars

---

## Key Principle

**Open the interface, close the implementation.**

Developers interact with the SDK (open). The SDK calls the API (documented). The API runs the engine (closed). This is exactly what Stripe, Twilio, and every successful developer-infrastructure company does.

The open-source layer exists to:
1. Lower adoption friction (nobody reads docs without runnable code)
2. Build community trust (they can see the contract, read the types)
3. Enable integrations (LangChain adapter makes us discoverable)
4. Create a flywheel (community-contributed contract templates → marketplace)

The closed layer exists to:
1. Protect the moat (learning algorithms, scoring logic)
2. Enable enterprise pricing (SSO, RBAC, multi-tenant)
3. Fund development (cloud margin > self-host support revenue)
