// The page shows and changes sandboxes through the same API as other programs,
// with the key that is typed into it. The key stays in this tab: it is in no
// address and in no storage that outlives it. Whatever a sandbox or a person
// wrote is placed as text, never as HTML.
"use strict";

const $ = (id) => document.getElementById(id);
let key = sessionStorage.getItem("key") || "";
let operator = false;

// The calls

const asOperator = () => ({ "X-Admin-Token": key });
/** The operator acts for a team by naming it; a team's key is its own. */
const asTeam = (team) => (operator ? { ...asOperator(), "X-Team-ID": team } : { "X-API-KEY": key });

async function answer(headers, method, path, body) {
  const r = await fetch(path, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: "no-store",
  });
  const text = await r.text();
  const json =
    text && r.headers.get("content-type") === "application/json" ? JSON.parse(text) : text;
  if (!r.ok) throw new Error(json.message || `${r.status}`);
  const missing = r.headers.get("x-microvm-missing")?.split(",") ?? [];
  return { json, next: r.headers.get("x-next-token"), missing };
}

const ask = async (headers, method, path, body) => (await answer(headers, method, path, body)).json;

/** Every part of a list, and says which servers did not give theirs. */
async function askAll(headers, path) {
  const all = [];
  const silent = new Set();
  let next = "";
  do {
    const join = path.includes("?") ? "&" : "?";
    const more = next ? `${join}nextToken=${encodeURIComponent(next)}` : "";
    const part = await answer(headers, "GET", path + more);
    for (const id of part.missing) silent.add(id);
    all.push(...part.json);
    next = part.next;
  } while (next);
  $("missing").hidden = silent.size === 0;
  $("missing").textContent =
    `This list is short: these servers did not answer: ${[...silent].join(", ")}.`;
  return all;
}

const enc = encodeURIComponent;

// Making elements

/** An element with its properties and children; strings become text. */
function h(tag, set = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(set)) {
    if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
    else if (name in node) node[name] = value;
    else node.setAttribute(name, value);
  }
  node.append(...children.filter((c) => c !== null && c !== undefined));
  return node;
}

const select = (id, options, set = {}) =>
  h("select", { id, ...set }, ...options.map(([value, text]) => h("option", { value }, text)));
const labelled = (text, control) => h("label", {}, `${text} `, control);

const table = (heads, rows) =>
  h(
    "table",
    {},
    h("thead", {}, h("tr", {}, ...heads.map((t) => h("th", {}, t)))),
    h("tbody", {}, ...rows.map((cells) => h("tr", {}, ...cells.map((c) => h("td", {}, c))))),
  );

const facts = (pairs) =>
  h("dl", {}, ...pairs.flatMap(([name, value]) => [h("dt", {}, name), h("dd", {}, value)]));

const meter = (label, used, total) =>
  h("meter", { max: total || 1, value: used, high: (total || 1) * 0.9, "aria-label": label });

const stat = (name, value, under, bar) =>
  h("div", { className: "stat" }, h("span", {}, name), h("strong", {}, value), under, bar);

const link = (to, text) => h("a", { href: `#/${to}` }, text);

/** Runs what a button asks for, says what went wrong, and looks again. */
async function doing(what) {
  try {
    $("trouble").textContent = "";
    await what();
    await view.update?.();
  } catch (e) {
    $("trouble").textContent = e.message;
  }
}

const button = (text, run, set = {}) =>
  h("button", { type: "button", onclick: () => doing(run), ...set }, text);

/** A button that asks first. */
const sure = (text, question, run) =>
  button(text, async () => {
    if (confirm(question)) await run();
  });

// Saying numbers

function mib(mb) {
  if (mb < 1024) return `${Math.round(mb)} MiB`;
  return `${Math.round((mb / 1024) * 10) / 10} GiB`;
}
function bytes(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${Math.round(n / 102.4) / 10} KiB`;
  return mib(n / 1048576);
}
function lasting(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
  return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}
const ago = (time) => `${lasting(Date.now() - new Date(time).getTime())} ago`;
const when = (time) => new Date(time).toLocaleString();
const short = (id) => (id.length > 12 ? id.slice(0, 8) : id);
const memberName = (m) => m.hostname || short(m.id);
let hosts = new Map();
function fleet(c) {
  hosts = new Map(c.members.map((m) => [m.id, memberName(m)]));
  $("running-count").textContent = c.history.at(-1)?.sandboxes ?? "";
  $("node-count").textContent = c.members.filter((m) => m.node).length;
  $("cluster").textContent = c.clusterID ? "Cluster " + c.clusterID : "";
  return c;
}
const nodeLink = (id) =>
  id && operator
    ? h("a", { href: `#/nodes/${enc(id)}`, title: id }, hosts.get(id) || short(id))
    : "—";
const teamLink = (s) =>
  operator && s.teamID ? link(`sandboxes?team=${enc(s.teamID)}`, s.teamName || s.teamID) : "—";

// Charts

// A node of a drawing, with its attributes.
const draw = (tag, set = {}, text) => {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [n, v] of Object.entries(set)) node.setAttribute(n, v);
  if (text !== undefined) node.textContent = text;
  return node;
};

// One series over time: bars for counts, a line for a level, and what it is
// measured against as a dashed line. Each mark says its value when pointed at,
// and the numbers are also there as a table.
function chart(figure, title, points, { kind, top = 0, unit, against }) {
  const [w, ht, left, low] = [420, 136, 46, 21];
  const most = Math.max(top, ...points.map((p) => p.value), ...points.map((p) => p.ref ?? 0), 1);
  const svg = draw("svg", { viewBox: `0 0 ${w} ${ht + low}`, role: "img", "aria-label": title });
  for (const part of [0, 0.5, 1]) {
    const y = 4 + (ht - 4) * (1 - part);
    svg.append(draw("line", { class: "grid", x1: left, x2: w, y1: y, y2: y }));
    const at = Math.round(most * part * 10) / 10;
    svg.append(
      draw("text", { x: left - 4, y: y + 3, "text-anchor": "end" }, unit === "MiB" ? mib(at) : at),
    );
  }
  const step = (w - left) / Math.max(points.length, 1);
  const x = (i) => left + step * (i + 0.5);
  const y = (v) => 4 + (ht - 4) * (1 - v / most);
  const said = (p) =>
    `${p.value} ${unit}${p.ref === undefined ? "" : `, ${against} ${p.ref} ${unit}`}`;
  const line = (name, of) => {
    const path = points.map((p, i) => `${x(i)},${y(of(p))}`).join(" ");
    svg.append(draw("polyline", { class: name, points: path }));
  };
  if (against) line("against", (p) => p.ref);
  if (kind === "line") line("line", (p) => p.value);
  points.forEach((p, i) => {
    const mark = draw("g");
    mark.append(draw("title", {}, `${p.label}: ${said(p)}`));
    mark.append(draw("rect", { class: "hit", x: x(i) - step / 2, y: 0, width: step, height: ht }));
    if (kind === "line") {
      const last = i === points.length - 1;
      const dot = { class: last ? "point last" : "point", cx: x(i), cy: y(p.value), r: 4 };
      mark.append(draw("circle", dot));
    } else if (p.value) {
      // Rounded at the end of the data, square at the baseline.
      const [a, b, t] = [x(i) - step / 2 + 1, x(i) + step / 2 - 1, y(p.value)];
      const r = Math.max(0, Math.min(4, (b - a) / 2, ht - t));
      const d = `M${a} ${ht}V${t + r}Q${a} ${t} ${a + r} ${t}H${b - r}Q${b} ${t} ${b} ${t + r}V${ht}Z`;
      mark.append(draw("path", { class: "bar", d }));
    }
    svg.append(mark);
  });
  if (points.length) {
    svg.append(draw("text", { x: left, y: ht + low - 3 }, points[0].label));
    const end = points[points.length - 1].label;
    svg.append(draw("text", { x: w, y: ht + low - 3, "text-anchor": "end" }, end));
  }
  const latest = points.at(-1);
  const now = latest
    ? ", now " + (unit === "MiB" ? mib(latest.value) : latest.value + " " + unit)
    : "";
  const more = h(
    "details",
    { open: figure.querySelector("details")?.open ?? false },
    h("summary", {}, "As a table"),
    table(
      ["Time", "Value"],
      points.map((p) => [p.label, said(p)]),
    ),
  );
  const key = against ? ` (solid: used, dashed: ${against})` : "";
  const head = h("figcaption", {}, title, h("span", {}, (kind === "line" ? now : "") + key));
  figure.replaceChildren(head, svg, more);
}

