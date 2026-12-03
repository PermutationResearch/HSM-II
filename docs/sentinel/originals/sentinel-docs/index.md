---
layout: home
markdownStyles: false
pageClass: docs-home

hero:
  name: '<span class="sn-hero-brand"><span class="sn-hero-brackets">[ SENTINEL ]</span></span>'
  text: "Protect your AI API from the start."
  tagline: "Inspect every request, score every caller, block attacks automatically. Drop in without changing your existing code."
  actions:
    - theme: brand
      text: Run the probe
      link: /guide/quickstart
    - theme: alt
      text: API Reference
      link: /guide/reference/

features:
  - title: Test any endpoint in 60 seconds
    details: Run sentinel-probe against any LLM API, no account needed. Get a live verdict on which attacks get through, what they'd cost you monthly, and how to block them.
    link: /guide/quickstart
  - title: Block bad requests automatically
    details: Drop-in proxy that scans every prompt for injection, jailbreaks, and data-exfiltration attempts before they reach your model. No SDK swap, no code changes.
    link: /guide/reputation-api
  - title: Score every caller
    details: Each user builds a trust score over time. Good behavior earns access; abuse triggers throttling or blocks, automatically, without you writing rules.
    link: /guide/trust-scores
  - title: Charge more for risky traffic
    details: Low-trust callers pay a higher rate per request. Trusted users get discounts. Bad actors price themselves out without any manual intervention.
    link: /guide/dynamic-pricing
---
