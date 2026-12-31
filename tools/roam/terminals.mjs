import { readFile } from "node:fs/promises";
import { once } from "node:events";
import { Machines } from "@earendil-works/pi-roam/v1/environments";
import { WebSocket } from "ws";
import { Ghostty, Terminals, VtTerminal } from "./build/terminal-contract.mjs";

const wasm =
  typeof BLOOD_ROAM_BUNDLED !== "undefined"
    ? new URL("./ghostty-vt.wasm", import.meta.url)
    : new URL(
        "../../../../plugins/terminals/vendor/ghostty/ghostty-vt.wasm",
        import.meta.resolve("@earendil-works/pi-roam/v1"),
      );

// Interpret remote escape sequences inside the VT. Only text enters the
// local surface. The signed attach address is single-use and stays here.
async function attach(url, changed, ended) {
  const ghostty = await Ghostty.load(await readFile(wasm));
  const socket = new WebSocket(url, { handshakeTimeout: 10000 });
  let vt, timer;
  socket.on("error", () => socket.terminate());
  socket.on("close", () => {
    clearTimeout(timer);
    vt?.free();
    vt = undefined;
    ended();
  });
  socket.on("message", (data, binary) => {
    try {
      if (binary) {
        vt.write(data);
        socket.send(JSON.stringify({ type: "ack", bytes: data.length }));
      } else {
        const { type, cols, rows } = JSON.parse(data);
        if (type === "snapshot") {
          vt?.free();
          vt = new VtTerminal(ghostty, { cols, rows, scrollback: 100 });
        } else if (type === "size") vt.resize(cols, rows);
        else return;
      }
      timer ??= setTimeout(() => {
        timer = undefined;
        changed();
      }, 35);
    } catch {
      socket.terminate();
    }
  });
  await once(socket, "open");
  return {
    lines: () => (vt ? vt.text().trimEnd().slice(-16000).split(/\r?\n/) : ["Attaching…"]),
    send: (bytes) => socket.send(Buffer.from(bytes)),
    close: () => socket.terminate(),
  };
}

export async function openTerminals(ctx, target, render) {
  const { session } = target;
  const ref = await ctx.get(Terminals, { session });
  const machines = await (await ctx.get(Machines, { workspace: session })).machines.watch(ctx);
  const terms = await ref.terminals.watch(ctx);
  let active,
    revision = 0,
    unavailable = false;
  const access = (machine) =>
    machines.value.rows.find((m) => m.machine === machine)?.access ?? "none";
  function detach() {
    active?.socket.close();
    active = undefined;
  }
  for (const watch of [machines, terms]) {
    watch.start(async (change) => {
      revision++;
      if (change.kind !== "value" || change.retired) unavailable = true;
      if (
        active &&
        (unavailable ||
          access(active.machine) === "none" ||
          !terms.value.rows.some((row) => row.terminal === active.terminal))
      )
        detach();
      render();
    });
  }
  function frame() {
    if (active)
      return {
        mode: "shell",
        channel: active.terminal,
        send: access(active.machine) === "use",
        lines: active.socket.lines(),
      };
    const lines = unavailable
      ? ["Terminal access ended"]
      : [
          ...machines.value.rows.map(
            (m, i) => "Machine " + (i + 1) + "  " + m.name + " · " + m.status + " · " + m.access,
          ),
          ...terms.value.rows.map(
            (t) =>
              t.number +
              "  " +
              (t.name || "Shell") +
              " · " +
              t.run.kind +
              " · " +
              access(t.location.machine),
          ),
          "Enter a terminal number to attach",
          "Use access · new MACHINE_NUMBER or close TERMINAL_NUMBER",
        ];
    return { mode: "list", send: false, channel: "list-" + revision, lines };
  }
  async function act({ op, text, channel }) {
    if (unavailable || channel !== frame().channel) throw Error("Selection changed");
    if (active) {
      if (access(active.machine) !== "use") throw Error("Read only");
      if (op === "interrupt") active.socket.send("\x03");
      else if (op === "type" && !/[\x00-\x1f\x7f]/.test(text)) active.socket.send(text + "\r");
      else throw Error("Expected one line");
      return;
    }
    const match = /^(?:(new|close) )?([1-9]\d*)$/.exec(text.trim());
    if (op !== "select" || !match) throw Error("Invalid selection");
    const [, command, number] = match;
    const row = terms.value.rows.find((t) => t.number === Number(number));
    if (command === "new") {
      const machine = machines.value.rows[Number(number) - 1];
      if (machine?.access !== "use" || machine.status !== "ready") throw Error("Cannot open");
      await ref.open({ at: { machine: machine.machine }, size: { cols: 80, rows: 24 } }, ctx);
      return;
    }
    if (!row || access(row.location.machine) === "none") throw Error("Denied");
    const {
      terminal,
      location: { machine },
    } = row;
    if (command === "close") {
      if (access(machine) !== "use" || (await ref.close({ terminal }, ctx)).kind !== "closed")
        throw Error("Busy");
      return;
    }
    const address = new URL((await ref.attach({ terminal }, ctx)).url, target.url);
    if (address.origin !== target.url.origin) throw Error("Invalid address");
    const socket = await attach(address, render, () => {
      if (active?.socket === socket) {
        active = undefined;
        render();
      }
    });
    if (access(machine) === "none" || unavailable) return socket.close();
    active = { machine, terminal, socket };
  }
  return { act, frame, detach };
}