/** At most 60 points of `all`, each the average of its share. */
function thinned(all, time, value, ref) {
  const each = Math.ceil(all.length / 60);
  const groups = [];
  for (let end = all.length; end > 0; end -= each) {
    groups.unshift(all.slice(Math.max(end - each, 0), end));
  }
  const mean = (g, of) => Math.round((g.reduce((sum, u) => sum + of(u), 0) / g.length) * 10) / 10;
  return groups.map((g) => ({
    label: new Date(time(g[g.length - 1])).toLocaleTimeString(),
    value: mean(g, value),
    ...(ref ? { ref: mean(g, ref) } : {}),
  }));
}

// Views
// Each builds its controls once, and `update` fills in what the server says, so
// that looking again does not take a field away from whoever is typing in it.

function segments(id, label, options, value, change) {
  return h(
    "fieldset",
    { id, className: "segments", "aria-label": label },
    ...options.map(([v, title]) =>
      h(
        "label",
        {},
        h("input", {
          type: "radio",
          name: id,
          value: v,
          checked: value === v,
          onchange: () => {
            change(v);
            doing(async () => {});
          },
        }),
        title,
      ),
    ),
  );
}

const heading = (name, description, action) =>
  h(
    "div",
    { className: "heading" },
    h("div", {}, h("h2", {}, name), h("p", {}, description)),
    action,
  );

function overviewView() {
  let seconds = "900";
  const range = segments(
    "range",
    "Chart range",
    [
      ["900", "15 min"],
      ["3600", "1 hour"],
    ],
    seconds,
    (v) => (seconds = v),
  );
  const stats = h("div", { className: "stats" });
  const figures = ["running", "starts", "vcpu", "memory"].map((n) =>
    h("figure", { id: `${n}-chart` }),
  );
  const members = h("div", { id: "members" });
  const node = h(
    "section",
    {},
    heading("Overview", "Fleet capacity and sandbox activity across all nodes.", range),
    stats,
    h("div", { className: "charts" }, ...figures),
    h("h3", {}, "Cluster members"),
    members,
  );
  async function update() {
    const c = fleet(await ask(asOperator(), "GET", "/admin/cluster"));
    const now = c.history.at(-1);
    const nodes = c.members.filter((m) => m.node);
    const alive = nodes.filter((m) => m.state === "alive").length;
    const hour = c.history.reduce((sum, s) => sum + (s.starts ?? 0), 0);
    stats.replaceChildren(
      stat("Running sandboxes", now?.sandboxes ?? "—", `${hour} started in the last hour`),
      stat("Nodes", `${alive} / ${nodes.length}`, alive === nodes.length ? "All alive" : ""),
      stat(
        "vCPU allocated",
        now ? `${now.vcpusUsed} / ${now.vcpus}` : "—",
        null,
        now && meter("vCPU", now.vcpusUsed, now.vcpus),
      ),
      stat(
        "Memory allocated",
        now ? mib(now.memoryUsedMB) : "—",
        now ? `of ${mib(now.memoryMB)}` : "",
        now && meter("Memory", now.memoryUsedMB, now.memoryMB),
      ),
      stat("Template builds", now?.builds ?? "—", "running now"),
    );
    const since = Date.now() - Number(seconds) * 1000;
    const kept = c.history.filter((s) => s.ts >= since);
    const points = (of, ref) => thinned(kept, (s) => s.ts, of, ref);
    const minutes = new Map();
    for (const s of kept) {
      const at = Math.floor(s.ts / 60_000);
      minutes.set(at, (minutes.get(at) ?? 0) + (s.starts ?? 0));
    }
    const [running, starts, vcpu, memory] = figures;
    chart(
      running,
      "Running sandboxes",
      points((s) => s.sandboxes),
      {
        kind: "line",
        unit: "running",
      },
    );
    const perMinute = [...minutes].map(([at, value]) => ({
      label: new Date(at * 60_000).toLocaleTimeString(),
      value,
    }));
    chart(starts, "Sandbox starts per minute", perMinute, { kind: "bar", unit: "started" });
    chart(
      vcpu,
      "vCPU",
      points(
        (s) => s.vcpusUsed,
        (s) => s.vcpus,
      ),
      { kind: "line", unit: "vCPU", against: "capacity" },
    );
    chart(
      memory,
      "Memory",
      points(
        (s) => s.memoryUsedMB,
        (s) => s.memoryMB,
      ),
      { kind: "line", unit: "MiB", against: "capacity" },
    );
    members.replaceChildren(
      table(
        ["Member", "State", "Roles", "Raft", "Platform", "Sandboxes", "Version", "Up"],
        c.members.map((m) => [
          h(
            "span",
            { title: m.id },
            m.node ? link(`nodes/${enc(m.id)}`, memberName(m)) : memberName(m),
            m.id === c.localID ? " (this server)" : "",
            h("small", {}, m.clusterURL),
          ),
          m.state,
          [m.roles.driver && "driver", m.roles.node && "node"].filter(Boolean).join(" + "),
          raftRole(m),
          m.node ? `${m.node.os}/${m.node.arch} · ${m.node.backend}` : "—",
          m.node ? String(m.node.sandboxes) : "—",
          m.version,
          m.startedAt ? lasting(Date.now() - new Date(m.startedAt).getTime()) : "—",
        ]),
      ),
    );
  }
  return { node, update };
}

function raftRole(m) {
  if (!m.raft) return "—";
  if (m.raft.leader === m.id) return `leader · term ${m.raft.term}`;
  return m.raft.voter ? "voter" : "learner";
}

// Keep free-text searches out of the address.
const filter = { state: "", team: "", words: "" };

const TIMEOUTS = [
  ["300", "5 minutes"],
  ["900", "15 minutes"],
  ["3600", "1 hour"],
  ["28800", "8 hours"],
  ["86400", "24 hours"],
];

/** Resumes a paused sandbox, as vibemon does: for 15 minutes. */
const resume = (team, id) =>
  ask(asTeam(team), "POST", `/v2/sandboxes/${enc(id)}/connect`, { timeout: 900 });
const pause = (team, id) => ask(asTeam(team), "POST", `/sandboxes/${enc(id)}/pause`, {});
const kill = (team, id) => ask(asTeam(team), "DELETE", `/sandboxes/${enc(id)}`);
const killQuestion = (id) =>
  `Kill ${id}? Its disk, memory and any paused state are deleted. This cannot be undone.`;

// Sandboxes with a press that is not answered yet.
const busy = new Set();

/** The buttons of a sandbox, off while one of them is waited for. */
function acts(team, s, dialog) {
  const id = s.sandboxID;
  const all = h("span", { className: "actions" });
  const one = (text, run) => {
    const b = h("button", { type: "button", disabled: busy.has(id) });
    if (text === "Kill") b.className = "danger";
    b.textContent = busy.has(id) ? "waiting…" : text;
    b.addEventListener("click", async () => {
      dialog.close();
      busy.add(id);
      for (const other of all.children) other.disabled = true;
      b.textContent = "waiting…";
      try {
        await run();
        $("trouble").textContent = "";
      } catch (e) {
        $("trouble").textContent = e.message;
      }
      busy.delete(id);
      await view.update?.().catch((e) => ($("trouble").textContent = e.message));
    });
    all.append(b);
  };
  if (s.state === "running") one("Pause", () => pause(team, id));
  else one("Resume", () => resume(team, id));
  one("+10 min", () => {
    const left = Math.max(0, (Date.parse(s.endAt) - Date.now()) / 1000);
    return ask(asTeam(team), "POST", `/sandboxes/${enc(id)}/timeout`, {
      timeout: Math.round(left + 600),
    });
  });
  one("Kill", async () => {
    if (confirm(killQuestion(id))) await kill(team, id);
  });
  return all;
}

