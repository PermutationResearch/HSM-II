import test from "node:test";
import assert from "node:assert/strict";
import { applicationView, screenInput, recoveryAction } from "../app/lib/application-view.ts";

function world() {
  return { entry: { valueVersion: 4, value: { schema: "hsm.company_os.application_world.v1", active: 1,
    revisions: [{ program: {} }, { program: { models: { customers: { fields: { name: { kind: "string", required: true }, active: { kind: "boolean" }, score: { kind: "number" } } } },
      screens: [{ id: "intake", title: "Customer intake", kind: "form", model: "customers", fields: ["name", "active", "score"], submit_function: "save" }] } }],
    state: { records: { customers: [{ id: "c1", name: "Ada" }] } } } } };
}

test("installed active revision renders retained customer records", () => {
  const view = applicationView(world());
  assert.equal(view.revision, 2);
  assert.equal(view.version, 4);
  assert.deepEqual(view.records.customers, [{ id: "c1", name: "Ada" }]);
  assert.equal(view.screens[0].submit_function, "save");
  assert.equal(applicationView({ entry: null }), null);
  const broken = world(); broken.entry.value.revisions[1].program.screens[0].model = "unknown";
  assert.throws(() => applicationView(broken), /binding/);
});

test("generated form sends typed fields with stable identity and refuses invalid values", () => {
  const view = applicationView(world());
  assert.deepEqual(screenInput(view, view.screens[0], { name: "Grace", active: "false", score: "4.5" }, "c2"), { id: "c2", name: "Grace", active: false, score: 4.5 });
  assert.throws(() => screenInput(view, view.screens[0], { name: "" }, "c2"), /required/);
  assert.throws(() => screenInput(view, view.screens[0], { name: "Grace", score: "Infinity" }, "c2"), /number/);
  assert.throws(() => screenInput(view, view.screens[0], { name: "Grace", active: "yes" }, "c2"), /true or false/);
});

test("recovery exposes revision history and requires deliberate data replacement", () => {
  const payload = world();
  payload.entry.value.revisions[1].predecessor = 0;
  payload.entry.value.checkpoints = [{ name: "before-reminders", revision: 0, state: {} }];
  const view = applicationView(payload);
  assert.equal(view.history[1].predecessor, 1);
  assert.ok(view.history[1].changes.includes("Added models: customers"));
  assert.deepEqual(view.checkpoints, [{ name: "before-reminders", revision: 1 }]);
  assert.throws(() => recoveryAction({ action: "restore", name: "before-reminders" }), /Confirm replacement/);
  assert.deepEqual(recoveryAction({ action: "restore", name: "before-reminders", confirmDataRestore: true }), { action: "restore", name: "before-reminders" });
  assert.throws(() => recoveryAction({ action: "install", program: {} }), /Unsupported/);
  assert.throws(() => recoveryAction({ action: "fork", target_application_id: "other/app" }), /Unsupported/);
});
