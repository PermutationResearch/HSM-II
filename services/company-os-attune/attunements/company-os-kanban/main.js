/*
 * company-os-kanban — runs inside the host app's renderer.
 *
 * `attune` is provided by the sidecar runtime:
 *   attune.read(query, params) -> Promise   (read-only, answered by the sidecar)
 *   attune.root()                           (a <div> removed automatically on detach)
 *   attune.onCleanup(fn) / attune.signal
 *
 * There is no credential in this file and no write path. Task text is inserted with
 * textContent only, so a task title can never become markup in the host app.
 */

const REFRESH_MS = 15000;
const PAGE_LIMIT = 200;

/*
 * These states mirror src/company_os/board.rs COLUMNS, which is the source of truth. Inventing
 * state names here is silent data loss: an unmapped task falls into the anonymous "in other
 * states" count instead of a column, and `waiting_admin` — the state that means a task is
 * waiting on a human — is exactly the one you cannot afford to drop.
 */
const COLUMNS = [
  { id: "backlog", label: "Backlog", states: ["open"] },
  { id: "in_progress", label: "In progress", states: ["in_progress"] },
  { id: "awaiting_review", label: "Awaiting review", states: ["waiting_admin"] },
  { id: "blocked", label: "Blocked", states: ["blocked"] },
  // board.rs's Done column is `done` alone, but `closed` and `close_pending` are terminal too —
  // the settlement migrations gate on `state IN ('done','closed')` and on `close_pending` as the
  // pre-terminal step — so they belong here rather than in Other.
  { id: "done", label: "Done", states: ["done", "closed", "close_pending"] },
];

const stateToColumn = new Map();
for (const column of COLUMNS) {
  for (const state of column.states) stateToColumn.set(state, column.id);
}

const root = attune.root();

const toggle = document.createElement("button");
toggle.className = "cos-toggle";
toggle.type = "button";
toggle.textContent = "Company OS";

const panel = document.createElement("div");
panel.className = "cos-panel";
panel.hidden = true;

const head = document.createElement("div");
head.className = "cos-head";
const title = document.createElement("div");
title.className = "cos-title";
title.textContent = "Company OS tasks";
const status = document.createElement("div");
status.className = "cos-status";
status.textContent = "loading…";
head.append(title, status);

const columnsEl = document.createElement("div");
columnsEl.className = "cos-columns";

const detailEl = document.createElement("div");
detailEl.className = "cos-detail";
detailEl.hidden = true;

panel.append(head, columnsEl, detailEl);
root.append(toggle, panel);

let detailTaskId = null;
let escAction = null; // what Escape does in the current view (null = nothing)
let viewSeq = 0; // bumped on every navigation so stale async renders drop themselves
const tasksById = new Map(); // last board fetch, for blocked-by jumps

function setToggleVisibility(visible) {
  panel.hidden = !visible;
  if (visible) void refresh();
}

toggle.addEventListener("click", () => setToggleVisibility(panel.hidden), { signal: attune.signal });

window.addEventListener(
  "keydown",
  (event) => {
    if (event.key?.toLowerCase() === "k" && event.shiftKey && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      setToggleVisibility(panel.hidden);
    }
    if (event.key === "Escape" && escAction && !panel.hidden) {
      event.preventDefault();
      escAction();
    }
  },
  { signal: attune.signal },
);

function badge(text, extraClass) {
  const element = document.createElement("span");
  element.className = extraClass ? "cos-badge " + extraClass : "cos-badge";
  element.textContent = text;
  return element;
}

/** A badge that navigates somewhere when clicked (keyboard-reachable). */
function actionBadge(text, extraClass, onActivate) {
  const element = badge(text, extraClass ? extraClass + " cos-badge-btn" : "cos-badge-btn");
  element.tabIndex = 0;
  element.setAttribute("role", "button");
  element.addEventListener(
    "click",
    (event) => {
      event.stopPropagation();
      onActivate();
    },
    { signal: attune.signal },
  );
  element.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        onActivate();
      }
    },
    { signal: attune.signal },
  );
  return element;
}