/** The form that starts a sandbox. */
function createForm(teams) {
  const team = select(
    "new-team",
    teams.map((t) => [t.teamID, t.system ? `${t.name} (system)` : t.name]),
    { onchange: () => doing(suggest) },
  );
  team.value = filter.team || (teams.find((t) => !t.system) ?? teams[0])?.teamID || "";
  const names = h("datalist", { id: "template-names" });
  const template = h("input", { id: "template", value: "base", required: true });
  template.setAttribute("list", "template-names");
  const timeout = select("new-timeout", TIMEOUTS);
  timeout.value = "900";
  const autoPause = h("input", { id: "auto-pause", type: "checkbox" });
  const internet = h("input", { id: "internet", type: "checkbox", checked: true });
  const metadata = h("input", { id: "new-metadata", placeholder: "name=value" });

  async function suggest() {
    const templates = await ask(asTeam(team.value), "GET", "/templates");
    const snapshots = await askAll(asTeam(team.value), "/snapshots");
    const all = new Set([
      "base",
      ...templates.flatMap((t) => (t.names?.length ? t.names : [t.templateID])),
      ...snapshots.map((s) => s.snapshotID),
    ]);
    names.replaceChildren(...[...all].map((value) => h("option", { value })));
  }

  async function create() {
    const [name, ...rest] = metadata.value.split("=");
    const made = await ask(asTeam(team.value), "POST", "/v2/sandboxes", {
      templateID: template.value.trim(),
      timeout: Number(timeout.value),
      autoPause: autoPause.checked,
      allow_internet_access: internet.checked,
      metadata: { createdBy: "microvm-page", ...(name ? { [name]: rest.join("=") } : {}) },
    });
    location.hash = `#/sandboxes/${enc(made.sandboxID)}`;
  }

  const error = h("output", { role: "alert" });
  const form = h(
    "form",
    {
      id: "new-form",
      onsubmit: (e) => {
        e.preventDefault();
        const button = form.querySelector("button");
        button.disabled = true;
        error.textContent = "";
        create()
          .catch((e) => (error.textContent = e.message))
          .finally(() => (button.disabled = false));
      },
    },
    operator ? labelled("Team", team) : null,
    labelled("Template", template),
    names,
    labelled("Timeout", timeout),
    labelled("Pause instead of kill on timeout", autoPause),
    labelled("Internet access", internet),
    labelled("Metadata", metadata),
    error,
    h("button", { className: "primary" }, "Start a sandbox"),
  );
  return { form, suggest };
}

// What a team started in each of the last 24 hours, from its events.
async function showStarted(figure) {
  const events = [];
  let part;
  do {
    part = await ask(
      asTeam(""),
      "GET",
      `/events/sandboxes?types=sandbox.lifecycle.created&limit=100&offset=${events.length}`,
    );
    events.push(...part);
  } while (part.length === 100 && events.length < 1000);
  const hour = 3_600_000;
  const first = Math.floor(Date.now() / hour) - 23;
  const points = Array.from({ length: 24 }, (_, i) => ({
    label: `${new Date((first + i) * hour).getHours()}:00`,
    value: 0,
  }));
  for (const e of events) {
    const at = Math.floor(Date.parse(e.timestamp) / hour) - first;
    if (at >= 0 && at < 24) points[at].value++;
  }
  const total = points.reduce((sum, p) => sum + p.value, 0);
  chart(figure, `Sandboxes started in the last 24 hours: ${total}`, points, {
    kind: "bar",
    unit: "started",
  });
}

async function sandboxesView() {
  const teams = operator ? await ask(asOperator(), "GET", "/admin/teams") : [];
  const { form, suggest } = createForm(teams);
  const words = h("input", {
    id: "words",
    "aria-label": "Filter sandboxes",
    type: "search",
    value: filter.words,
    placeholder: "Filter by ID, template, team, node, metadata…",
    oninput: () => {
      filter.words = words.value;
      render();
    },
  });
  const changed = (name, control) => {
    control.value = filter[name];
    control.addEventListener("change", () => {
      filter[name] = control.value;
      doing(async () => {});
    });
    return control;
  };
  const state = segments(
    "state",
    "Sandbox state",
    [
      ["", "All"],
      ["running", "Running"],
      ["paused", "Paused"],
    ],
    filter.state,
    (v) => (filter.state = v),
  );
  const team = changed(
    "team",
    select("team", [["", "All teams"], ...teams.map((t) => [t.teamID, t.name])]),
  );
  team.setAttribute("aria-label", "Team");
  const count = h("span", { id: "count", role: "status" });
  const dialog = h(
    "dialog",
    { "aria-labelledby": "new-title" },
    h(
      "div",
      { className: "heading" },
      h("h3", { id: "new-title" }, "New sandbox"),
      h("button", { onclick: () => dialog.close() }, "Cancel"),
    ),
    form,
  );
  const open = h(
    "button",
    {
      id: "new-sandbox",
      className: "primary",
      onclick: () => {
        if (operator && filter.team) $("new-team").value = filter.team;
        dialog.showModal();
        $("template").focus();
        suggest().catch((e) => (form.querySelector("output").textContent = e.message));
      },
    },
    "+ New Sandbox",
  );
  const actions = h("dialog", { id: "actions", "aria-labelledby": "actions-title" });
  function rowMenu(s) {
    return h(
      "button",
      {
        "aria-label": "Actions for " + s.sandboxID,
        "aria-haspopup": "dialog",
        disabled: busy.has(s.sandboxID),
        onclick: () => {
          actions.replaceChildren(
            h("h3", { id: "actions-title" }, s.sandboxID),
            acts(s.teamID ?? "", s, actions),
            h("button", { onclick: () => actions.close() }, "Cancel"),
          );
          actions.showModal();
        },
      },
      busy.has(s.sandboxID) ? "…" : "•••",
    );
  }
  const list = h("div", { id: "list" });
  const started = h("figure", { id: "started-chart" });
  const node = h(
    "section",
    {},
    heading(
      "Sandboxes",
      operator
        ? "Running and paused sandboxes across all teams."
        : "Running and paused sandboxes for your team.",
      open,
    ),
    dialog,
    actions,
    h(
      "div",
      { className: "filters" },
      words,
      state,
      operator ? team : null,
      count,
      button("↻", async () => {}, { "aria-label": "Refresh sandboxes", title: "Refresh" }),
    ),
    list,
    operator ? null : started,
  );

  let all = [];
  async function update() {
    const query = new URLSearchParams();
    if (filter.state) query.set("state", filter.state);
    if (operator && filter.team) query.set("team", filter.team);
    all = operator
      ? await askAll(asOperator(), `/admin/sandboxes?limit=500&${query}`)
      : await askAll(asTeam(""), `/v2/sandboxes?${query}`);
    render();
    if (!operator) await showStarted(started);
  }
  function render() {
    const needle = filter.words.trim().toLowerCase();
    const tags = (s) => Object.entries(s.metadata ?? {}).map(([n, v]) => `${n}=${v}`);
    const rows = all.filter((s) => {
      const hay = [
        s.sandboxID,
        s.templateID,
        s.alias,
        s.teamName,
        s.teamID,
        s.nodeID,
        hosts.get(s.nodeID),
        ...tags(s),
      ];
      return hay.join(" ").toLowerCase().includes(needle);
    });
    count.textContent = `${rows.length} shown`;
    if (!rows.length)
      list.replaceChildren(
        h(
          "p",
          { id: "none" },
          filter.words || filter.team || filter.state
            ? "No matches. Try changing the filters."
            : "No sandboxes yet. Choose New Sandbox to start one.",
        ),
      );
    else {
      list.replaceChildren(
        table(
          ["Sandbox", "Team", "State", "Node", "Resources", "Started", "Ends", "Actions"],
          rows.map((s) => [
            h(
              "span",
              {},
              link(`sandboxes/${enc(s.sandboxID)}`, s.sandboxID),
              h("small", {}, s.alias || s.templateID),
              h("small", {}, tags(s).join("  ")),
            ),
            teamLink(s),
            h("span", { className: s.state === "running" ? "running" : "paused" }, s.state),
            nodeLink(s.nodeID),
            `${s.cpuCount} vCPU, ${mib(s.memoryMB)}`,
            h("span", { title: when(s.startedAt) }, ago(s.startedAt)),
            s.state === "running"
              ? h("span", { title: when(s.endAt) }, lasting(Date.parse(s.endAt) - Date.now()))
              : "—",
            rowMenu(s),
          ]),
        ),
      );
    }
  }
  return { node, update };
}

// One sandbox

