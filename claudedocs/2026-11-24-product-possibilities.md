# Product possibilities

Company OS, Hearth, agent-me, Research Chat, Private Chat, Sentinel and GEOSITION AI. Written 2026-11-24.

## How to read this

- Every item is something that **could be built or sold**. It is not a claim that it exists.
- `[uses: …]` names parts that already exist in code. Items without it need mostly new work.
- Each product starts with a **Today** box: what the code and docs show, with the maturity they state. Most parts are prototypes or private previews, and "in code" rarely means "available to customers".
- Evidence came from read-only inventories of each repository on 2026-11-24 (source, docs and branch contents), plus the Company OS work in this session. Where a capability lives only on one branch, the branch is named.

---

## 1. Company OS

**Today.** A governed agent runtime. Agents plan and carry out work through tools, tasks and shared company memory, exposed over MCP and scored with eval packs. Memory combines full-text search, pgvector embeddings, a knowledge graph ranked with personalized PageRank, and recency, and plans the retrieval for each query. Community summaries cite the memories they draw on. Policy rules and human approvals run before agents act. Recorded events are signed with Ed25519, and secrets are redacted before they reach memory. The Console has about 65 workspace pages.

- **Maturity.** The release gate is blocked and the product is an invite-only private preview. All 13 core capabilities are "must-prove" (`docs/company-os/supported-capabilities.json`, dated 2026-09-16). A live run on 2026-11-23 showed principal sign-in failures. The two commits from this session fix what blocked diagnosis (the probe's company lookup and the Console's masked error), not the failures themselves.
- **Live outside the core.** MailOps for Velora, plus the funding radar, obligations ledger, field-sales and call tools over MCP.

### 1.1 Back-office agents

Each one takes work in, opens a case, makes a task and drafts the result. A person approves anything that leaves the company.

- **Accounts payable clerk**: invoices from email, matching to purchase orders and receipts, duplicate flags, a proposed payment batch. [uses: finance-controller skill, obligations ledger]
- **Collections**: invoices tracked by age, reminders, payment plans, Interac request-to-pay links. [uses: Velora request-to-pay]
- **Month-end close**: categorizing, reconciling, the close checklist, the accountant's packet.
- **Expense reports**: receipts from mail or photos, a policy check, a reimbursement proposal.
- **Payroll prep**: hours gathered and exceptions flagged, handed to the payroll provider. Running payroll stays with a person.
- **Sales-tax prep**: GST/QST working papers each period. Filing stays with a person.
- **Procurement and vendor compliance**: quote comparison, insurance and CNESST certificates, chasing them before they expire. [uses: obligations ledger]
- **Contract desk**: key clauses, renewal and notice dates, redlines. Signing waits for a person.
- **Corporate secretary**: minutes, resolutions, registers, reminders for the REQ annual update. [uses: verification pack tools, obligations ledger]
- **Permits and licences calendar**: renewals, inspections, filings. [uses: obligations ledger]
- **Recruiting coordinator**: screening, interview scheduling, reply drafts. Offers and rejections wait.
- **Onboarding and offboarding**: app access granted and removed through connectors, each change approved. [uses: OpenAPI connectors]
- **IT helpdesk**: triage, how-to answers, access requests routed for approval.
- **Support desk**: triage and answers drafted from the knowledge base. Refunds and credits wait.
- **Returns desk**: eligibility checks, labels, refund proposals.
- **Inventory reorder**: stock levels turned into purchase-order drafts.
- **Field dispatch**: technician schedules, site access, parts. [uses: maintenance-dispatcher skill]
- **Incident reports**: workplace incidents written up and CNESST forms drafted.
- **Travel and events**: itineraries and bookings proposed. Purchases wait.
- **Translation desk**: French and English versions for Bill 96 duties, with human review.
- **Public-tender bid desk**: watches SEAO and CanadaBuys, writes a go/no-go memo, a requirement checklist and the bid. Submitting waits. [uses: funding radar]
- **Grant writer**: application drafts and the reports owed after a grant is won. [uses: funding radar, obligations ledger]

### 1.2 Vertical packs

A pack bundles skills, world definitions and an eval pack for one industry.

- **Property and condo management** (Velora, generalized). [uses: Gestion Velora pack, MailOps]
- **Trades and construction**: requests for information, change orders, submittals, subcontractor compliance.
- **Accounting firms**: chasing client documents, tax-season intake, engagement letters.
- **Law firms**: intake, conflict checks, court and limitation deadlines.
- **Insurance brokers**: renewals, certificate requests, claim intake.
- **Real-estate brokers**: lead follow-up, booking showings, offer paperwork.
- **Clinics and dental offices**: bookings, forms, insurer paperwork. Health-privacy rules make this the hardest pack.
- **Nonprofits**: donors, grants, board packs.
- **Restaurants and hospitality**: supplier orders, staff schedules, inspection checklists.
- **Small manufacturers**: purchase orders, quality records, maintenance logs.
- **Trucking and logistics**: dispatch, driver documents, compliance dates.
- **Daycares and schools**: parent messages, subsidy paperwork, staff ratios.
- **Municipalities**: permit intake, council minutes, citizen requests.
- **Agencies**: briefs, client approvals, time tracking and invoicing.
- **Online shops**: orders, support, returns, supplier mail.
- **Startups**: support, billing and investor updates in one pack.

