import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("first-run onboarding exposes stable golden-path browser anchors", () => {
  const component = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const browserHarness = read("docs/company-os/BROWSER_HARNESS.md");

  [
    "first-run-title",
    "create-company",
    "choose-model",
    "run-proof-demo",
    "success-checklist",
    "trust-summary",
    "latest-proof-output",
  ].forEach((testId) => {
    assert.match(component, new RegExp(`data-testid=["']${testId}["']`), `missing ${testId}`);
    assert.match(browserHarness, new RegExp(`\\b${testId}\\b`), `browser harness missing ${testId}`);
  });

  assert.match(component, /data-testid=\{`model-choice-\$\{id\}`\}/, "model choice test ids must be stable");
  ["openrouter", "ollama", "ui-only"].forEach((id) => {
    assert.match(component, new RegExp(`["']${id}["']`), `model choice missing ${id}`);
    assert.match(browserHarness, new RegExp(`\\bmodel-choice-${id}\\b`), `browser harness missing model-choice-${id}`);
  });

  assert.match(component, /forceWorkerDispatch:\s*true/, "proof demo must route worker-first");
  assert.match(component, /Why this answer is trustworthy/, "trust summary copy missing");
});

test("beginner onboarding copy does not leak lab/runtime implementation language", () => {
  const component = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const banned = [
    "lab runtime",
    "native_hermes",
    "claude-harness",
    "agent-chat-harness",
    "RLM",
    "GEPA",
    "sidecar",
    "3848",
    "3849",
    "3850",
  ];
  for (const term of banned) {
    assert.equal(component.includes(term), false, `beginner onboarding leaked ${term}`);
  }
});

test("Starter and beginner routes keep Lab behind Power/System surfaces", () => {
  const startPage = read("web/company-console/app/workspace/start/page.tsx");
  const onboarding = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const primaryNav = shell.slice(
    shell.indexOf("const WORKSPACE_NAV_PRIMARY"),
    shell.indexOf("const WORKSPACE_NAV_MORE"),
  );

  [startPage, onboarding, primaryNav].forEach((source, index) => {
    for (const term of ["Lab", "GEPA", "RLM", "runtime mesh", "trace router", "frontier"]) {
      assert.equal(source.includes(term), false, `beginner source ${index} leaked ${term}`);
    }
  });

  assert.match(shell, /hydratedPowerNav\.length > 0/, "Lab navigation must be hydrated and opt-in gated");
  assert.match(shell, />\s*Lab\s*</, "Lab label should exist only for the gated Power nav section");
});

test("Lab capability metadata declares badges, fallbacks, and promotion firewall copy", () => {
  const metadata = read("web/company-console/app/lib/lab-capabilities.ts");
  const settings = read("web/company-console/app/workspace/settings/page.tsx");
  const powerControl = read("web/company-console/app/components/console/PowerModeControl.tsx");

  assert.match(metadata, /LAB_CAPABILITY_LANES/);
  assert.match(metadata, /LOCAL_FIRST_FALLBACK_COPY/);
  assert.match(metadata, /PROMOTION_FIREWALL_COPY/);
  assert.match(metadata, /MUTATION_FIREWALL_COPY/);

  ["local", "env-gated", "provider-required", "disabled"].forEach((status) => {
    assert.match(metadata, new RegExp(`["']${status}["']`), `missing capability status ${status}`);
  });

  ["snapshots", "promotionExperiments", "gepa", "dynamicWorkflows", "runtimeMesh"].forEach((feature) => {
    assert.match(metadata, new RegExp(`feature:\\s*["']${feature}["']`), `missing lane for ${feature}`);
  });

  assert.match(settings, /LabCapabilityStatusGrid/);
  assert.match(settings, /LOCAL_FIRST_FALLBACK_COPY/);
  assert.match(settings, /PROMOTION_FIREWALL_COPY/);
  assert.match(settings, /MUTATION_FIREWALL_COPY/);
  assert.match(powerControl, /LabCapabilitySummary/);
});

test("trace-to-skill promotion remains verifier and rerun gated", () => {
  const page = read("web/company-console/app/workspace/quality/reflex/page.tsx");
  const panel = read("web/company-console/app/components/workspace/ReflexQueuePanel.tsx");

  assert.match(page, /Re-run the originating task before approve/i);
  assert.match(panel, /useReRunTraceSkillPromotionMutation/);
  assert.match(panel, /useVerifyTraceSkillPromotionMutation/);
  assert.match(panel, /decision:\s*"approve"/);
  assert.match(panel, /decision:\s*"reject"/);
});

test("connector auth, routines, notifications, sync, and plugin config have product affordances", () => {
  const credentials = read("web/company-console/app/components/workspace/CompanyCredentialsPanel.tsx");
  const routines = read("web/company-console/app/components/workspace/RoutineEnginePanel.tsx");
  const notifications = read("web/company-console/app/components/workspace/NotificationConnectorsPanel.tsx");
  const sync = read("web/company-console/app/components/workspace/SyncActivationPanel.tsx");
  const plugin = read("web/company-console/app/components/workspace/PluginConnectorConfigPanel.tsx");
  const secrets = read("web/company-console/app/components/workspace/SecretBindingPicker.tsx");

  assert.match(credentials, /OAuthConnectorDrawer/);
  assert.match(credentials, /Connect via Google/);
  assert.match(credentials, /connect-url/);
  assert.match(credentials, /executor\/sync/);

  ["create_task", "send_notification", "run_worker", "sync_connector"].forEach((action) => {
    assert.match(routines, new RegExp(action), `routine action missing ${action}`);
  });
  assert.match(routines, /Persist revision/);
  assert.match(routines, /Run history/);

  assert.match(secrets, /agent &lt; project &lt; routine/);
  assert.match(secrets, /metadata only/);

  assert.match(notifications, /Slack/);
  assert.match(notifications, /Discord/);
  ["approval_required", "routine_completed", "worker_failed", "release_ready"].forEach((event) => {
    assert.match(notifications, new RegExp(event), `notification event missing ${event}`);
  });

  assert.match(sync, /GitHub shorthand or pack ref/);
  assert.match(sync, /Import/);
  assert.match(sync, /Export/);
  assert.match(sync, /Activation preview/);
  assert.match(plugin, /SecretBindingPicker/);
  assert.match(plugin, /Save plugin config/);
});