function templateLabel(value) {
  async function copy({ currentTarget }) {
    try {
      await navigator.clipboard.writeText(value);
      currentTarget.textContent = "Copied";
    } catch {
      prompt("Copy template ID", value);
    }
  }
  const control = h("button", { "aria-label": "Copy template ID", onclick: copy }, "Copy");
  return h("span", {}, value, " ", control);
}

async function sandboxView(id, tab = "terminal") {
  const names = ["terminal", "files", "metrics", "logs"];
  if (!names.includes(tab)) tab = "terminal";
  let row = { teamID: "" };
  if (operator) {
    [row] = await askAll(asOperator(), `/admin/sandboxes?id=${enc(id)}`);
    if (!row) throw new Error("It was killed or never existed.");
  }
  const team = row.teamID;
  const load = () => ask(asTeam(team), "GET", `/sandboxes/${enc(id)}`);
  let detail = await load();
  const head = h("div", {});
  const actions = h("p", { id: "one-acts" });
  const info = h("div", { id: "one-facts" });
  const tabs = h(
    "p",
    { className: "tabs" },
    ...names.map((t) => {
      const a = link(`sandboxes/${enc(id)}/${t}`, t);
      if (t === tab) a.setAttribute("aria-current", "page");
      return a;
    }),
  );
  const body = h("div", {});
  const node = h(
    "section",
    { id: "one" },
    link("sandboxes", "← Sandboxes"),
    head,
    actions,
    info,
    tabs,
    body,
  );
  const envd = () => ({
    "E2b-Sandbox-Id": id,
    "E2b-Sandbox-Port": "49983",
    "X-Access-Token": detail.envdAccessToken,
  });
  let panel = null;
  let shown = "";

  async function update() {
    detail = await load();
    const running = detail.state === "running";
    head.replaceChildren(
      h("h2", {}, id),
      h(
        "p",
        {},
        `${detail.state} · ${detail.alias || detail.templateID} · ${detail.cpuCount} vCPU · ` +
          `${mib(detail.memoryMB)} memory · ${mib(detail.diskSizeMB)} disk`,
      ),
    );
    const extend = (seconds, text) =>
      button(
        `End in ${text}`,
        () =>
          ask(asTeam(team), "POST", `/sandboxes/${enc(id)}/timeout`, { timeout: Number(seconds) }),
        { disabled: !running },
      );
    actions.replaceChildren(
      running ? button("Pause", () => pause(team, id)) : button("Resume", () => resume(team, id)),
      button(
        "Kill",
        async () => {
          if (!confirm(killQuestion(id))) return;
          await kill(team, id);
          location.hash = "#/sandboxes";
        },
        { className: "danger" },
      ),
      ...TIMEOUTS.filter(([s]) => s !== "900").map(([s, text]) => extend(s, text)),
    );
    const tags = Object.entries(detail.metadata ?? {}).map(([n, v]) => `${n}=${v}`);
    info.replaceChildren(
      facts([
        ["Team", operator ? teamLink(row) : "yours"],
        ["Node", nodeLink(row.nodeID)],
        ["Template", templateLabel(detail.templateID)],
        ["Started", h("span", { title: when(detail.startedAt) }, ago(detail.startedAt))],
        [running ? "Ends" : "Paused", when(detail.endAt)],
        ["On timeout", detail.lifecycle?.onTimeout === "pause" ? "Pause" : "Kill"],
        ["Auto-resume", detail.lifecycle?.autoResume ? "On" : "Off"],
        ["Internet", detail.allowInternetAccess === false ? "Blocked" : "Allowed"],
        ["envd", detail.envdVersion],
        ["Metadata", tags.join("  ") || "—"],
      ]),
    );
    const want = (tab === "terminal" || tab === "files") && !running ? "paused" : tab;
    if (want !== shown) {
      panel?.leave?.();
      shown = want;
      panel = PANELS[want]({ id, team, envd, detail: () => detail });
      body.replaceChildren(panel.node);
    }
    await panel.update?.();
  }
  return { node, update, leave: () => panel?.leave?.() };
}

const pausedPanel = ({ id, team }) => ({
  node: h(
    "div",
    { id: "paused" },
    h("p", {}, "This sandbox is paused. Resume it to open a terminal or browse its files."),
    button("Resume sandbox", () => resume(team, id)),
  ),
});

// The terminal

// envd speaks in envelopes: a flag, a length of four bytes, and JSON.
function envelope(message) {
  const body = new TextEncoder().encode(JSON.stringify(message));
  const all = new Uint8Array(5 + body.length);
  new DataView(all.buffer).setUint32(1, body.length);
  all.set(body, 5);
  return all;
}

async function* messages(stream) {
  const reader = stream.getReader();
  let held = new Uint8Array(0);
  for (;;) {
    if (held.length >= 5) {
      const size = new DataView(held.buffer, held.byteOffset).getUint32(1);
      if (held.length >= 5 + size) {
        yield {
          flag: held[0],
          ...JSON.parse(new TextDecoder().decode(held.subarray(5, 5 + size))),
        };
        held = held.slice(5 + size);
        continue;
      }
    }
    const { value, done } = await reader.read();
    if (done) return;
    const more = new Uint8Array(held.length + value.length);
    more.set(held);
    more.set(value, held.length);
    held = more;
  }
}

const toBase64 = (text) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));
const fromBase64 = (data) => Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
// A PTY can split an escape sequence between two replies. Keep its parser and
// grid with the shell. Only characters and palette colours reach the DOM.
const ANSI = [
  "#15171a",
  "#ef6c71",
  "#61ce8c",
  "#efbd65",
  "#73a7ff",
  "#ce88ea",
  "#54cace",
  "#d8dce2",
  "#707781",
  "#ff9397",
  "#93efac",
  "#ffda89",
  "#a4c9ff",
  "#e2aaff",
  "#8fe9eb",
  "#ffffff",
];

function palette(n) {
  if (n < 16) return ANSI[n];
  if (n >= 232) return `rgb(${Array(3).fill(8 + 10 * (n - 232))})`;
  const part = (div) => [0, 95, 135, 175, 215, 255][Math.floor((n - 16) / div) % 6];
  return `rgb(${[36, 6, 1].map(part)})`;
}

class TerminalScreen {
  constructor({ rows, cols }) {
    this.rows = rows;
    this.cols = cols;
    this.grid = Array.from({ length: rows }, () => []);
    this.history = [];
    this.x = this.y = this.top = 0;
    this.bottom = rows - 1;
    this.cursor = true;
    this.pen = {};
    this.mode = "";
    this.params = "";
  }

  resize({ rows, cols }) {
    // Keep the prompt on screen when the window gets shorter.
    const lost = Math.max(0, this.y - rows + 1);
    const dropped = this.grid.splice(0, lost);
    if (!this.primary) this.history = this.history.concat(dropped).slice(-1000);
    this.y -= lost;
    this.rows = rows;
    this.cols = cols;
    this.x = Math.min(this.x, cols - 1);
    this.top = 0;
    this.bottom = rows - 1;
    this.grid.length = Math.min(rows, this.grid.length);
    while (this.grid.length < rows) this.grid.push([]);
    for (const line of this.grid) if (line.length > cols) line.length = cols;
  }

  scroll() {
    const [line] = this.grid.splice(this.top, 1);
    this.grid.splice(this.bottom, 0, []);
    if (!this.primary && !this.top && this.bottom === this.rows - 1) {
      this.history.push(line);
      if (this.history.length > 1000) this.history.shift();
    }
  }

  down() {
    if (this.y === this.bottom) this.scroll();
    else this.y = Math.min(this.y + 1, this.rows - 1);
  }

  write(data) {
    for (const ch of data) {
      // Titles, links, clipboard controls and other strings are never acted on.
      if (this.mode === "string") {
        if (ch === "\x07" || (this.esc && ch === "\\")) this.mode = "";
        this.esc = ch === "\x1b";
      } else if (ch === "\x1b") {
        this.mode = "esc";
      } else if (this.mode === "esc") {
        this.mode = "";
        if (ch === "[") {
          this.mode = "csi";
          this.params = "";
        } else if ("]P_^X".includes(ch)) {
          this.mode = "string";
          this.esc = false;
        } else if ("()".includes(ch)) this.mode = "charset";
        else if (ch === "7" || ch === "8") this.control(ch === "7" ? "s" : "u", "");
        else if (ch === "M") {
          if (this.y === this.top) this.control("T", "");
          else this.y = Math.max(0, this.y - 1);
        } else if (ch === "D") this.down();
      } else if (this.mode === "charset") {
        this.mode = "";
      } else if (this.mode === "csi") {
        if (ch >= "@" && ch <= "~") {
          this.mode = "";
          this.control(ch, this.params);
        } else if (this.params.length < 128) this.params += ch;
      } else if (ch === "\r") this.x = 0;
      else if (ch === "\n") this.down();
      else if (ch === "\b") this.x = Math.max(0, this.x - 1);
      else if (ch === "\t") this.x = Math.min(this.cols - 1, (1 + Math.floor(this.x / 8)) * 8);
      else if (ch >= " " && ch !== "\x7f") {
        if (this.x >= this.cols) {
          this.x = 0;
          this.down();
        }
        this.grid[this.y][this.x++] = { ch, pen: this.pen };
      }
    }
  }