### 1.3 Customer-facing agents

These act toward the outside world, so approval is the selling point.

- **Website or SMS intake**: answers questions, quotes and books appointments. Prices and commitments wait for a person.
- **Phone agent**: reminders and follow-up calls. Consent rules and CRTC calling rules apply. [uses: `call_session_propose`, `call_consent_record`, `call_recording_ingest`]
- **Client portal agent**: each of a firm's customers gets an agent limited to their own records. [uses: `CUSTOMER_PERSONAL_AGENT_ACCESS.md`]
- **Proposal and quote builder**: works within price limits you set. [uses: field-sales skill]
- **Status updates**: order and case updates drafted from the task ledger.
- **Review replies**: drafts answers to public reviews. Posting waits.
- **Feedback follow-up**: survey answers and complaints routed to their owners.

### 1.4 Executive intelligence

- **Daily operator brief**: obligations at risk, sales pipeline, cash, and what you're waiting on from others. [uses: obligations brief]
- **Meeting to commitments**: call transcripts turned into tasks and ledger entries. [uses: call transcript tools]
- **Decision journal**: records decisions and their outcomes, then scores how good the calls were. [uses: decision-calibration family]
- **Council**: several agents argue a decision before a person makes it. [uses: council page]
- **Scenario lab**: what-ifs for runway, hiring and pricing. [uses: scenario-lab family]
- **Radar**: ranked next moves, each with its evidence. [uses: radars family]
- **KPI narrative**: weekly numbers explained, with sources. [uses: goal-coverage KPI]
- **Regulatory-change radar**: new rules such as Loi 25, Bill 96 and sector rules, mapped to the company's obligations.
- **News and competitor radar**. [uses: news page]
- **Risk register**: each risk tied to evidence and an owner.
- **Board and annual-meeting packs**. [uses: verification pack tools]

### 1.5 Answers with sources

- **Security questionnaires and RFPs**: an answer with a citation for every question, approved before sending.
- **Data-room assistant**: answers buyer or investor questions, with every number checked against its source.
- **Report fact-checker**: investor updates, decks, press releases and ESG figures checked against the ledger. [uses: claim check]
- **"Ask the company"**: search across mail, documents and tasks, showing where each answer came from. [uses: company search page]
- **Policy and procedure Q&A** for staff.
- **"Why did we decide X?"**: rebuilds the reasoning from the knowledge graph and recorded decisions.
- **Expert finder**: works out who knows what, using personalized PageRank over the work history.
- **Account and project briefs**: community summaries centered on one client or project.
- **Contradiction and stale-document finder**. [uses: memory admission conflict detection]
- **Onboarding curriculum**: a reading path for each role. [uses: learn page]
- **Procedures from real work**: agent traces promoted into reviewed skills. [uses: trace-to-skill promotion]
- **Voice notes to verified tasks**. [uses: voice page]
- **E-discovery support**: event timelines, a first pass at privilege review, legal-hold collection.
- **Compliance evidence collector**: SOC 2 or ISO 27001 controls mapped to the documents that prove them.

### 1.6 Privacy and data rights

- **Data-subject requests** under Loi 25 and GDPR: finds every memory about a person and proposes an export or deletion, with a signed record.
- **Retention rules**: scheduled expiry proposals, each with a receipt.
- **Personal-data map**: where personal data sits across memory and connectors.
- **Privacy impact assessment drafts** (Loi 25 EFVP).
- **Breach and incident register**.
- **Redaction proxy for LLM traffic**: secrets and personal data removed before a prompt leaves the company.

### 1.7 Security testing and governance evidence

- **Red-teaming agents that take actions**, run with Hearth and Sentinel.
- **Memory-poisoning tests**.
- **Model-upgrade gate**: rerun evals and attacks before switching models. [uses: eval packs, model-parity probe]
- **AI governance evidence pack**: for ISO/IEC 42001 audits, or for the EU AI Act's logging and human-oversight duties.
- **Incident reconstruction** from the signed journal.
- **Production log conformance monitor**: checks live journals against a formal model all the time.
- **Public trust page** of signed evidence.
- **Evidence for AI insurers**. Speculative: the market is young.

### 1.8 Infrastructure for other builders

- **MCP approval gateway**: read tools pass through, write tools need a passkey approval, every call is logged and redacted. [uses: passkeys, approvals and receipts, redaction]
- **Approval-inbox API** with signed receipts.
- **Signed action ledger**.
- **Credential broker**: agents act without ever seeing secrets. [uses: credential-gateway service]
- **Memory and retrieval API or MCP server**.
- **Claim-check API**.
- **Decision engine API**. [uses: `company_decision_solve`]
- **Workflow compiler**: turns a plan into a governed pipeline. [uses: workflows, dynamic plans, Executable Plan IR]
- **Automation packages** others can install, versioned. [uses: daemons page]
- **Scheduled jobs with approvals**. [uses: routines]
- **Governed coding fleet**: agents open pull requests; merges wait for a person. [uses: VCS broker, Hearth]
- **Governed browser and desktop automation** for old web portals and desktop apps. [uses: desktop-control family]
- **Agent roster and hiring**: roles, budgets, squads. [uses: hire and squads pages]
- **Spend limits** per company, agent and run. [uses: gateway spend caps, costs page]
- **Model governance**: parity tests before a company adopts a model. [uses: model governance, parity probe]
- **Prompt and skill optimization** on real traces. [uses: GEPA page, agent-me]
- **Eval as a service** and **retrieval eval as a service**.
- **Bridge for outside agents**: Codex, Claude Code and others act under Company OS rules. [uses: ACP server mode, `OUTSIDE_AGENTS.md`]
- **Embeddable agent core**: the governed runtime running inside another app. [uses: `EMBEDDABLE_AGENT_CORE_ADOPTION.md`]

