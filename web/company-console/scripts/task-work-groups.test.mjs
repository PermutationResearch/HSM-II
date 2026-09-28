import assert from "node:assert/strict";
import test from "node:test";
import { suggestWorkGroups } from "../app/lib/task-work-groups.ts";

test("groups open tasks by explicit project or exact attachment and exposes the basis", () => {
  const groups = suggestWorkGroups([
    { id: "a", title: "A", state: "open", project_id: "p1", workspace_attachment_paths: ["docs/a.md", "docs/a.md"] },
    { id: "b", title: "B", state: "open", project_id: "p1", workspace_attachment_paths: ["docs/b.md"] },
    { id: "c", title: "C", state: "open", workspace_attachment_paths: ["docs/a.md"] },
    { id: "d", title: "D", state: "done", project_id: "p1", workspace_attachment_paths: ["docs/a.md"] },
  ]);
  assert.deepEqual(groups.map((group) => ({ basis: group.basis, ids: group.tasks.map((task) => task.id) })), [
    { basis: "Shared attachment docs/a.md", ids: ["a", "c"] },
    { basis: "Shared project p1", ids: ["a", "b"] },
  ]);
});