function renderCard(task) {
  const card = document.createElement("div");
  card.className = "cos-card";
  card.tabIndex = 0;
  card.setAttribute("role", "button");

  const cardTitle = document.createElement("div");
  cardTitle.className = "cos-card-title";
  const number = task.display_number ? "#" + task.display_number + " " : "";
  cardTitle.textContent = number + (task.title || "(untitled task)");
  card.append(cardTitle);

  const meta = document.createElement("div");
  meta.className = "cos-meta";
  if (task.requires_human) meta.append(badge("needs human", "cos-human"));
  if (task.run && task.run.status) meta.append(badge("run: " + task.run.status, "cos-run"));
  if (task.owner_persona) meta.append(badge(task.owner_persona));
  if (task.checked_out_by) meta.append(badge("held by " + task.checked_out_by));
  if (typeof task.priority === "number" && task.priority !== 0) meta.append(badge("p" + task.priority));
  if (meta.childElementCount > 0) card.append(meta);

  card.addEventListener("click", () => void showDetail(task), { signal: attune.signal });
  card.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        void showDetail(task);
      }
    },
    { signal: attune.signal },
  );

  return card;
}

function formatTime(value) {
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? String(value || "") : date.toLocaleString();
}

function sectionHead(text) {
  const element = document.createElement("div");
  element.className = "cos-section-head";
  element.textContent = text;
  return element;
}

function openView() {
  viewSeq += 1;
  columnsEl.hidden = true;
  detailEl.hidden = false;
  detailEl.replaceChildren();
  return viewSeq;
}

function backButton(label, onActivate) {
  const bar = document.createElement("div");
  bar.className = "cos-detail-bar";
  const back = document.createElement("button");
  back.className = "cos-back";
  back.type = "button";
  back.textContent = label;
  back.addEventListener("click", onActivate, { signal: attune.signal });
  bar.append(back);
  return bar;
}

function showBoard() {
  viewSeq += 1;
  detailTaskId = null;
  escAction = null;
  detailEl.hidden = true;
  detailEl.replaceChildren();
  columnsEl.hidden = false;
  void refresh();
}

async function showDetail(task) {
  detailTaskId = task.id;
  escAction = showBoard;
  const seq = openView();

  detailEl.append(backButton("← Board", showBoard));

  const detailTitle = document.createElement("div");
  detailTitle.className = "cos-detail-title";
  const number = task.display_number ? "#" + task.display_number + " " : "";
  detailTitle.textContent = number + (task.title || "(untitled task)");
  detailEl.append(detailTitle);

  const meta = document.createElement("div");
  meta.className = "cos-meta";
  if (task.state) meta.append(badge(task.state));
  if (typeof task.priority === "number" && task.priority !== 0) meta.append(badge("p" + task.priority));
  if (task.owner_persona) meta.append(badge(task.owner_persona));
  if (task.requires_human) meta.append(badge("needs human", "cos-human"));
  if (task.run && task.run.status) {
    meta.append(actionBadge("run: " + task.run.status + " ›", "cos-run", () => void showRuns(task)));
  }
  if (task.checked_out_by) meta.append(badge("held by " + task.checked_out_by));
  if (task.created_at) meta.append(badge("created " + formatTime(task.created_at)));
  if (task.due_at) meta.append(badge("due " + formatTime(task.due_at), "cos-human"));
  if (task.blocked_by_task_id) {
    const blocker = tasksById.get(task.blocked_by_task_id);
    if (blocker) {
      meta.append(
        actionBadge(
          "blocked by #" + (blocker.display_number ?? "?"),
          "cos-human",
          () => void showDetail(blocker),
        ),
      );
    } else {
      meta.append(badge("blocked by " + String(task.blocked_by_task_id).slice(0, 8) + "…", "cos-human"));
    }
  }
  detailEl.append(meta);

  const refs = Array.isArray(task.capability_refs)
    ? task.capability_refs.filter(
        (entry) =>
          entry &&
          entry.ref &&
          entry.role !== "flat_bead" &&
          !(entry.kind === "label" && /^(intent:|source:|surface:)/.test(entry.ref)),
      )
    : [];
  if (refs.length > 0) {
    const refsEl = document.createElement("div");
    refsEl.className = "cos-meta";
    for (const entry of refs) {
      refsEl.append(badge(entry.kind === "label" ? entry.ref : entry.kind + ": " + entry.ref));
    }
    detailEl.append(sectionHead("Refs"), refsEl);
  }

  const spec = document.createElement("div");
  spec.className = "cos-spec";
  spec.textContent = (task.specification || "").trim() || "(no specification)";
  detailEl.append(sectionHead("Specification"), spec);

  const events = document.createElement("div");
  events.className = "cos-events";
  events.textContent = "loading history…";
  detailEl.append(sectionHead("History"), events);

  try {
    const response = await attune.read("task_events", { taskId: task.id, limit: 50 });
    if (seq !== viewSeq) return; // navigated away while loading
    const list = Array.isArray(response) ? response : (response && response.events) || [];
    events.replaceChildren();
    if (list.length === 0) events.textContent = "(no events)";
    for (const event of [...list].reverse()) events.append(renderEventRow(event));
  } catch (error) {
    if (seq !== viewSeq) return;
    events.textContent = "history unavailable: " + (error && error.message ? error.message : String(error));
  }
}