### 1.9 Building and creative work

- **Company website builder**: clone a site from source, edit it, publish after approval. [uses: web-clone]
- **Presentation video**: record, edit, import. [uses: Openvid]
- **Ad production**. [uses: Remotion company-ad skill]
- **Social posts and newsletters**: drafts and a content calendar. Publishing waits.

### 1.10 Finance and markets (most regulated)

- **Treasury and cash operations**: the agent proposes, a person executes.
- **DAO or crypto treasury**: the agent drafts multisig transactions and the signers approve. [uses: `SOLANA_FINANCE_MCP.md`]
- **Spend anomaly and expense audit**.
- **Research desks** for vendors, companies or tokens. [uses: Research Chat, `evm-token-due-diligence` skill]
- **Strategy lab with gated orders**: paper trading first. AMF and CIRO licensing questions come before any live trading.

### 1.11 Personal and small business

- **Household OS**: bills, renewals, tax paperwork, groceries. [uses: `epicerie` skill]
- **One-person MailOps**: inbox plus calendar.
- **Freelancer back office**: invoices, time tracking, GST/QST set-asides.
- **Job-search agent**: applications drafted. Sending waits.
- **Personal CRM**: relationships and follow-ups.

### 1.12 Business models

- **Pack marketplace** with eval scores. [uses: marketplace page, `UNIVERSAL_COMPANY_OS_PACKS.md`]
- **White label** for MSPs and accounting firms.
- **Canadian hosting or on-premises** installs.
- **Per-role "agent employee" pricing**.
- **Pricing per approved action**.
- **Implementation services and operator training**.
- **Sales demo mode**. [uses: `INVESTOR_DEMO_MODE.md`]

**Where to start.** (1) The MCP approval gateway: mostly built, and sells to developers without a vertical. (2) Security questionnaire and RFP answering: uses retrieval, claim checking and approval at once, and buyers already pay for it. (3) The property-management pack, with Velora as the reference customer.

**Settle first.**

- Principal sign-in: a live run stopped on HTTP 401s and a stale tenant principal.
- Release evidence: the lighthouse cases and the eval matrix.
- Per-role document permissions in retrieval.
- Errors the Console still turns into the wrong message. The binding-check case is fixed in `f06e1682e`.

---

## 2. Hearth

**Today.** Self-hosted development machines (`~/hearth`).

- **Machines.** Persistent Firecracker microVMs on ZFS that can be created, started, stopped, resized, cloned, shared and deleted. Human and agent logins are unprivileged, and guests have no sudo. Each machine has an egress proxy with an operator allowlist.
- **Built-in agent.** Threads, a task graph, teammates, scheduled routines, notes, a board and an inbox. Its tools are bash, edit, LSP/DAP, expose_port, fleet, integration_run and desktop.
- **Approvals and audit.** Auto or ask modes, plus team rules that deny, ask or allow per tool. A journal and a hash-chained audit log record every action.
- **Fleets and Heartbox.** Fleets of disposable workers. Heartbox is a sandbox bound to a repository, with exec, diff, review, export, import and undo.
- **Surfaces.** An HTTP API (`/api/v1`), an MCP endpoint and a React console.
- **Models and runtimes.** Anthropic, OpenAI-compatible, OpenAI Responses and self-hosted models. Runtimes are builtin, Codex and Claude agent.
- **Sign-in.** OIDC, short-lived SSH certificates, device codes, and Secure Enclave SSH keys on macOS.
- **Also present.** Agent wallets with purchase approvals, an integration factory, an ACP adapter, and an AMD SNP transport that is comparison-only (no TEE guarantee).
- **On `feat/integration-candidate` only** (not on `main`, not in the checked-out branch): the `hearth-approval` crate with Kani proofs and journal replay against the model.
- **Maturity.** The README says it's a prototype repair candidate, not production-verified. The jailer has never run on a real host. Only aarch64 images have booted; x86_64 is unqualified. Guest outbound networking and the in-guest firewall are off. Payments are unqualified. Release is blocked.

### 2.1 Developer and team products