  control(final, raw) {
    const settings = raw.startsWith("?");
    const values = (settings ? raw.slice(1) : raw).split(";").map(Number);
    if (!values.every((v) => Number.isInteger(v) && v >= 0 && v <= 65535)) return;
    const [first, second] = values;
    const n = first || 1;
    if (settings) {
      if (final !== "h" && final !== "l") return;
      const on = final === "h";
      for (const code of values) {
        if (code === 25) this.cursor = on;
        if (code === 2004) this.bracketed = on;
        if (code === 1) this.application = on;
        if ([47, 1047, 1049].includes(code)) {
          if (on && !this.primary) {
            this.primary = { grid: this.grid, x: this.x, y: this.y, pen: this.pen };
            this.grid = Array.from({ length: this.rows }, () => []);
            this.x = this.y = 0;
            this.pen = {};
          } else if (!on && this.primary) {
            Object.assign(this, this.primary);
            this.primary = null;
            this.resize(this);
          }
        }
      }
      return;
    }
    const line = this.grid[this.y];
    switch (final) {
      case "A":
        this.y -= n;
        break;
      case "B":
        this.y += n;
        break;
      case "C":
        this.x += n;
        break;
      case "D":
        this.x -= n;
        break;
      case "G":
        this.x = n - 1;
        break;
      case "d":
        this.y = n - 1;
        break;
      case "H":
      case "f":
        this.y = n - 1;
        this.x = (second || 1) - 1;
        break;
      case "s":
        this.saved = [this.x, this.y];
        break;
      case "u":
        [this.x, this.y] = this.saved || [0, 0];
        break;
      case "r":
        if (n <= (second || this.rows) && (second || this.rows) <= this.rows) {
          this.top = n - 1;
          this.bottom = (second || this.rows) - 1;
          this.x = this.y = 0;
        }
        break;
      case "J":
        if (first === 3) {
          this.history = [];
          return;
        }
        for (let i = 0; i < this.rows; i++) {
          if (first === 2 || (first === 1 ? i < this.y : i > this.y)) this.grid[i] = [];
        }
        if (first !== 2) this.control("K", raw);
        return;
      case "K":
        if (first === 1) line.fill(null, 0, this.x + 1);
        else line.length = first === 2 ? 0 : Math.min(this.x, line.length);
        return;
      case "P":
        line.splice(this.x, n);
        return;
      case "X":
        line.fill(null, this.x, this.x + n);
        return;
      case "@":
        line.splice(this.x, 0, ...Array(Math.min(n, this.cols)).fill(null));
        line.length = Math.min(line.length, this.cols);
        return;
      case "S":
        for (let i = 0; i < Math.min(n, this.rows); i++) this.scroll();
        return;
      case "T":
        for (let i = 0; i < Math.min(n, this.rows); i++) {
          this.grid.splice(this.bottom, 1);
          this.grid.splice(this.top, 0, []);
        }
        return;
      case "m":
        this.colours(values);
        return;
      default:
        return;
    }
    this.x = Math.max(0, Math.min(this.cols - 1, this.x));
    this.y = Math.max(0, Math.min(this.rows - 1, this.y));
  }

  colours(values) {
    let pen = { ...this.pen };
    for (let i = 0; i < values.length; i++) {
      const n = values[i];
      if (!n) pen = {};
      else if (n === 1 || n === 22) pen.bold = n === 1;
      else if (n === 4 || n === 24) pen.underline = n === 4;
      else if (n === 7 || n === 27) pen.inverse = n === 7;
      else if (n === 39 || n === 49) delete pen[n === 39 ? "fg" : "bg"];
      else if (n === 38 || n === 48) {
        const key = n === 38 ? "fg" : "bg";
        const mode = values[++i];
        if (mode === 5 && values[i + 1] <= 255) pen[key] = palette(values[++i]);
        if (mode === 2 && i + 3 < values.length) {
          pen[key] = `rgb(${values.slice(i + 1, i + 4).map((v) => Math.min(v, 255))})`;
          i += 3;
        }
      } else if ((n >= 30 && n <= 37) || (n >= 90 && n <= 97))
        pen.fg = ANSI[(n % 10) + (n >= 90 ? 8 : 0)];
      else if ((n >= 40 && n <= 47) || (n >= 100 && n <= 107))
        pen.bg = ANSI[(n % 10) + (n >= 100 ? 8 : 0)];
    }
    this.pen = pen;
  }

  render(screen) {
    const fragment = document.createDocumentFragment();
    const draw = (line, cursor = -1) => {
      let start = 0;
      while (start < Math.max(line.length, cursor + 1)) {
        const pen = line[start]?.pen;
        let end = start + 1;
        while (end < line.length && start !== cursor && end !== cursor && line[end]?.pen === pen)
          end++;
        let text = "";
        for (let i = start; i < end; i++) text += line[i]?.ch ?? " ";
        const span = h("span", {}, text);
        if (pen) {
          span.style.color = pen.inverse ? pen.bg || "#15171a" : pen.fg || "";
          span.style.backgroundColor = pen.inverse ? pen.fg || "#d8dce2" : pen.bg || "";
          if (pen.bold) span.style.fontWeight = "bold";
          if (pen.underline) span.style.textDecoration = "underline";
        }
        if (start === cursor) span.className = "caret";
        fragment.append(span);
        start = end;
      }
      fragment.append("\n");
    };
    if (!this.primary) for (const line of this.history) draw(line);
    this.grid.forEach((line, i) =>
      draw(line, this.cursor && i === this.y ? Math.min(this.cols - 1, this.x) : -1),
    );
    screen.replaceChildren(fragment);
    screen.scrollTop = screen.scrollHeight;
  }
}

const KEYS = {
  Enter: "\r",
  Backspace: "\u007f",
  Tab: "\t",
  Home: "\x1b[H",
  End: "\x1b[F",
  Delete: "\x1b[3~",
  Insert: "\x1b[2~",
  PageUp: "\x1b[5~",
  PageDown: "\x1b[6~",
  Escape: "\u001b",
  ArrowUp: "\u001b[A",
  ArrowDown: "\u001b[B",
  ArrowRight: "\u001b[C",
  ArrowLeft: "\u001b[D",
};

const SHELL = "if command -v bash >/dev/null 2>&1; then exec bash -il; else exec sh -il; fi";

