---
layout: home

hero:
  name: HSM-II Documentation
  text: Open-core Company OS for <em>durable agents</em>.
  tagline: HSM-II is a self-hostable control plane for AI-run companies. Developers can inspect the architecture, extend the tool plane, and build against documented APIs; enterprise teams keep tenant data, secrets, hosted operations, and proprietary packs private.
  actions:
    - theme: brand
      text: Read the handbook
      link: /guide/operator-handbook
    - theme: alt
      text: Open source boundary
      link: /guide/reference/open-source-and-enterprise
    - theme: alt
      text: Bring up Company OS
      link: /guide/operator-handbook#bring-up-company-os-one-command

features:
  - icon: 🔓
    title: Open core
    details: Public architecture, launch docs, API contracts, connector patterns, eval harnesses, and LLM-readable docs without exposing private tenants or proprietary packs.
    link: /guide/reference/open-source-and-enterprise
    linkText: Boundary guide
  - icon: ⚙️
    title: Control plane
    details: Tasks, goals, agents, runs, memory, governance, and spend — exposed from hsm_console under /api/company/* with the Company Console as the human surface.
    link: /guide/operator-handbook#company-os-the-control-plane
    linkText: Company OS in handbook
  - icon: 💬
    title: Agent-chat
    details: Operator turns stream through Next.js into the same execute-worker and skill paths as the rest of the product — not a side-channel chat bubble.
    link: /guide/operator-handbook#agent-chat-how-the-operator-drives-work
    linkText: How operator chat runs
  - icon: 🛠️
    title: Action layer
    details: Rust-native tools, optional HTTP MCP, sandboxes, telemetry, and recovery patterns so agents do real work with auditability.
    link: /guide/reference/hsmii-action-layer
    linkText: HSMII_ACTION_LAYER
  - icon: 🏢
    title: Enterprise controls
    details: Tenant isolation, scoped API keys, JWTs, rate limits, audit trails, governance gates, spend hard-stops, and private deployment paths.
    link: /guide/reference/open-source-and-enterprise#enterprise-requirements
    linkText: Enterprise requirements

head:
  - - meta
    - name: description
      content: Documentation for HSM-II — Hyper-Stigmergic Morphogenesis II, Company OS, and operator agent-chat.
---

<!-- Home body below hero is optional; features render from frontmatter -->
