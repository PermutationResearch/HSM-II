import test from "node:test";
import assert from "node:assert/strict";
import {
  changeWorkspacePresentation, compareTaskArtifacts, loadSavedWorkspaces,
  parseWorkspacePresentation, projectTaskLedger, saveWorkspacePresentation, taskWorkspaceReferences,
} from "../app/lib/workspace-presentation.ts";

const initial = {
  schema: "hsm.workspace.presentation.v1", companyId: "company-a", revision: 1,
  title: "Ship the brief", parked: false, selectedView: "notebook",
  refs: ["task", "chat", "artifact", "approval", "trace", "run"].map(kind => ({ kind, ref: `${kind}-1` })),
};
function host() {
  let state = null;
  const calls = [];
  const fetchImpl = async (url, options) => {
    calls.push({ url, method: options?.method ?? "GET" });
    assert.equal(url, "/api/company/companies/company-a/thread-sessions");
    if (!options) return Response.json({ sessions: state ? [state] : [] });
    const payload = JSON.parse(options.body);
    if (payload.expected_state_revision !== (state?.state.revision ?? 0)) return Response.json({ error: "stale revision" }, { status: 409 });
    state = { company_id: "company-a", session_key: payload.session_key, state: payload.state, is_active: payload.is_active };
    return Response.json({ session: state });
  };
  return { fetchImpl, calls, state: () => state };
}

test("park and restore survive a renderer reload, retain all references, and do not issue execution commands", async () => {
  const api = host();
  await saveWorkspacePresentation("", "company-a", "workspace-view:test", initial, api.fetchImpl);
  await saveWorkspacePresentation("", "company-a", "workspace-view:test", changeWorkspacePresentation(initial, { parked: true }), api.fetchImpl);
  const reloaded = await loadSavedWorkspaces("", "company-a", api.fetchImpl);
  assert.equal(reloaded[0].presentation.parked, true);
  assert.deepEqual(reloaded[0].presentation.refs, initial.refs);
  await saveWorkspacePresentation("", "company-a", reloaded[0].sessionKey, changeWorkspacePresentation(reloaded[0].presentation, { parked: false }), api.fetchImpl);
  assert.equal(api.state().state.parked, false);
  assert.equal(api.state().is_active, true, "parking must not deactivate the underlying shared session");
  assert.deepEqual(api.calls.map(call => call.method), ["PUT", "PUT", "GET", "PUT"]);
});
test("concurrent stale saves refuse overwrite and leave the accepted revision intact", async () => {
  const api = host();
  await saveWorkspacePresentation("", "company-a", "workspace-view:test", initial, api.fetchImpl);
  await saveWorkspacePresentation("", "company-a", "workspace-view:test", changeWorkspacePresentation(initial, { parked: true }), api.fetchImpl);
  await assert.rejects(saveWorkspacePresentation("", "company-a", "workspace-view:test", changeWorkspacePresentation(initial, { title: "Stale writer" }), api.fetchImpl), /another window/);
  assert.equal(api.state().state.title, initial.title);
  assert.equal(api.state().state.parked, true);
});
test("foreign company and non-presentation sessions are excluded on reload", async () => {
  const fetchImpl = async () => Response.json({ sessions: [
    { company_id: "company-b", session_key: "workspace-view:foreign", state: { ...initial, companyId: "company-b" } },
    { company_id: "company-a", session_key: "chat-session", state: initial },
    { company_id: "company-a", session_key: "workspace-view:malformed", state: { ...initial, refs: [{ kind: "execution", ref: "do-it" }] } },
  ] });
  assert.deepEqual(await loadSavedWorkspaces("", "company-a", fetchImpl), []);
  assert.equal(parseWorkspacePresentation(initial, "company-b"), null);
});
test("ledger views preserve recorded states and compare references without inferring completion or contents", () => {
  const a = { id: "a", title: "Brief", state: "awaiting_review", run: { status: "completed" }, workspace_attachment_paths: ["shared.md", "left.md", "shared.md"] };
  const b = { id: "b", title: "Proof", state: "working", workspace_attachment_paths: ["shared.md", "right.md"] };
  const groups = projectTaskLedger([a, b]);
  assert.deepEqual(groups.map(group => [group.state, group.count]), [["awaiting_review", 1], ["working", 1]]);
  assert.deepEqual(compareTaskArtifacts(a, b), { shared: ["shared.md"], leftOnly: ["left.md"], rightOnly: ["right.md"] });
  assert.equal(a.state, "awaiting_review");
});
test("an unconfirmed save never becomes a durable success", async () => {
  await assert.rejects(saveWorkspacePresentation("", "company-a", "workspace-view:test", initial,
    async () => Response.json({ session: { company_id: "company-a", session_key: "workspace-view:test", state: { ...initial, revision: 2 } } })), /not confirmed/);
});

test("a run identifier does not fabricate a trace or approval record", () => {
  assert.deepEqual(taskWorkspaceReferences({ id: "task-a", title: "Work", state: "working", run: { run_id: "run-a", status: "running" } }), [{ kind: "task", ref: "task-a" }, { kind: "run", ref: "run-a" }]);
});
