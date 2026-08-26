# Company OS guides

Start with the product explanation before opening the technical reference.

## New to Company OS

1. **[Company OS: start here](/guide/reference/company-os-start-here)** — what Company OS is, how it works, what it does today, and what remains in development.
2. **[Use the Company OS Desktop app](/guide/reference/company-os-start-here#use-the-company-os-desktop-app)** — first-use requirements, the everyday workflow, the main controls, approvals, and safe stopping.
3. **[Start with the Company Console](/guide/reference/company-os-start-here#start-with-the-company-console)** — the primary browser path for business operators and first-time users.

## Technical operators and developers

1. **[Company OS operator handbook](./operator-handbook)** — system capabilities, local startup, operator chat, skills, recovery, and technical operating details.
2. **[Workspace and chat launch](/guide/reference/company-os-agent-chat-launch)** — prerequisites, startup commands, ports, model connections, and troubleshooting.
3. **[Reference library](/guide/reference/)** — synchronized architecture, governance, runtime, connector, evaluation, and implementation documents.

## The product in one line

> Company OS connects what a company knows, what its work means, who has authority, how people and AI execute, and what evidence proves the outcome.

## Local preview

An administrator can start the self-hosted browser experience from the repository root:

```bash
bash scripts/company-os-up.sh
```

Default local addresses:

- Company Console: `http://127.0.0.1:3050/workspace/start`
- Company OS API: `http://127.0.0.1:3847`

The native desktop app is currently a technical preview. Read its [first-use requirements](/guide/reference/company-os-start-here#before-first-use) before presenting it as a public download.
