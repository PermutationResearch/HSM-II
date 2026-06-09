# Company OS browser harness

Use this when verifying local Company Console UI changes with the Codex in-app browser harness.

## Supported browser surface

The supported browser client is the in-app browser:

```ts
const browser = await agent.browsers.get("iab");
const tab = (await browser.tabs.selected()) ?? (await browser.tabs.new());
await tab.goto("http://127.0.0.1:3050/workspace/start");
```

Useful browser capabilities:

- `visibility`: keep browser work in the background unless the operator asks to watch live.
- `viewport`: set an explicit viewport only for responsive checks; reset it before finishing.
- `pageAssets`: inspect or bundle assets observed in the current tab.

Read capability docs before using them:

```ts
await (await browser.capabilities.get("visibility")).documentation();
await (await browser.capabilities.get("viewport")).documentation();
await (await tab.capabilities.get("pageAssets")).documentation();
```

## Verification recipe

1. Start Company OS or the Next console target.
2. Open the target route with `tab.goto(...)`.
3. Take one `await tab.playwright.domSnapshot()` after navigation.
4. Build locators only from that snapshot.
5. Before every click, fill, press, or checkbox action:
   - confirm the locator is grounded in the latest snapshot;
   - call `count()` unless uniqueness is obvious;
   - act only when the locator resolves to exactly one element.
6. After an action, prefer a targeted state check. Take a fresh snapshot only when the next locator decision needs it.
7. For visual checks, use `await tab.screenshot({ fullPage: false })`; use viewport overrides only when testing breakpoints.

## Constraints

- Do not pass regex values as `name` to `getByRole(...)`; use plain string names.
- Do not use `.first()`, `.last()`, or `.nth()` unless you just called `count()` on the same locator and know why that position is correct.
- Do not retry a failing locator without a fresh `domSnapshot()`.
- Do not use large `body.innerText`, `body.textContent`, `allTextContents()`, or embedded app-state JSON as broad exploratory tools.
- Prefer stable contracts in this order: `data-testid`, stable `data-*`, stable `href`, scoped role/name, scoped text, scoped CSS.
- Use `tab.playwright.evaluate(...)` only for bounded, read-only DOM inspection.

## Company OS golden-path smoke

For the first-run product path:

```ts
const browser = await agent.browsers.get("iab");
await browser.nameSession("Company OS first-run smoke");
const tab = (await browser.tabs.selected()) ?? (await browser.tabs.new());
await tab.goto("http://127.0.0.1:3050/workspace/start");
const snapshot = await tab.playwright.domSnapshot();
```

Expected user-facing signals:

- `Your agents remember, verify, and improve.`
- `Create company`
- `Choose model`
- `Run proof demo`
- `Success checklist`
- `Why this answer is trustworthy`

Stable locator contracts:

- `first-run-title`
- `create-company`
- `choose-model`
- `model-choice-openrouter`
- `model-choice-ollama`
- `model-choice-ui-only`
- `run-proof-demo`
- `success-checklist`
- `trust-summary`
- `latest-proof-output`

Example smoke assertions:

```ts
const title = tab.playwright.getByTestId("first-run-title");
if ((await title.count()) !== 1) throw new Error("Missing first-run title");

const createCompany = tab.playwright.getByTestId("create-company");
if ((await createCompany.count()) !== 1) throw new Error("Missing create-company step");

const chooseModel = tab.playwright.getByTestId("choose-model");
if ((await chooseModel.count()) !== 1) throw new Error("Missing model step");

const runProofDemo = tab.playwright.getByTestId("run-proof-demo");
if ((await runProofDemo.count()) !== 1) throw new Error("Missing proof demo step");

const trustSummary = tab.playwright.getByTestId("trust-summary");
if ((await trustSummary.count()) !== 1) throw new Error("Missing trust summary");
```

When the smoke passes, write the evidence marker that `scripts/agent-red-squigglies.sh`
checks before suppressing the front-door warning:

```json
{
  "passed": true,
  "route": "http://127.0.0.1:3050/workspace/start",
  "generatedAt": "2026-06-06T00:00:00.000Z",
  "testIds": [
    "first-run-title",
    "create-company",
    "choose-model",
    "model-choice-openrouter",
    "model-choice-ollama",
    "model-choice-ui-only",
    "run-proof-demo",
    "success-checklist",
    "trust-summary",
    "latest-proof-output"
  ]
}
```

Default path: `runs/browser-harness/company-os-first-run-smoke.json`. The marker must be newer
than the changed onboarding/front-door files, so stale smoke evidence keeps the warning active.

The beginner route must not expose internal runtime names such as `native_hermes`, `claude-harness`,
`agent-chat-harness`, or sidecar ports. Keep those in Lab/System documentation.
