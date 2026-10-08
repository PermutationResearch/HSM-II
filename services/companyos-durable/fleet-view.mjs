import { randomUUID } from "node:crypto";
import { emitKeypressEvents } from "node:readline";

// Transcript/model text is untrusted terminal content. Strip control sequences
// before putting it in a screen with keyboard commands.
export function terminalText(value) {
  return String(value ?? "").replace(/\x1b\][^\x07]*(?:\x07|\x1b\\)/g, "")
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "");
}

export function createFleetController(runtime) {
  const state = { rows: [], selected: 0, viewing: false, composing: false, message: "", confirmation: false, notice: "", transcript: [], scrollOffset: 0 };
  async function refresh() {
    const selectedId = state.rows[state.selected]?.id;
    state.rows = await runtime.fleet();
    const index = state.rows.findIndex(row => row.id === selectedId);
    state.selected = index < 0 ? Math.min(state.selected, Math.max(0, state.rows.length - 1)) : index;
    if (state.viewing && state.rows[state.selected]) {
      const previousLines = state.transcript.reduce((total, entry) => total + String(entry.text).split("\n").length, 0);
      state.transcript = await runtime.agentTranscript(state.rows[state.selected].id);
      const currentLines = state.transcript.reduce((total, entry) => total + String(entry.text).split("\n").length, 0);
      if (state.scrollOffset > 0) state.scrollOffset += Math.max(0, currentLines - previousLines);
    }
  }
  async function key(text, key = {}) {
    if (key.ctrl && key.name === "c") return "exit";
    if (key.name === "escape") {
      if (state.composing) { state.composing = false; state.message = ""; }
      else if (state.viewing) { state.viewing = false; state.confirmation = false; }
      else return "exit";
      return;
    }
    if (state.composing) {
      if (key.name === "return") {
        const message = state.message.trim();
        if (message) {
          await runtime.controlAgent({ id: state.rows[state.selected].id, action: "steer", message,
            requestId: `fleet:${randomUUID()}` });
          state.notice = "Message sent";
        }
        state.composing = false; state.message = "";
      } else if (key.name === "backspace") state.message = [...state.message].slice(0, -1).join("");
      else if (!key.ctrl && !key.meta && text) state.message += terminalText(text);
      return;
    }
    if (state.viewing && ["up", "down", "pageup", "pagedown"].includes(key.name)) {
      const delta = key.name === "up" ? 1 : key.name === "down" ? -1 : key.name === "pageup" ? 10 : -10;
      state.scrollOffset = Math.max(0, state.scrollOffset + delta);
    } else if (key.name === "up" || key.name === "down") {
      state.selected = Math.max(0, Math.min(state.rows.length - 1, state.selected + (key.name === "up" ? -1 : 1)));
      state.confirmation = false;
    } else if (key.name === "return") {
      if (state.viewing) {
        if (state.rows[state.selected]?.status === "running" && !state.rows[state.selected]?.main) state.composing = true;
      } else state.viewing = true;
    } else if (text === "x" && state.viewing && !state.rows[state.selected]?.main) {
      if (state.confirmation) {
        await runtime.controlAgent({ id: state.rows[state.selected].id, action: "stop" });
        state.notice = "Agent stopped"; state.confirmation = false;
      } else { state.confirmation = true; state.notice = "Press x again to stop this agent"; }
    } else state.confirmation = false;
    await refresh();
  }
  function render({ columns = 80, rows = 24 } = {}) {
    const width = Math.max(20, columns - 2);
    const selected = state.rows[state.selected];
    const lines = [state.viewing ? "FleetView · ↑/↓ scroll · Enter steer · x stop · Esc back" : "FleetView · ↑/↓ select · Enter open · Esc back", ""];
    if (state.viewing) {
      lines.push(`${terminalText(selected?.name)} · ${terminalText(selected?.status)}`, "");
      const transcript = state.transcript.flatMap(entry => [
        `${terminalText(entry.role)}: ${terminalText(entry.text)}`,
      ]).flatMap(line => line.split("\n"));
      const height = Math.max(1, rows - 9);
      state.scrollOffset = Math.min(state.scrollOffset, Math.max(0, transcript.length - height));
      const end = transcript.length - state.scrollOffset;
      lines.push(...transcript.slice(Math.max(0, end - height), end));
    } else {
      for (let i = 0; i < state.rows.length; i++) {
        const row = state.rows[i];
        lines.push(`${i === state.selected ? "●" : "○"} ${"  ".repeat(row.depth ?? 0)}${terminalText(row.name)} · ${terminalText(row.status)}${row.activity ? ` · ${terminalText(row.activity)}` : ""}${row.tokens === undefined ? "" : ` · ${row.tokens} tokens`}`);
      }
    }
    lines.push("", state.composing ? `Send: ${terminalText(state.message)}` : state.notice);
    return lines.slice(0, rows).map(line => [...line].slice(0, width).join("")).join("\n");
  }
  return { state, refresh, key, render };
}

export async function openFleetView(runtime, { input = process.stdin, output = process.stdout, interval = 250 } = {}) {
  if (!input.isTTY || typeof input.setRawMode !== "function" || !output.isTTY) throw new Error("FleetView requires an interactive terminal.");
  const controller = createFleetController(runtime);
  const wasRaw = input.isRaw;
  let timer;
  let refreshing = false;
  let tail = Promise.resolve();
  let finish;
  let ended = false;
  const done = new Promise(resolve => { finish = resolve; });
  const paint = () => output.write(`\x1b[H\x1b[2J${controller.render(output)}`);
  const queue = operation => {
    if (ended) return;
    tail = tail.then(async () => {
      if (ended) return;
      try { if (await operation() === "exit") { ended = true; finish(); } else paint(); }
      catch (error) { controller.state.notice = terminalText(error.message); paint(); }
    });
  };
  const onKey = (text, key) => queue(() => controller.key(text, key));
  const onEnd = () => { ended = true; finish(); };
  try {
    emitKeypressEvents(input);
    input.setRawMode(true);
    input.resume();
    output.write("\x1b[?1049h\x1b[?25l");
    await controller.refresh(); paint();
    input.on("keypress", onKey); input.once("end", onEnd); input.once("error", onEnd);
    timer = setInterval(() => {
      if (refreshing || ended) return;
      refreshing = true;
      queue(async () => { try { await controller.refresh(); } finally { refreshing = false; } });
    }, interval);
    await done;
  } finally {
    ended = true; clearInterval(timer);
    input.off("keypress", onKey); input.off("end", onEnd); input.off("error", onEnd);
    await tail;
    input.setRawMode(Boolean(wasRaw));
    output.write("\x1b[?25h\x1b[?1049l");
  }
}

export function installFleetShortcut(runtime, readline, { input = process.stdin,
  output = process.stdout, isReady = () => true, open = openFleetView } = {}) {
  let active;
  function show() {
    if (active) return active;
    readline.pause();
    active = (async () => {
      try { await open(runtime, { input, output }); }
      finally { readline.resume(); active = undefined; }
    })();
    return active;
  }
  const onKey = (_text, key = {}) => {
    if (!active && isReady() && !readline.line && !key.ctrl && !key.meta && ["down", "left"].includes(key.name)) {
      show().then(() => readline.prompt(true), error => output.write(`\nFleetView: ${terminalText(error.message)}\n`));
    }
  };
  input.on("keypress", onKey);
  return { show, async close() { input.off("keypress", onKey); await active; } };
}