function renderEventRow(event) {
  const row = document.createElement("div");
  row.className = "cos-event";

  const rowHead = document.createElement("div");
  rowHead.className = "cos-event-head";
  const type = document.createElement("span");
  type.className = "cos-event-type";
  type.textContent = event.event_type || event.type || "event";
  const actor = document.createElement("span");
  actor.className = "cos-event-actor";
  actor.textContent = event.actor || "";
  const time = document.createElement("span");
  time.className = "cos-event-time";
  time.textContent = formatTime(event.created_at || event.at || "");
  rowHead.append(type, actor, time);
  row.append(rowHead);

  if (event.payload && Object.keys(event.payload).length > 0) {
    const payload = document.createElement("div");
    payload.className = "cos-event-payload";
    const text = JSON.stringify(event.payload);
    payload.textContent = text.length > 240 ? text.slice(0, 240) + "…" : text;
    row.append(payload);
  }
  return row;
}

/** Execution history for a task's runs: the snapshot the board carries, then correlated agent runs. */
async function showRuns(task) {
  detailTaskId = task.id;
  escAction = () => void showDetail(task);
  const seq = openView();

  detailEl.append(backButton("← Task", () => void showDetail(task)));

  const detailTitle = document.createElement("div");
  detailTitle.className = "cos-detail-title";
  const number = task.display_number ? "#" + task.display_number + " " : "";
  detailTitle.textContent = number + "runs";
  detailEl.append(detailTitle);

  const snapshot = task.run || {};
  const meta = document.createElement("div");
  meta.className = "cos-meta";
  if (snapshot.status) meta.append(badge(snapshot.status, "cos-run"));
  if (typeof snapshot.tool_calls === "number") meta.append(badge(snapshot.tool_calls + " tool calls"));
  if (snapshot.updated_at) meta.append(badge("updated " + formatTime(snapshot.updated_at)));
  if (snapshot.finished_at) meta.append(badge("finished " + formatTime(snapshot.finished_at)));
  detailEl.append(meta);

  if (snapshot.log_tail && snapshot.log_tail.trim()) {
    const log = document.createElement("div");
    log.className = "cos-spec cos-log";
    log.textContent = snapshot.log_tail;
    detailEl.append(sectionHead("Log tail"), log);
  }

  const runsEl = document.createElement("div");
  runsEl.className = "cos-events";
  runsEl.textContent = "loading runs…";
  detailEl.append(sectionHead("Agent runs"), runsEl);

  try {
    const response = await attune.read("agent_runs", { limit: 100 });
    if (seq !== viewSeq) return;
    const all = Array.isArray(response) ? response : (response && response.runs) || [];
    const mine = all.filter((run) => run.task_id === task.id);
    runsEl.replaceChildren();
    if (mine.length === 0) {
      runsEl.textContent = "(no agent-run records for this task among the last " + all.length + " runs)";
      return;
    }
    for (const run of mine) {
      const row = document.createElement("div");
      row.className = "cos-event";

      const rowHead = document.createElement("div");
      rowHead.className = "cos-event-head";
      const type = document.createElement("span");
      type.className = "cos-event-type";
      type.textContent = run.status || "run";
      const actor = document.createElement("span");
      actor.className = "cos-event-actor";
      actor.textContent = run.external_system || "";
      const time = document.createElement("span");
      time.className = "cos-event-time";
      time.textContent = formatTime(run.started_at) + (run.finished_at ? " → " + formatTime(run.finished_at) : "");
      rowHead.append(type, actor, time);
      row.append(rowHead);

      if (run.summary) {
        const summary = document.createElement("div");
        summary.className = "cos-event-payload";
        summary.textContent = run.summary;
        row.append(summary);
      }

      const eventsHost = document.createElement("div");
      eventsHost.className = "cos-run-events";
      const expand = actionBadge("events ›", null, async () => {
        if (eventsHost.childElementCount > 0 || eventsHost.textContent) {
          eventsHost.replaceChildren();
          eventsHost.textContent = "";
          return;
        }
        eventsHost.textContent = "loading…";
        try {
          const reply = await attune.read("run_events", { runId: run.id, limit: 50 });
          if (seq !== viewSeq) return;
          const list = Array.isArray(reply) ? reply : (reply && reply.events) || [];
          eventsHost.replaceChildren();
          if (list.length === 0) {
            eventsHost.textContent = "(no execution events recorded)";
            return;
          }
          for (const event of [...list].reverse()) eventsHost.append(renderEventRow(event));
        } catch (error) {
          if (seq !== viewSeq) return;
          eventsHost.textContent =
            "events unavailable: " + (error && error.message ? error.message : String(error));
        }
      });
      const expandRow = document.createElement("div");
      expandRow.className = "cos-meta";
      expandRow.append(expand);
      row.append(expandRow, eventsHost);

      runsEl.append(row);
    }
  } catch (error) {
    if (seq !== viewSeq) return;
    runsEl.textContent = "runs unavailable: " + (error && error.message ? error.message : String(error));
  }
}