- **Personal cloud dev box**: a persistent machine you SSH into, with agents built in. [uses: machine lifecycle, SSH certificates]
- **Team development environments**: shared machines, accounts and audit. [uses: teams, audit]
- **Pull-request review sandboxes**: one Heartbox per pull request, with diff, review and undo. [uses: Heartbox]
- **Preview environments**: one exposed port per branch. [uses: expose_port]
- **New-hire machines**: clone a ready-made machine for each new hire. [uses: clone]
- **Classroom and bootcamp labs**: one resettable machine per student.
- **Interview and take-home environments**: the candidate works in a recorded machine. [uses: journal]
- **Bug reproduction boxes**: share a machine that holds the failing state. [uses: share, clone]
- **Pair programming with an agent teammate**. [uses: teammates, threads]

### 2.2 Agent hosting and safety

- **A safe home for coding agents**: Codex, Claude Code or the built-in agent inside a VM, with approval rules. [uses: runtimes, approval rules]
- **Agent fleets**: tasks queued across disposable workers. [uses: fleet]
- **Background agents per repository**: scheduled routines prepare fixes overnight, and pull requests wait for a person. [uses: routines, Heartbox]
- **One approval inbox for agent actions**. Today the console inbox is only notifications, and a design draft exists (`claudedocs/hearth-approval-inbox-design.md`). [uses: approval rules]
- **A formally checked approval path** as a selling point. [uses: `hearth-approval` Kani proofs and journal replay, once merged]
- **Agents with controlled network access**: an allowlist per machine. [uses: hearth-egress]
- **Audit trail for compliance**: who did what, and when, for every agent action. [uses: hash-chained audit]
- **Agent purchasing with approval**. [uses: wallets, purchase approve and submit]
- **Hardware-key signing for sensitive actions**. [uses: Secure Enclave keys]
- **Desktop automation inside a VM**: old desktop apps operated inside a box. [uses: desktop tool; submit and coordinate-click not built]

### 2.3 Security and research

- **Red-team targets**: Sentinel attacks agents running in Hearth, and the journal records what they did.
- **Agent benchmark harness**: eval tasks run in identical machines. [uses: fleet]
- **Reproducible research compute**: pinned images and a journal of every command.
- **Untrusted-code detonation box**: only after real isolation is qualified (the jailer on real hardware).
- **Confidential computing on AMD SEV-SNP**: later, once real hardware is qualified. [uses: owned-SNP transport]

### 2.4 Platforms on top

- **Execution backend for Company OS**: governed tasks run inside Hearth machines.
- **Run tools for Research Chat**. [uses: `hearth-mcp-server.mjs` in the research desk]
- **Connector building as a service**: build and test integrations in sandboxes. [uses: integration factory]
- **MCP host**: expose a machine's tools to any MCP client. [uses: hearth-mcp-http]
- **Self-hosted appliance**: a NixOS and ZFS box sold to small firms.
- **Managed hosting**: Hearth per customer on bare metal.

### 2.5 Business models

- **Open core** with paid support. The repo's license is reported to be MIT with a rider that excludes OpenAI and Anthropic, which makes it non-OSI. Check what that rider allows before choosing a model.
- **Hosted pricing per machine-hour**.
- **Enterprise on-premises** with the audit features.

**Where to start.** (1) A safe home for coding agents (approvals, audit and egress control), which is Hearth's strongest fit. (2) Pull-request review sandboxes with Heartbox. (3) The execution backend for Company OS.

**Settle first.**

- Run the jailer on a real host and qualify x86_64.
- Turn on guest networking and the firewall.
- Merge `hearth-approval` into `main`.
- Merge the deepsec fixes (`fix/deepsec-findings`, local).
- Decide what the license rider means for distribution.

---

## 3. agent-me

**Today.** An open-source (MIT) platform in `~/agent-me`, public at PermutationResearch/agent-me.

- **Trace Studio** runs in the browser only. It reads, reviews, edits and redacts agent traces and exports the selected records.
- **Sources:** Claude Code, Codex, OMP/Pi, agent-trace NDJSON, normalized JSON and trace-pack v1.
- **Redaction:** credentials, tokens, keys, emails and home paths.
- **Market side:** pack validation and checksums, a value estimate from a draft rate card, submission, buyer review and priced offers.
- **GEPA optimization** with local Ollama, or free OpenRouter models with explicit consent.
- **A 10-tool MCP server**, plus chat and collaboration APIs.
- **An opt-in private workspace:** memory, identity, relationships, learning sources, retention, portability, erasure, audit and a disclosure policy.
- **Other:** a corpus reader, Docker, and a Cloudflare Worker for intake.
- **Maturity.** Localhost only; the public endpoint is turned off. There are no payments, accounts or legal agreement. Estimates are not offers, and a payout can be zero. GEPA scores are model-judged proxies.

### 3.1 Trace data marketplace

- **Trace market**: contributors sell reviewed traces to labs and eval builders. [uses: submission, buyer review, offers]
- **Data cooperative**: pooled traces, with revenue shared by contribution.
- **Trace bounties**: buyers ask for traces of specific tasks or tools, and contributors fill them.
- **Curated datasets** by domain, such as coding, research and operations. [uses: trace-pack v1]
- **Eval sets from real work**: real task traces turned into eval cases.
- **Consent and provenance records**: proof of where each trace came from. [uses: hashes, line coordinates]

### 3.2 Self-improvement for people and teams