function terminalPanel({ envd }) {
  const user = select(
    "user",
    [
      ["", "the default user"],
      ["root", "root"],
    ],
    { onchange: () => doing(open) },
  );
  const status = h("span", { id: "phase" });
  const again = button("Reconnect", () => open());
  const screen = h("pre", { id: "screen", tabIndex: 0, "aria-label": "Terminal" });
  let shell = null;

  // Keys are sent one after the other, in the order they were typed.
  let sending = Promise.resolve();
  const headers = () => ({
    ...envd(),
    "Content-Type": "application/json",
    ...(shell?.user ? { Authorization: `Basic ${btoa(`${shell.user}:`)}` } : {}),
  });
  const call = (name, message, as) =>
    ask(as, "POST", `/process.Process/${name}`, message).catch(
      (e) => ($("trouble").textContent = e.message),
    );
  function type(input) {
    if (!shell?.pid) return;
    const [pid, as] = [shell.pid, headers()];
    sending = sending.then(() =>
      call("SendInput", { process: { pid }, input: { pty: toBase64(input) } }, as),
    );
  }
  const size = () => {
    const style = getComputedStyle(screen);
    const measure = document.createElement("canvas").getContext("2d");
    measure.font = `${style.fontSize} ${style.fontFamily}`;
    return {
      cols: Math.max(
        20,
        Math.floor(
          (screen.clientWidth - 2 * parseFloat(style.paddingLeft)) / measure.measureText("M").width,
        ),
      ),
      rows: Math.max(
        5,
        Math.floor(
          (screen.clientHeight - 2 * parseFloat(style.paddingTop)) / parseFloat(style.lineHeight),
        ),
      ),
    };
  };
  const paint = (session) => {
    if (session.frame) return;
    session.frame = requestAnimationFrame(() => {
      session.frame = 0;
      if (shell === session) session.display.render(screen);
    });
  };
  const observer = new ResizeObserver(() => {
    if (!shell?.pid) return;
    const next = size();
    if (next.rows === shell.display.rows && next.cols === shell.display.cols) return;
    shell.display.resize(next);
    paint(shell);
    call("Update", { process: { pid: shell.pid }, pty: { size: next } }, headers());
  });
  observer.observe(screen);

  function close() {
    if (!shell) return;
    // The shell goes with whoever leaves it.
    if (shell.pid) {
      call("SendSignal", { process: { pid: shell.pid }, signal: "SIGNAL_SIGKILL" }, headers());
    }
    cancelAnimationFrame(shell.frame);
    shell.stop.abort();
    shell = null;
  }

  async function open() {
    close();
    const dimensions = size();
    const mine = {
      stop: new AbortController(),
      pid: 0,
      user: user.value,
      display: new TerminalScreen(dimensions),
    };
    shell = mine;
    screen.textContent = "";
    status.textContent = "Connecting…";
    again.textContent = "Reconnect";
    const r = await fetch("/process.Process/Start", {
      method: "POST",
      headers: { ...headers(), "Content-Type": "application/connect+json" },
      body: envelope({
        process: { cmd: "/bin/sh", args: ["-c", SHELL], envs: { TERM: "xterm-256color" } },
        pty: { size: dimensions },
      }),
      signal: mine.stop.signal,
    });
    if (!r.ok) {
      status.textContent = "Disconnected";
      throw new Error(`the terminal did not open: ${r.status}`);
    }
    const text = new TextDecoder();
    (async () => {
      for await (const m of messages(r.body)) {
        if (shell !== mine) return;
        if (m.error) $("trouble").textContent = m.error.message;
        const event = m.event || {};
        if (event.start) {
          mine.pid = event.start.pid;
          status.textContent = "Connected";
          again.textContent = "Restart";
          screen.focus();
        }
        if (event.data) {
          mine.display.write(text.decode(fromBase64(event.data.pty), { stream: true }));
          paint(mine);
        }
        if (event.end) {
          mine.pid = 0;
          mine.display.cursor = false;
          mine.display.write(`\r\n[${event.end.status}]\r\n`);
          paint(mine);
          status.textContent = "Exited";
          again.textContent = "Reconnect";
        }
      }
    })().catch(() => {
      if (shell === mine) status.textContent = "Disconnected";
    });
  }

  screen.addEventListener("keydown", (e) => {
    if (e.metaKey) return;
    let input = KEYS[e.key];
    if (shell?.display.application && e.key.startsWith("Arrow")) input = input.replace("[", "O");
    if (e.ctrlKey && /^[a-z]$/.test(e.key)) input = String.fromCharCode(e.key.charCodeAt(0) - 96);
    else if (!input && e.key.length === 1 && !e.ctrlKey) input = e.key;
    if (!input) return;
    e.preventDefault();
    type(input);
  });
  screen.addEventListener("paste", (e) => {
    e.preventDefault();
    const text = e.clipboardData.getData("text");
    type(shell?.display.bracketed ? `\x1b[200~${text}\x1b[201~` : text);
  });
  const node = h("div", {}, h("p", {}, status, " ", labelled("Run as", user), " ", again), screen);
  // It opens once it is on the page, where it has a size.
  queueMicrotask(() => doing(open));
  return {
    node,
    leave: () => {
      observer.disconnect();
      close();
    },
  };
}

// Files

// What a look at a file shows of it.
const MOST_SHOWN = 256 * 1024;
// Pictures that are shown as pictures; others can hold programs.
const PICTURES = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif" };

const under = (folder, name) => `${folder.replace(/\/$/, "")}/${name}`;
const above = (path) => path.slice(0, path.lastIndexOf("/")) || "/";

function filesPanel({ envd }) {
  let folder = "";
  let home = "";
  const crumbs = h("nav", { id: "crumbs", "aria-label": "Path" });
  const path = h("input", { id: "folder" });
  const list = h("div", { id: "files" });
  const note = h("p", { id: "uploading", role: "status" });
  const shown = h("div", { id: "preview" });

  const files = (name, message) =>
    ask(
      { ...envd(), "Content-Type": "application/json" },
      "POST",
      `/filesystem.Filesystem/${name}`,
      message,
    );
  const address = (file) => `/files?path=${enc(file)}`;

  async function fetched(file, more = {}) {
    const r = await fetch(address(file), { headers: { ...envd(), ...more } });
    if (!r.ok) throw new Error(`${file} cannot be read`);
    return r.blob();
  }

  async function download(f) {
    // Never as what it says it is: it is saved, not shown.
    const blob = new Blob([await fetched(f.path)], { type: "application/octet-stream" });
    const a = h("a", { href: URL.createObjectURL(blob), download: f.name });
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
  }

  async function look(f) {
    const picture = PICTURES[f.name.split(".").pop().toLowerCase()];
    const parts = [h("h4", {}, f.path), button("Download", () => download(f))];
    if (picture) {
      const src = URL.createObjectURL(new Blob([await fetched(f.path)], { type: picture }));
      parts.push(h("img", { src, alt: f.name, onload: () => URL.revokeObjectURL(src) }));
    } else {
      const blob = await fetched(f.path, { Range: `bytes=0-${MOST_SHOWN - 1}` });
      const text = await blob.slice(0, MOST_SHOWN).text();
      if (text.slice(0, 8192).includes("\0")) {
        parts.push(h("p", {}, "This looks like a binary file. Download it to look at it."));
      } else {
        parts.push(h("pre", {}, text));
        if (Number(f.size) > MOST_SHOWN) {
          parts.push(h("p", {}, `Showing the first ${bytes(MOST_SHOWN)}.`));
        }
      }
    }
    shown.replaceChildren(
      ...parts,
      button("Close", () => shown.replaceChildren()),
    );
  }

  async function upload(all) {
    for (const file of all) {
      note.textContent = `Uploading ${file.name} (${bytes(file.size)})…`;
      const form = new FormData();
      form.append("file", file, file.name);
      const r = await fetch(address(under(folder, file.name)), {
        method: "POST",
        headers: envd(),
        body: form,
      });
      if (!r.ok) throw new Error(`${file.name} was not added`);
    }
    note.textContent = "";
    await go(folder);
  }

  async function go(to) {
    const { entries = [] } = await files("ListDir", { path: to, depth: 1 });
    folder = to;
    path.value = to;
    const parts = to.split("/").filter(Boolean);
    const crumb = (text, at) => button(text, () => go(at));
    crumbs.replaceChildren(
      crumb("/", "/"),
      ...parts.map((p, i) => crumb(p, `/${parts.slice(0, i + 1).join("/")}`)),
    );
    const isFolder = (f) => f.type === "FILE_TYPE_DIRECTORY";
    entries.sort((a, b) => isFolder(b) - isFolder(a) || a.name.localeCompare(b.name));
    if (!entries.length) {
      list.replaceChildren(h("p", {}, "This folder is empty."));
      return;
    }
    list.replaceChildren(
      table(
        ["Name", "Size", "Permissions", "Owner", "Modified", "Do"],
        entries.map((f) => [
          h(
            "span",
            {},
            button(f.name + (isFolder(f) ? "/" : ""), async () => {
              if (isFolder(f)) return go(f.path);
              // A link may lead to a folder.
              if (f.type === "FILE_TYPE_SYMLINK") {
                const to = await files("Stat", { path: f.path }).catch(() => null);
                if (to && isFolder(to.entry)) return go(f.path);
              }
              await look(f);
            }),
            f.symlinkTarget ? h("small", {}, `→ ${f.symlinkTarget}`) : null,
          ),
          isFolder(f) ? "—" : bytes(Number(f.size ?? 0)),
          f.permissions ?? "",
          f.group && f.group !== f.owner ? `${f.owner}:${f.group}` : (f.owner ?? ""),
          f.modifiedTime ? h("span", { title: when(f.modifiedTime) }, ago(f.modifiedTime)) : "—",
          h(
            "span",
            {},
            isFolder(f) ? null : button("Download", () => download(f)),
            button("Rename", async () => {
              const name = prompt(`New name for ${f.name}`, f.name);
              if (!name || name === f.name) return;
              await files("Move", { source: f.path, destination: under(above(f.path), name) });
              await go(folder);
            }),
            sure(
              "Delete",
              `Delete ${f.path}${isFolder(f) ? " and everything inside it" : ""}?`,
              async () => {
                await files("Remove", { path: f.path });
                await go(folder);
              },
            ),
          ),
        ]),
      ),
    );
  }

  const picker = h("input", {
    id: "upload",
    type: "file",
    multiple: true,
    onchange: () =>
      doing(async () => {
        await upload([...picker.files]);
        picker.value = "";
      }),
  });
  const node = h(
    "div",
    {
      ondragover: (e) => e.preventDefault(),
      ondrop: (e) => {
        e.preventDefault();
        doing(() => upload([...e.dataTransfer.files]));
      },
    },
    crumbs,
    h(
      "form",
      {
        id: "files-form",
        onsubmit: (e) => {
          e.preventDefault();
          doing(() => go(path.value));
        },
      },
      labelled("Folder", path),
      h("button", {}, "List"),
      button("Parent", () => go(above(folder))),
      button("Home", () => go(home)),
      button("New folder", async () => {
        const name = prompt(`New folder in ${folder}`);
        if (!name) return;
        await files("MakeDir", { path: under(folder, name) });
        await go(folder);
      }),
      button("Refresh", () => go(folder)),
    ),
    h("p", {}, labelled("Add files here, or drop them on this page", picker)),
    note,
    list,
    shown,
  );
  doing(async () => {
    const stat = await files("Stat", { path: "~" }).catch(() => null);
    home = stat?.entry.path || "/";
    await go(home);
  });
  return { node };
}