function renderColumns(tasks) {
  columnsEl.replaceChildren();
  const buckets = new Map(COLUMNS.map((column) => [column.id, []]));

  // Anything whose state is not one of board.rs's five lands here rather than being counted
  // anonymously. A task the operator cannot see is worse than an ugly column: states do get
  // added server-side (close_pending, closed, …), and this surfaces them the day they appear
  // instead of quietly shrinking the board.
  const unmapped = [];
  for (const task of tasks) {
    const bucket = buckets.get(stateToColumn.get(task.state));
    if (bucket) bucket.push(task);
    else unmapped.push(task);
  }

  const rendered = COLUMNS.map((column) => ({
    label: column.label,
    items: buckets.get(column.id) ?? [],
    extra: false,
  }));
  if (unmapped.length > 0) {
    const states = [...new Set(unmapped.map((task) => task.state || "(no state)"))].sort();
    rendered.push({ label: "Other · " + states.join(", "), items: unmapped, extra: true });
  }

  for (const column of rendered) {
    const columnEl = document.createElement("div");
    columnEl.className = column.extra ? "cos-column cos-column-extra" : "cos-column";

    const columnHead = document.createElement("div");
    columnHead.className = "cos-column-head";
    const label = document.createElement("span");
    label.textContent = column.label;
    const count = document.createElement("span");
    count.textContent = String(column.items.length);
    columnHead.append(label, count);
    columnEl.append(columnHead);

    for (const task of column.items) {
      const card = renderCard(task);
      if (column.extra) card.prepend(badge(task.state || "(no state)"));
      columnEl.append(card);
    }
    columnsEl.append(columnEl);
  }

  status.textContent = tasks.length + " tasks · " + new Date().toLocaleTimeString();
}

function renderError(message) {
  columnsEl.replaceChildren();
  const error = document.createElement("div");
  error.className = "cos-error";
  error.textContent = message;
  columnsEl.append(error);
  status.textContent = "error";
}

let inFlight = false;

async function refresh() {
  if (panel.hidden || detailTaskId || inFlight || attune.signal.aborted) return;
  inFlight = true;
  try {
    const response = await attune.read("tasks", { limit: PAGE_LIMIT });
    const tasks = Array.isArray(response) ? response : (response && response.tasks) || [];
    tasksById.clear();
    for (const task of tasks) tasksById.set(task.id, task);
    renderColumns(tasks);
  } catch (error) {
    renderError("Company OS read failed:\n" + (error && error.message ? error.message : String(error)));
  } finally {
    inFlight = false;
  }
}

const timer = setInterval(() => void refresh(), REFRESH_MS);
attune.onCleanup(() => clearInterval(timer));

// In the sidecar's own overlay window the kanban is the whole point — start open.
if (document.documentElement.dataset.attuneHost === "overlay") setToggleVisibility(true);

attune.log("mounted — Cmd+Shift+K to toggle");