- **Personal prompt and skill optimizer**: GEPA on your own traces. [uses: optimization]
- **Team skill library**: the best traces promoted into shared skills.
- **Agent habit report**: where your agent wastes tokens, loops or fails.
- **Cost coach**: token and tool spend by task type.
- **Harness generation from traces**. On the roadmap, not built.
- **Small-model distillation from your traces**. On the roadmap, not built.

### 3.3 Trace hygiene tools

- **Standalone redaction tool**: scrub secrets and personal data from logs before sharing them. [uses: trace redaction]
- **Secret-leak scanner for agent logs**.
- **Compliance export**: a redacted record of what an agent saw and did.

### 3.4 Personal AI twin

- **Private memory workspace**: what you know, who you know and how you work. [uses: personal workspace]
- **Portable memory**: move it between Claude, Codex and other agents. [uses: portability]
- **Disclosure policy**: decide what each agent may know about you. [uses: disclosure policy]
- **Learning journal**: sources taken in, with retention and erasure. [uses: learning, retention, erasure]

### 3.5 Integrations

- **MCP in every harness**: discover, extract and review traces from inside Claude Code or Codex. [uses: 10 MCP tools]
- **Company OS bridge**: trace exports feed skill promotion. [uses: `AGENT_ME_MEMORY_BRIDGE.md`]
- **Curated finance-agent dataset** from Research Chat traces, subject to licences.

### 3.6 Business models

- Marketplace take rate.
- Buyer subscriptions.
- Private deployment for companies mining their own traces.
- Open source plus a hosted version.

**Where to start.** (1) The redaction and review tool, free, which builds supply. (2) A team prompt and skill optimizer. (3) The marketplace, once legal terms exist.

**Settle first.**

- A licence and agreement for selling traces.
- Payouts and accounts.
- Rate limits.
- Withdrawal that also purges backups.
- Identity checks for buyers.
- Your own trace archive stays private (owner decision, 2026-11-19).

---

## 4. Research Chat

**Today** (`origin/main`; this branch is behind). A single-owner market research desk that runs locally on 127.0.0.1.

- **Chat.** A turn gate decides before each loop whether to answer, ask for clarification, decline or escalate. It never places orders. A tool map loads only the tool groups a question needs. `run_code` runs code over read-only tools.
- **Series studies.** Base rates, rule search and scoring, backtests with fees, regimes, correlation, a train/test time split and a count of rules tried. Hypotheses can be frozen and graded only on later data.
- **Strategy search.** Forest engine, threshold audit and lookback sensitivity.
- **Answer quality.** Claim checking with numeric grounding, plus cross-venue comparisons.
- **Outputs.** Watches with alerts, charts and PDF reports, memory and handoff, and side-by-side model comparison.
- **Providers.** Anthropic, OpenAI, xAI and Ollama, plus Codex, Claude and Grok subscriptions.
- **MCP.** A 13-tool starter set with `load_tools`, a read-only connector, and Hearth run tools.
- **Signed answers.** Owned-SNP signed answers and a Solana memo record (quotes are synthetic so far), plus Tinfoil.
- **46 data sources:**
  - Exchanges: Binance, Coinbase, Kraken, Deribit, OKX liquidations, Hyperliquid, Backpack, Thalex, Greeks.live RFQ.
  - Derivatives data: Coinalyze, CEX funding.
  - On-chain and DeFi: Aave, Morpho, DefiLlama, DexScreener, Meteora, Pump.fun, Solana tokens, Robinhood Chain, BGeometrics, Bitview.
  - Prediction markets: Polymarket, Kalshi.
  - Macro: FRED, Bundesbank, Frankfurter FX, STOXX, a macro board.
  - Stocks and news: Yahoo charts and headlines, yfinance, the Nasdaq calendar and halts.
  - ETF flows: TFTC.
  - Sports: ESPN.
  - Other: CoinGecko and more, plus owner-only feeds.
- **Maturity.** Single user and local. Hosted use is blocked by data licences: exchange data is for personal use only, Yahoo bans commercial reuse, and FRED needs consent. No hosting phase has started. The `run_code` sandbox can be escaped. The UI's "Market Desk" name and look reconstruct a third-party site and must be replaced before release.

### 4.1 Consumer and prosumer research

- **Hosted research chat**: pay per use or bring your own API key. [uses: hosting and billing plan]
- **Crypto derivatives desk**: funding, basis, liquidations, options flow. [uses: exchange and derivatives sources]
- **Prediction-market analyst**: odds compared with history and news. [uses: Polymarket, Kalshi]
- **Macro brief**: a daily cited summary of rates, FX and calendars. [uses: FRED, Bundesbank, calendars]
- **Event desk**: earnings, trading halts and calendar alerts with context. [uses: Nasdaq calendar and halts]
- **DeFi yield and lending comparison**: rates across venues, including round-trip cost. [uses: market comparison]
- **Token due diligence**: on-chain data combined with the due-diligence skill.
- **Sports-odds research**. Check gambling-law limits first. [uses: ESPN, prediction markets]
- **Personal watchlist with alerts**. [uses: watch desk]

### 4.2 Quant and strategy tools

- **Strategy finder with an overfitting guard**: it counts rules tried and grades frozen hypotheses. [uses: series compute]
- **Backtests as a service**, with fees and regimes.
- **Hypothesis registry**: register an idea first, grade it on later data.
- **Strategy sensitivity reports**. [uses: lookback sensitivity, threshold audit]
- **Paper-trading journal**, with no execution.