// Metrics and logs

function metricsPanel({ id, team, detail }) {
  const range = select(
    "range",
    [
      ["900", "15 minutes"],
      ["3600", "hour"],
      ["21600", "6 hours"],
      ["0", "whole of its life"],
    ],
    { onchange: () => doing(async () => {}) },
  );
  const stats = h("div", { className: "stats" });
  const figures = ["cpu", "memory", "disk"].map((n) => h("figure", { id: `${n}-chart` }));
  const node = h(
    "div",
    {},
    h("p", {}, labelled("Of the last", range)),
    stats,
    h("div", { className: "charts" }, ...figures),
  );
  async function update() {
    const born = Math.floor(Date.parse(detail().startedAt) / 1000);
    const back = Number(range.value);
    const start = back ? Math.max(born, Math.floor(Date.now() / 1000) - back) : born;
    const all = await ask(asTeam(team), "GET", `/sandboxes/${enc(id)}/metrics?start=${start}`);
    const m = all.at(-1);
    if (!m) return stats.replaceChildren(h("p", {}, "No samples in this range."));
    const mb = (n) => n / 1048576;
    stats.replaceChildren(
      stat("CPU", `${m.cpuUsedPct.toFixed(0)} %`, `of ${m.cpuCount} vCPU`),
      stat(
        "Memory",
        bytes(m.memUsed),
        h("span", {}, `of ${bytes(m.memTotal)} `, meter("Memory used", m.memUsed, m.memTotal)),
      ),
      stat(
        "Disk",
        bytes(m.diskUsed),
        h("span", {}, `of ${bytes(m.diskTotal)} `, meter("Disk used", m.diskUsed, m.diskTotal)),
      ),
    );
    const points = (of, ref) => thinned(all, (u) => u.timestampUnix * 1000, of, ref);
    const [cpu, memory, disk] = figures;
    chart(
      cpu,
      "CPU",
      points((u) => u.cpuUsedPct),
      { kind: "line", top: 100, unit: "%" },
    );
    chart(
      memory,
      "Memory",
      points(
        (u) => mb(u.memUsed),
        (u) => mb(u.memTotal),
      ),
      { kind: "line", unit: "MiB", against: "total" },
    );
    chart(
      disk,
      "Disk",
      points(
        (u) => mb(u.diskUsed),
        (u) => mb(u.diskTotal),
      ),
      { kind: "line", unit: "MiB", against: "total" },
    );
  }
  return { node, update };
}

function logsPanel({ id, team }) {
  let wait = 0;
  const search = h("input", {
    id: "search",
    type: "search",
    oninput: () => {
      clearTimeout(wait);
      wait = setTimeout(() => doing(async () => {}), 300);
    },
  });
  const level = select(
    "level",
    [
      ["", "all"],
      ["info", "info"],
      ["warn", "warn"],
      ["error", "error"],
    ],
    { onchange: () => doing(async () => {}) },
  );
  const follow = h("input", { id: "follow", type: "checkbox", checked: true });
  const lines = h("pre", { id: "logs" });
  const node = h(
    "div",
    {},
    h(
      "p",
      {},
      labelled("Search", search),
      " ",
      labelled("Lowest level", level),
      " ",
      labelled("Follow", follow),
      " ",
      button("Refresh", () => read()),
    ),
    lines,
  );
  async function read() {
    const query = new URLSearchParams({ limit: "500", direction: "backward" });
    if (level.value) query.set("level", level.value);
    if (search.value.trim()) query.set("search", search.value.trim());
    const { logs } = await ask(asTeam(team), "GET", `/v2/sandboxes/${enc(id)}/logs?${query}`);
    lines.textContent = logs
      .reverse()
      .map((l) => {
        const fields = Object.entries(l.fields ?? {})
          .filter(([name]) => name !== "logger")
          .map(([name, value]) => `${name}=${value}`);
        return [l.timestamp, l.level, l.message, ...fields].join("  ");
      })
      .join("\n");
    if (!logs.length) lines.textContent = "No log lines.";
    if (follow.checked) lines.scrollTop = lines.scrollHeight;
  }
  let last = "";
  // Without following, the lines stay until what is asked for changes.
  async function update() {
    const asked = `${level.value} ${search.value}`;
    if (follow.checked || asked !== last) await read();
    last = asked;
  }
  return { node, update };
}

const PANELS = {
  terminal: terminalPanel,
  files: filesPanel,
  metrics: metricsPanel,
  logs: logsPanel,
  paused: pausedPanel,
};

// Nodes and teams

/** What an operator may set a node to; the two that stop work ask first. */
function nodeActs(m) {
  const set = (status) => ask(asOperator(), "POST", `/nodes/${enc(m.id)}`, { status });
  const off = (status) => m.node.status === status;
  const to = (status, text, question) => {
    const b = question ? sure(text, question, () => set(status)) : button(text, () => set(status));
    b.disabled = off(status);
    return b;
  };
  const name = memberName(m);
  return h(
    "span",
    {},
    to("ready", "Mark ready"),
    to(
      "draining",
      "Drain",
      `Drain ${name}? It takes no new sandboxes, and its sandboxes move to other nodes.`,
    ),
    to("unhealthy", "Mark unhealthy", `Mark ${name} unhealthy? Nothing is placed on it.`),
  );
}

const nodeHeads = [
  "Status",
  "Platform",
  "Sandboxes",
  "vCPU",
  "Memory",
  "Disk free",
  "Creates",
  "Do",
];

function nodeCells(m) {
  const n = m.node;
  return [
    n.status.replace("_", " "),
    `${n.os}/${n.arch} · ${n.backend}`,
    `${n.sandboxes}${n.builds ? `, ${n.builds} building` : ""}`,
    h("span", {}, `${n.vcpusUsed} / ${n.cpus} `, meter("vCPU allocation", n.vcpusUsed, n.cpus)),
    h(
      "span",
      {},
      `${mib(n.memoryUsedMB)} / ${mib(n.memoryMB)} `,
      meter("Memory allocation", n.memoryUsedMB, n.memoryMB),
    ),
    mib(n.diskFreeMB),
    `${n.createSuccesses ?? 0}${n.createFails ? `, ${n.createFails} failed` : ""}`,
    nodeActs(m),
  ];
}

