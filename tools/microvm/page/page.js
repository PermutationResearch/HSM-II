// The page shows and changes sandboxes through the same API as other programs,
// with the key that is typed into it. The key stays in this tab.
"use strict";
const $ = (id) => document.getElementById(id);
let key = sessionStorage.getItem("key") || "";
let admin = sessionStorage.getItem("admin") || "";
let chosen = null;
let terminal = null;

async function ask(method, path, body, headers = {}) {
  const r = await fetch(path, {
    method,
    headers: { "X-API-KEY": key, ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await r.text();
  const json =
    text && r.headers.get("content-type") === "application/json" ? JSON.parse(text) : text;
  if (!r.ok) throw new Error(json.message || `${r.status}`);
  return json;
}

/** Runs what a button asks for, and says what went wrong. */
async function doing(what) {
  try {
    await what();
    $("trouble").textContent = "";
    await refresh();
  } catch (e) {
    $("trouble").textContent = e.message;
  }
}

const make = (tag, text, then) => {
  const node = document.createElement(tag);
  node.textContent = text;
  if (then) node.addEventListener("click", then);
  return node;
};

// Sandboxes with a press that is not answered yet.
const busy = new Set();

// What the list shows, as the API's own filters.
let filter = "";

async function refresh() {
  const all = await ask("GET", `/v2/sandboxes${filter}`);
  $("app").hidden = false;
  $("key-form").hidden = true;
  $("none").hidden = all.length > 0;
  $("list").replaceChildren(...all.map(row));
  if (chosen && !all.some((s) => s.sandboxID === chosen.sandboxID)) choose(null);
  if (chosen) await showLogs();
  if (admin) await showNode();
}

const asOperator = (method, path, body) => ask(method, path, body, { "X-Admin-Token": admin });

async function showNode() {
  const [node] = await asOperator("GET", "/nodes");
  $("operator").hidden = false;
  $("admin-form").hidden = true;
  $("node").textContent = `This Mac is ${node.status}, with ${node.sandboxCount} running.`;
  $("drain").textContent = node.status === "draining" ? "Start new sandboxes again" : "Drain";
  $("drain").dataset.to = node.status === "draining" ? "ready" : "draining";
  await showTeams();
}

async function showTeams() {
  const teams = await asOperator("GET", "/admin/teams");
  const counts = await asOperator("GET", "/admin/sandboxes/running-counts");
  $("teams").replaceChildren(
    ...teams.map((t) => {
      const id = t.teamID;
      const running = counts.find((c) => c.teamID === id)?.runningSandboxCount ?? 0;
      const item = make("li", `${t.name}: ${running} running `);
      const act = (text, question, run) =>
        item.append(
          make("button", text, () => {
            if (confirm(question)) doing(run);
          }),
        );
      act("Stop its sandboxes", `Stop every sandbox of ${t.name}?`, () =>
        asOperator("POST", `/admin/teams/${id}/sandboxes/kill`),
      );
      if (!t.isDefault) {
        act("Delete team", `Delete ${t.name} and all it has?`, () =>
          asOperator("DELETE", `/admin/teams/${id}`),
        );
      }
      return item;
    }),
  );
}

function row(s) {
  const tr = document.createElement("tr");
  const name = make("td", "");
  name.append(make("button", s.sandboxID, () => doing(async () => choose(s))));
  const act = make("td", "");
  const id = s.sandboxID;
  const button = (text, run) => {
    const b = make("button", busy.has(id) ? "waiting…" : text, async () => {
      busy.add(id);
      for (const other of act.children) other.disabled = true;
      b.textContent = "waiting…";
      try {
        await doing(run);
      } finally {
        busy.delete(id);
        await doing(async () => {});
      }
    });
    b.disabled = busy.has(id);
    act.append(b);
  };
  if (s.state === "running") {
    button("Pause", () => ask("POST", `/sandboxes/${id}/pause`, {}));
  } else {
    button("Resume", () => ask("POST", `/sandboxes/${id}/resume`, {}));
  }
  button("+10 min", () => {
    const left = Math.max(0, (Date.parse(s.endAt) - Date.now()) / 1000);
    return ask("POST", `/sandboxes/${id}/timeout`, { timeout: Math.round(left + 600) });
  });
  button("Stop", () => ask("DELETE", `/sandboxes/${id}`));
  tr.append(
    name,
    make("td", s.templateID),
    make("td", s.state),
    make("td", `${s.cpuCount}, ${s.memoryMB} MB`),
    make("td", new Date(s.endAt).toLocaleString()),
    act,
  );
  return tr;
}

function choose(s) {
  if (terminal) terminal.stop.abort();
  terminal = null;
  chosen = s;
  $("one").hidden = !s;
  $("screen").textContent = "";
  $("files").replaceChildren();
  $("preview").hidden = true;
  if (!s) return;
  $("one-tags").textContent = Object.entries(s.metadata || {})
    .map(([n, v]) => `${n}=${v}`)
    .join("  ");
  $("one-name").textContent = s.sandboxID;
  $("one-use").textContent = "";
  if (s.state !== "running") return;
  ask("GET", `/sandboxes/${s.sandboxID}/metrics`).then(([m]) => {
    if (m) {
      const mib = (n) => Math.round(n / 1048576);
      $("one-use").textContent =
        `CPU ${m.cpuUsedPct.toFixed(0)} %, memory ${mib(m.memUsed)} of ${mib(m.memTotal)} MB, ` +
        `disk ${mib(m.diskUsed)} of ${mib(m.diskTotal)} MB`;
    }
  });
}

async function showLogs() {
  const { logs } = await ask(
    "GET",
    `/v2/sandboxes/${chosen.sandboxID}/logs?limit=200&direction=backward`,
  );
  $("logs").textContent = logs
    .reverse()
    .map((l) => `${l.timestamp}  ${l.message}`)
    .join("\n");
}

// envd speaks in envelopes: a flag, a length of four bytes, and JSON.
const envdHeaders = () => ({
  "X-API-KEY": key,
  "E2b-Sandbox-Id": chosen.sandboxID,
  "E2b-Sandbox-Port": "49983",
});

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
/** A terminal's colours and movements are left out: this shows plain text. */
const plain = (text) =>
  text.replace(/\u001b(\][^\u0007]*\u0007|\[[0-?]*[ -/]*[@-~]|.)/g, "").replace(/\r(?!\n)/g, "");

async function openTerminal() {
  if (terminal) terminal.stop.abort();
  const mine = { stop: new AbortController(), pid: 0 };
  terminal = mine;
  $("screen").textContent = "";
  const r = await fetch("/process.Process/Start", {
    method: "POST",
    headers: { ...envdHeaders(), "Content-Type": "application/connect+json" },
    body: envelope({
      process: { cmd: $("program").value, args: [], envs: { TERM: "dumb" } },
      pty: { size: { cols: 100, rows: 30 } },
    }),
    signal: mine.stop.signal,
  });
  if (!r.ok) throw new Error(`the terminal did not open: ${r.status}`);
  const text = new TextDecoder();
  (async () => {
    for await (const m of messages(r.body)) {
      if (m.error) $("trouble").textContent = m.error.message;
      const event = m.event || {};
      if (event.start) mine.pid = event.start.pid;
      if (event.data) {
        const screen = $("screen");
        screen.textContent += plain(text.decode(fromBase64(event.data.pty), { stream: true }));
        screen.scrollTop = screen.scrollHeight;
      }
      if (event.end) $("screen").textContent += `\n[${event.end.status}]\n`;
    }
  })().catch(() => {});
  $("screen").focus();
}

const keys = {
  Enter: "\r",
  Backspace: "\u007f",
  Tab: "\t",
  Escape: "\u001b",
  ArrowUp: "\u001b[A",
  ArrowDown: "\u001b[B",
  ArrowRight: "\u001b[C",
  ArrowLeft: "\u001b[D",
};

/** Keys are sent one after the other, in the order they were typed. */
let sending = Promise.resolve();
function type(input) {
  const pid = terminal && terminal.pid;
  if (!pid) return;
  const headers = { ...envdHeaders(), "Content-Type": "application/json" };
  sending = sending.then(() =>
    ask(
      "POST",
      "/process.Process/SendInput",
      { process: { pid }, input: { pty: toBase64(input) } },
      headers,
    ).catch((e) => ($("trouble").textContent = e.message)),
  );
}

$("screen").addEventListener("keydown", (e) => {
  if (e.metaKey) return;
  let input = keys[e.key];
  if (e.ctrlKey && /^[a-z]$/.test(e.key)) input = String.fromCharCode(e.key.charCodeAt(0) - 96);
  else if (!input && e.key.length === 1 && !e.ctrlKey) input = e.key;
  if (!input) return;
  e.preventDefault();
  type(input);
});
$("screen").addEventListener("paste", (e) => {
  e.preventDefault();
  type(e.clipboardData.getData("text"));
});

const connect = (name, message) =>
  ask("POST", `/filesystem.Filesystem/${name}`, message, {
    ...envdHeaders(),
    "Content-Type": "application/json",
  });

const fileAddress = (path) => `/files?path=${encodeURIComponent(path)}`;

async function fetchFile(path) {
  const r = await fetch(fileAddress(path), { headers: envdHeaders() });
  if (!r.ok) throw new Error(`${path} cannot be read`);
  return r.blob();
}

// A look at a file shows its beginning as text.
const MOST_SHOWN = 100_000;

async function preview(f) {
  const blob = await fetchFile(f.path);
  const text = await blob.slice(0, MOST_SHOWN).text();
  $("preview").textContent = text.includes("\0") ? "This is not a text file." : text;
  $("preview").hidden = false;
}

async function download(f) {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(await fetchFile(f.path));
  link.download = f.name;
  link.click();
  URL.revokeObjectURL(link.href);
}

async function upload(files) {
  for (const file of files) {
    const form = new FormData();
    form.append("file", file, file.name);
    const path = `${$("folder").value.replace(/\/$/, "")}/${file.name}`;
    const r = await fetch(fileAddress(path), {
      method: "POST",
      headers: envdHeaders(),
      body: form,
    });
    if (!r.ok) throw new Error(`${file.name} was not added`);
  }
  await listFiles();
}

async function listFiles() {
  const { entries } = await connect("ListDir", { path: $("folder").value });
  $("preview").hidden = true;
  $("files").replaceChildren(
    ...entries.map((f) => {
      const item = make("li", "");
      const folder = f.type === "FILE_TYPE_DIRECTORY";
      const act = (text, run) => make("button", text, () => doing(run));
      item.append(
        act(f.name + (folder ? "/" : ""), () => {
          if (!folder) return preview(f);
          $("folder").value = f.path;
          return listFiles();
        }),
        ` ${f.size} bytes `,
        ...(folder ? [] : [act("Download", () => download(f))]),
        act("Rename", async () => {
          const to = prompt("New path", f.path);
          if (!to || to === f.path) return;
          await connect("Move", { source: f.path, destination: to });
          await listFiles();
        }),
        act("Delete", async () => {
          if (!confirm(`Delete ${f.path}?`)) return;
          await connect("Remove", { path: f.path });
          await listFiles();
        }),
      );
      return item;
    }),
  );
}

async function templates() {
  const all = await ask("GET", "/templates");
  const snapshots = await ask("GET", "/snapshots");
  const names = [
    ...new Set([...all.map((t) => t.templateID), ...snapshots.map((s) => s.snapshotID)]),
  ];
  $("template").replaceChildren(...names.map((n) => make("option", n)));
}

async function begin() {
  await doing(templates);
}

$("key-form").addEventListener("submit", (e) => {
  e.preventDefault();
  key = $("key").value.trim();
  sessionStorage.setItem("key", key);
  $("key").value = "";
  begin();
});
$("new-form").addEventListener("submit", (e) => {
  e.preventDefault();
  doing(() =>
    ask("POST", "/sandboxes", {
      templateID: $("template").value,
      timeout: Number($("minutes").value) * 60,
    }),
  );
});
$("files-form").addEventListener("submit", (e) => {
  e.preventDefault();
  doing(listFiles);
});
$("open").addEventListener("click", () => doing(openTerminal));
$("upload").addEventListener("change", (e) =>
  doing(async () => {
    await upload([...e.target.files]);
    e.target.value = "";
  }),
);
$("filter-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const query = new URLSearchParams();
  if ($("state").value) query.set("state", $("state").value);
  if ($("metadata").value) query.set("metadata", $("metadata").value);
  filter = `?${query}`;
  doing(async () => {});
});
$("timeout-form").addEventListener("submit", (e) => {
  e.preventDefault();
  doing(() =>
    ask("POST", `/sandboxes/${chosen.sandboxID}/timeout`, {
      timeout: Number($("timeout").value) * 60,
    }),
  );
});
$("admin-form").addEventListener("submit", (e) => {
  e.preventDefault();
  admin = $("admin-key").value.trim();
  sessionStorage.setItem("admin", admin);
  $("admin-key").value = "";
  doing(async () => {});
});
$("drain").addEventListener("click", () =>
  doing(() => asOperator("POST", "/nodes/local", { status: $("drain").dataset.to })),
);

if (key) begin();
setInterval(() => {
  if (!$("app").hidden && !document.hidden)
    refresh().catch((e) => ($("trouble").textContent = e.message));
}, 3000);