### 4.3 Trust as the product

- **Research where every number is checked**: each figure verified against source data. [uses: claim check, numeric grounding]
- **Signed answers with a public record**: tamper-evident research reports. [uses: owned-SNP, Solana memo]
- **Research audit trail** for funds and compliance teams.

### 4.4 Data and API products

- **Hosted read-only research MCP** for other agents. [uses: MCP starter set, read-only connector]
- **Unified market data API**, limited by licences.
- **Report and PDF generation API**. [uses: PDF reports]
- **Data-feed health monitor**: which feeds are stale or broken.

### 4.5 Business-to-business

- **White-label desk** for brokers, exchanges and newsletters. An exchange can license its own data.
- **Analyst and newsletter copilot**: drafts with checked numbers.
- **Fund research assistant**, using the fund's own licensed data.
- **Education**: teaching backtesting pitfalls with live examples.

### 4.6 Community and token (owner plan)

- **A coin for access or credits**. This needs a securities lawyer first (CSA Staff Notices 46-307 and 46-308, AMF).
- **A public research feed** with signed answers.

**Where to start.** (1) A hosted read-only research MCP: agents as customers, and quick to start. (2) "Every number checked" as the main positioning. (3) A crypto derivatives desk built with data partners who license their data.

**Settle first.**

- Data licences (the main blocker).
- Replace the UI that reconstructs a third-party site.
- Isolate `run_code` before any hosted use.
- Legal review of the coin.
- Keep clear of investment advice (AMF, CIRO).

---

## 5. Private Chat

