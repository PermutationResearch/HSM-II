---
name: company-os-onboarding
description: Connect the Company OS plugin to an existing scoped Company OS session.
---

Explain that this plugin uses an existing Company OS host and reads its tasks,
approvals, memory, and run evidence. It does not start a second company runtime.

If the server reports a missing session, guide the person to run `company-os login`
(or `company-os login --console-url https://HOST --device` for a remote host)
in their terminal and complete the Company OS authorization screen. Then reload
the plugin. Do not ask for access tokens, passwords, or refresh credentials in chat,
or write credentials into the plugin manifest. Never manufacture a company identity.

Open `company_os_overview` after connection. Explain partial or refused reads
plainly. All data is an observed Company OS projection; successful retrieval does
not prove a task finished or an external action settled. Inspect and verify run
or task evidence when asked about completion. This release cannot create tasks,
start runs, or decide approvals; direct those actions to Company OS Console.