function nodesView() {
  const list = h("div", { id: "nodes" });
  const node = h("section", {}, h("h2", {}, "Nodes"), list);
  async function update() {
    const c = fleet(await ask(asOperator(), "GET", "/admin/cluster"));
    list.replaceChildren(
      table(
        ["Node", ...nodeHeads],
        c.members
          .filter((m) => m.node)
          .map((m) => [
            h("span", {}, link(`nodes/${enc(m.id)}`, memberName(m)), h("small", {}, m.clusterURL)),
            ...nodeCells(m),
          ]),
      ),
    );
  }
  return { node, update };
}

function nodeView(id) {
  const body = h("div", {});
  const node = h("section", { id: "node" }, body);
  async function update() {
    const c = fleet(await ask(asOperator(), "GET", "/admin/cluster"));
    const m = c.members.find((one) => one.id === id && one.node);
    if (!m) return body.replaceChildren(h("h2", {}, short(id)), h("p", {}, "Unknown node."));
    const n = m.node;
    const here = (await askAll(asOperator(), "/admin/sandboxes?limit=500")).filter(
      (s) => s.nodeID === id,
    );
    body.replaceChildren(
      h("h2", {}, memberName(m)),
      table(nodeHeads, [nodeCells(m)]),
      facts([
        [
          "Node ID",
          h(
            "span",
            {},
            `${id} `,
            button("Copy", () => navigator.clipboard.writeText(id)),
          ),
        ],
        ["Version", m.version],
        ["Hypervisor", n.backend],
        ["CPU", n.cpuModel || "—"],
        ["Addresses", m.addrs.join(", ") || "—"],
        ["Up", m.startedAt ? lasting(Date.now() - new Date(m.startedAt).getTime()) : "—"],
        ["Roles", [m.roles.driver && "driver", "node"].filter(Boolean).join(" + ")],
        ["Features", n.features?.join(", ") || "—"],
        ["Cached builds", String(n.cachedBuilds ?? 0)],
      ]),
      h("h3", {}, "Sandboxes on this node"),
      here.length
        ? table(
            ["Sandbox", "State", "Template", "CPU, memory", "Started", "Ends"],
            here.map((s) => [
              link(`sandboxes/${enc(s.sandboxID)}`, s.sandboxID),
              s.state,
              s.alias || s.templateID,
              `${s.cpuCount} vCPU, ${mib(s.memoryMB)}`,
              ago(s.startedAt),
              s.state === "running" ? lasting(Date.parse(s.endAt) - Date.now()) : "—",
            ]),
          )
        : h("p", {}, "No sandboxes."),
    );
  }
  return { node, update };
}

function teamsView() {
  const words = h("input", {
    id: "team-words",
    type: "search",
    oninput: () => doing(async () => {}),
  });
  const list = h("div", { id: "teams" });
  const node = h("section", {}, h("h2", {}, "Teams"), labelled("Find", words), list);
  async function update() {
    const needle = words.value.trim().toLowerCase();
    const teams = (await ask(asOperator(), "GET", "/admin/teams")).filter((t) =>
      `${t.name} ${t.slug} ${t.teamID}`.toLowerCase().includes(needle),
    );
    const rows = teams.map((t) => {
      const id = t.teamID;
      const total = t.sandboxes.running + t.sandboxes.paused;
      return [
        h(
          "span",
          {},
          h("strong", {}, t.name),
          t.system ? " (system)" : "",
          t.blocked ? " (blocked)" : "",
          h("small", {}, t.slug),
        ),
        h(
          "span",
          {},
          `${id} `,
          button("Copy", () => navigator.clipboard.writeText(id)),
        ),
        String(t.sandboxes.running),
        String(t.sandboxes.paused),
        String(t.limits.maxConcurrentSandboxes),
        `${t.limits.maxVcpus} vCPU, ${mib(t.limits.maxMemoryMB)}`,
        `${t.limits.maxLengthHours} h`,
        t.createdAt ? h("span", { title: when(t.createdAt) }, ago(t.createdAt)) : "—",
        h(
          "span",
          {},
          button("View sandboxes", () => {
            location.hash = `#/sandboxes?team=${enc(id)}`;
          }),
          sure(
            "Kill all sandboxes",
            `Kill every sandbox of ${t.name}? ${total} are killed and their state deleted.`,
            async () => {
              const path = `/admin/teams/${enc(id)}/sandboxes/kill`;
              const done = await ask(asOperator(), "POST", path);
              if (done.failedCount) throw new Error(`${done.failedCount} could not be killed`);
            },
          ),
          id === "local"
            ? null
            : sure("Delete team", `Delete ${t.name} and all it has?`, () =>
                ask(asOperator(), "DELETE", `/admin/teams/${enc(id)}`),
              ),
        ),
      ];
    });
    const heads = [
      "Team",
      "ID",
      "Running",
      "Paused",
      "Sandbox limit",
      "Per sandbox",
      "Max lifetime",
      "Created",
      "Do",
    ];
    list.replaceChildren(rows.length ? table(heads, rows) : h("p", {}, "No teams."));
  }
  return { node, update };
}

// Moving between views

let view = {};
let shows = 0;

/** One look at a time, so that an older answer never lands over a newer one; a
 *  look that is asked for meanwhile follows. */
function inTurn(update) {
  let looking = null;
  let again = false;
  return () => {
    again = true;
    looking ??= (async () => {
      try {
        while (again) {
          again = false;
          await update();
        }
      } finally {
        looking = null;
      }
    })();
    return looking;
  };
}

/** Shows what the address names: it holds names of things, and nothing secret. */
async function show() {
  const mine = ++shows;
  view.leave?.();
  view = {};
  $("view").replaceChildren();
  $("trouble").textContent = "";
  $("missing").hidden = true;
  if (!key) return;
  const [path, query] = location.hash.slice(2).split("?");
  const parts = path.split("/").filter(Boolean).map(decodeURIComponent);
  const [section = operator ? "" : "sandboxes", id, tab] = parts;
  if (section === "sandboxes" && !id && query) {
    const team = new URLSearchParams(query).get("team");
    Object.assign(filter, { team: (operator && team) || "", state: "", words: "" });
    history.replaceState(null, "", "#/sandboxes");
  }
  for (const link of document.querySelectorAll("nav a")) {
    if (link.hash === "#/" + (operator ? section : "sandboxes"))
      link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  try {
    let made;
    if (section === "sandboxes" && id) made = await sandboxView(id, tab);
    else if (section === "sandboxes" || !operator) made = await sandboxesView();
    else if (section === "nodes") made = id ? nodeView(id) : nodesView();
    else if (section === "teams") made = teamsView();
    else made = overviewView();
    if (mine !== shows) return made.leave?.();
    view = { ...made, update: made.update && inTurn(made.update) };
    $("view").replaceChildren(view.node);
    await view.update();
  } catch (e) {
    if (mine === shows) $("trouble").textContent = e.message;
  }
}

/** Finds out whose key this is, and shows what it may see. */
async function begin() {
  const auth = await fetch("/admin/cluster", { headers: asOperator(), cache: "no-store" });
  operator = auth.ok;
  if (operator) fleet(await auth.json());
  else if (!(await fetch("/v2/sandboxes?limit=1", { headers: asTeam("") })).ok) {
    signOut();
    $("trouble").textContent = "That key was not accepted.";
    return;
  }
  $("role").textContent = operator ? "admin" : "team";
  $("key-form").hidden = true;
  $("nav").hidden = false;
  for (const a of document.querySelectorAll("nav .operator")) a.hidden = !operator;
  await show();
}

function signOut() {
  key = "";
  hosts.clear();
  sessionStorage.removeItem("key");
  $("key-form").hidden = false;
  $("nav").hidden = true;
  for (const id of ["cluster", "node-count", "running-count"]) $(id).textContent = "";
  Object.assign(filter, { state: "", team: "", words: "" });
  $("key").focus();
  show();
}

$("key-form").addEventListener("submit", (e) => {
  e.preventDefault();
  key = $("key").value.trim();
  sessionStorage.setItem("key", key);
  $("key").value = "";
  $("trouble").textContent = "";
  begin();
});
document.querySelector(".skip").onclick = (event) => {
  event.preventDefault();
  $("view").focus();
};
$("sign-out").addEventListener("click", signOut);
addEventListener("hashchange", show);

if (key) begin();
setInterval(() => {
  if (!document.hidden) view.update?.().catch((e) => ($("trouble").textContent = e.message));
}, 3000);