**Today** (on Sentinel's `main`, in `~/reputation-api`).

- **The app.** A chat page and React app with a free allowance of a set number of prompts per time window.
- **Encryption.** An encrypted relay through Tinfoil (EHBP) and Phala (with attestation). The browser verifies the enclave before sending.
- **Accounts.** Passkeys, web search and a blog.
- **Local helper package**, `@sentinel/private-chat`: an MCP tool called `ask_privately`, an OpenAI-compatible proxy and an Anthropic-style `/v1/messages` route.
- **Maturity.** Tested against a stand-in model; the hardware check has run live. No real chat has gone through Phala yet, because the account's key or credit is failing. The package isn't published.
- **The docs' own honest limits.** In agent use, the agent's provider sees the question and the file names. Tool names and arguments aren't private. NEAR's tier is not private.

### 5.1 Consumer

- **Free private chat**: a daily allowance, with a paid tier for more. [uses: allowance, encrypted relay]
- **Mobile app**, starting as a web app you can install.
- **Private document Q&A**: files encrypted all the way to the enclave.
- **Private journaling and voice notes**.
- **Sensitive-topic positioning** (health, legal, money questions), without making advice claims.
- **Private web answers**. [uses: chat search]

### 5.2 Developers and agents

- **`ask_privately` for agents**: sensitive sub-questions sent to a confidential model. [uses: private-chat proxy]
- **Confidential OpenAI- or Anthropic-compatible endpoint**: a drop-in base URL. [uses: local proxy]
- **Private code review**: diffs sent to an attested model.
- **Confidential inference gateway** with attestation receipts. [uses: Sentinel trust receipts, the TEE branch]

### 5.3 Business

- **Private chat for teams**: a workspace and SSO, with admins who can't read content.
- **Regulated professions**: law, accounting and clinics (Loi 25, privilege).
- **Board and M&A rooms**: confidential drafting.
- **Summaries of sensitive support tickets**.
- **Your own confidential machines later**. The owner decided to wait until marketing brings scale.

### 5.4 Trust features

- **A live "we can't read it" page** showing the attestation to users. [uses: browser verification]
- **Signed answers with a public record**. [uses: Sentinel TEE branch, Research Chat owned-SNP]
- **An open-source client** anyone can audit.

### 5.5 Business models

- A free allowance leading to a subscription.
- Per-token API pricing.
- Team seats.
- A white-label privacy layer for other apps.

**Where to start.** (1) Free consumer chat with the attestation visible. (2) `ask_privately` for developers. (3) A team plan for professionals.

**Settle first.**

- A provider account and written permission to resell (Tinfoil, Phala or NEAR).
- One real answer through an enclave.
- Never market NEAR as private.
- Keep the honest limits in user-facing text.
- A Loi 25 privacy policy.
- Merge the deepsec fixes into Sentinel.

---

## 6. Sentinel

**Today** (`~/reputation-api`, one Hono app; on `main` unless noted). Sentinel is broader than LLM attack testing: it's an API for agent and LLM-endpoint reputation, inspection, proxying, credit, custody and billing.

- **Attack testing.** A red-team probe fires 52 payloads plus a 30-request crawler burst. The code's 7 categories are injection, jailbreak, multilingual, obfuscated, godmode, parseltongue and data-exfiltration; the README names them differently. `/probe` uses a smaller payload library.
- **Prompt scan** at `/inspect`.
- **Accounts.** Sign-up (including Privy) and API keys.
- **Reputation.** Per actor and per agent, agent filtering, feedback, validations and an entities API.
- **Infrastructure.** A Redis shared cache, an LLM client proxy with a token store, and signed trust receipts.
- **ERC-8004.** Reads, writes and mapping.
- **Money.** Credit events and decisions, custody and private payments, Stripe billing and plans.
- **Private Chat** (section 5).
- **On an unmerged branch:** TEE signed answers and a Solana record (`feat/tee-signed-answers-and-published-record`).
- **Maturity.** The README states none. The private-payments TEE has "no vendor production connector". The compliance docs say the controls support compliance and don't guarantee it.
- **Deepsec fixes** sit on a local branch: the `enc:` decryption oracle, the API-key leak in `/health`, the receipt public key, and a missing timeout.

### 6.1 Security testing

- **LLM endpoint pentest** as a one-off report. [uses: sentinel-probe]
- **Continuous monitoring** with alerts when results get worse.
- **CI gate**: fail a deploy when a model or prompt gets worse. [uses: probe `--quick`]
- **Chatbot assessment before buying one**.
- **Prompt firewall**: scan prompts before they reach the model. [uses: `/inspect`]
- **Red-teaming agents that take actions**, run in Hearth.
- **Scraper and abuse testing**. [uses: crawler burst]
- **Payload library as a subscription**, with categories aligned to the OWASP Top 10 for LLM applications.

### 6.2 Reputation and identity for agents

- **Agent reputation score API**: check an agent before it acts or pays. [uses: reputation, feedback, validations]
- **ERC-8004 registry indexer and writer**: on-chain agent identity and feedback. [uses: erc8004 read/write]
- **Agent allowlists** filtered by reputation. [uses: `/agents/filter`]
- **Sybil and cluster detection**. [uses: IP-cluster jobs]
- **Trust receipts**: signed proof of which checks were performed. [uses: trust receipts]
- **Model provenance**: proof of which model answered. [uses: TEE branch]

### 6.3 Gateway and proxy

- **LLM security gateway**: a proxy that inspects, logs and rate-limits. [uses: proxy, inspect]
- **Key vault for a company's LLM keys**, after the `enc:` fix. [uses: proxy store]
- **Usage metering and billing for model resale**. [uses: billing, plans]
- **Model proxy with a credit ledger** for Research Chat and Private Chat (the Research Chat hosting plan's front door).

### 6.4 Finance for agents

- **Credit decisions for agents**: spending limits based on reputation. [uses: credit engine]
- **Custody and private payments for agents**. [uses: custody]
- **Agent-to-agent payments with receipts**. Money-services rules (FINTRAC, AMF) likely apply; check with counsel.

### 6.5 Shared front door for the portfolio

- **Accounts, passkeys, API keys and billing** for every product. [uses: auth, billing]
- **Trust receipts across Company OS, Hearth and Research Chat**.

### 6.6 Business models

- Pricing per scan.
- Monitoring subscriptions.
- API calls and reputation queries.
- An enterprise gateway.

**Where to start.** (1) A prompt firewall plus continuous monitoring: a developer pain point, and quick to adopt. (2) An agent reputation API with ERC-8004. (3) The shared front door for the whole portfolio.

**Settle first.**

- Merge the deepsec fixes.
- Give the payload set an edge over free tools (garak, PyRIT, promptfoo), and make the README categories match the code.
- Get legal advice before custody or payments.
- Choose a focus: several products live inside one app.

---

## 7. GEOSITION AI

**Today** (`~/GEOoptimization`; package `geosition` 4.9.1 on PyPI; site geositionai.com). It audits a website for how ready it is for AI search, and wraps that audit in a CLI, a web platform, MCP servers and online-store readiness tools.

- **The audit** covers robots and AI-bot access, llms.txt, JSON-LD, metadata, content, signals, AI discovery, brand and entity, CDN crawlers, JS rendering, links, indexability, IndexNow, and RAG and embedding checks.
- **The score** runs from 0 to 100. Output formats are text, JSON, HTML, PDF, GitHub, SARIF and JUnit.
- **Fixes:** `geo fix --apply`, llms.txt, schema and content.
- **Commerce:** audit, prepare, monitor and feed commands.
- **AI answer benchmarks:** Perplexity API, Gemini grounding, BrightData browser collection (labelled ChatGPT and Google AI), and manual import.
- **SEO tracking:** keywords, backlinks, rank and Lighthouse.
- **Product commands:** a product wrapper with `weekly-report`, `citation-report` and `autopilot`.
- **Surfaces:** a web app (audit, compare, report, badge, API), and a platform (accounts, verified domains, competitors, prompts, benchmarks, Google Search Console and Bing connections, Vercel commerce setup, weekly reports).
- **MCP:** an MCP server with 14 `geo_*` tools, and a hosted MCP with OAuth.
- **Deployment:** Vercel cron, Render, Docker and a GitHub Action.
- **Maturity.** The platform is a "SaaS MVP"; without Supabase, its storage under `/tmp` isn't durable. Hosted SaaS is "early access". Hosted MCP is off by default and has had no live ChatGPT or Claude OAuth test. The Auth0 dev tenant behind `/mcp` is on a trial ending around Dec 6. There's no billing and no terms or privacy pages. Weekly evidence plans 001-004 are open. In several places the docs disagree with the code (score table, MCP tool count, plan status).

### 7.1 Audits and fixes

- **Free self-serve AI-visibility audit**, as lead generation. [uses: `geo audit`, web API, badge]
- **Automatic fix pull requests**: llms.txt, JSON-LD and robots changes opened as PRs. [uses: `geo fix --apply`, github command, GitHub Action]
- **CI check**: fail a build that breaks AI crawlability. [uses: GitHub Action, SARIF and JUnit output]
- **Plugins** for WordPress, Shopify and Webflow.
- **White-label agency reports**. [uses: HTML and PDF output]
- **"AI-ready" badge** or certification. [uses: `/badge`]

### 7.2 Measurement

- **AI answer share of voice**: how often ChatGPT, Perplexity, Gemini and Google AI cite you compared with competitors. [uses: benchmark, collection adapters]
- **Prompt tracking**: your target prompts checked on a schedule. [uses: prompts, benchmark schedule]
- **Competitor reports**. [uses: rivalry, compare]
- **Citation reports**: which pages get cited. [uses: citation-report]
- **Brand accuracy monitor**: what AI says about you compared with the truth. [uses: `geo_factual_accuracy`]
- **Brand safety alerts**. [uses: negative-signals tool]
- **Search Console and Bing trends**, labelled honestly: search clicks are not AI citations. [uses: search connections]

### 7.3 AI commerce

- **AI-shopping readiness audit** for online stores (ChatGPT and Claude shopping). [uses: commerce audit]
- **Product feeds for AI agents**. [uses: commerce feed preview]
- **Merchant onboarding** to AI checkout programs. [uses: commerce provider steps]
- **Price and stock monitor** as AI sees it. [uses: commerce monitor]

### 7.4 Content

- **Rewrites that make pages easier to quote**. [uses: `geo content`, citability tool]
- **Entity and brand profile optimization**. [uses: brand and entity audit]
- **llms.txt generation service**. [uses: `geo llms`]
- **Content gaps compared with AI answers**. [uses: gap-analysis tool]
- **Marketing playbooks by industry**. [uses: playbook, marketing commands]

### 7.5 Agents and MCP

- **GEO tools in ChatGPT and Claude**: marketers ask their own assistant to audit and fix. [uses: 14 MCP tools, hosted MCP]
- **Autopilot**: weekly audit, fix pull requests and report, with an approval step. [uses: autopilot]
- **A Company OS marketing pack**: an agent that runs GEOSITION under approvals.

### 7.6 Vertical offers

- **Québec small businesses**: an "appear in AI answers" package in French and English.
- **SaaS companies**: docs and llms.txt for AI coding assistants.
- **Publishers**: an AI-bot access policy and licensing signals.
- **Local services** (law, clinics, real estate): local AI visibility.

### 7.7 Business models

- A free audit leading to a monitoring subscription.
- An agency plan.
- Pricing per domain.
- A done-for-you service.
- API usage.
- The GitHub Action in the marketplace.

**Where to start.** (1) The free audit plus paid weekly AI share-of-voice tracking: the benchmark exists, and the revenue recurs. (2) Agency white label. (3) AI-shopping readiness for online stores.

**Settle first.**

- Billing and the terms and privacy pages.
- The Auth0 dev trial ends around Dec 6.
- Durable storage (Supabase, not `/tmp`).
- Merge PR #8.
- Fix the doc and code mismatches.
- Check the terms of service for collecting ChatGPT and Google AI answers through BrightData.
- Keep the measurement honest.

---

## 8. Across the portfolio

- **One governed stack.** Company OS governs, Hearth runs the work, Sentinel tests it and handles accounts and billing, agent-me improves it, Private Chat covers sensitive questions, Research Chat covers finance, and GEOSITION covers marketing.
- **One sign-in and billing layer** for all products through Sentinel: accounts, passkeys, API keys, Stripe and a credit ledger.
- **A trace flywheel.** Every product's traces go through agent-me for redaction and review. They're promoted to skills and evals in Company OS, and the improvements return to every product.
- **One signed-answer layer.** Owned-SNP and TEE receipts with a public record across Research Chat, Private Chat and Sentinel.
- **A red-team loop.** Sentinel attacks agents running in Hearth under Company OS policy, and the signed journal is the evidence.
- **Shared packs.** GEOSITION as a marketing pack, Research Chat as a finance pack, MailOps as an operations pack, all sold through one Company OS marketplace.

## Sources

- Read-only inventories on 2026-11-24 of `~/hearth`, `~/agent-me`, `~/reputation-api`, `~/GEOoptimization`, and Research Chat on HSM-II `origin/main`.
- Company OS records: `docs/company-os/supported-capabilities.json`, `CAPABILITY_MAP.md`, `RELEASE_CANDIDATE_V1.md`, and the Console workspace pages.
- Branch-specific checks:
  - Hearth `feat/integration-candidate` (`a37c039e`) holds the Kani work.
  - Research Chat files exist on `origin/main` (`820fbd8ea`), not on `feat/durable-chat-summary-memory`.
  - Sentinel's free-chat work is on `main`; TEE signed answers are not.
