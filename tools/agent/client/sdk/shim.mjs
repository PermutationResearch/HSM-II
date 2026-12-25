// Loaded into the program by index.ts, with `-e`. It stands there for the
// extension factories that stay in the caller's process: what they register is
// registered here, each call goes back to them over a socket, and what they ask
// of `pi` or `ctx.ui` meanwhile is done here.
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createConnection } from "node:net";
import { createInterface } from "node:readline";

export default async function sdk(pi) {
  const socket = createConnection(process.env.AGENT_SDK_SOCKET);
  await once(socket, "connect");
  const send = (line) => socket.write(`${JSON.stringify(line)}\n`);
  const calls = new Map();
  let count = 0;
  let setup;
  const told = new Promise((done) => (setup = done));

  const call = (kind, name, args, ctx, update) => {
    const id = (count += 1);
    return new Promise((yes, no) => {
      calls.set(id, { yes, no, ctx, update });
      send({ id, kind, name, args, cwd: ctx?.cwd, hasUI: Boolean(ctx?.hasUI) });
    }).finally(() => calls.delete(id));
  };

  // What the caller asks for by name, of `pi`, `ctx` or `ctx.ui`.
  const done = async ({ ask, in: during, method, args }) => {
    try {
      const ctx = calls.get(during)?.ctx;
      const parts = method.split(".");
      const name = parts.pop();
      const target = parts[0] === "ui" ? ctx?.ui : parts[0] === "ctx" ? ctx : pi;
      if (typeof target?.[name] !== "function") throw new Error(`there is no ${method} here`);
      send({ ask, value: await target[name](...args) });
    } catch (error) {
      send({ ask, error: String(error?.message ?? error) });
    }
  };

  createInterface({ input: socket }).on("line", (line) => {
    const m = JSON.parse(line);
    if (m.setup) return setup(m.setup);
    if (m.ask) return void done(m);
    const waiting = calls.get(m.id);
    if (!waiting) return;
    if (m.update !== undefined) waiting.update?.(m.update);
    else if (m.error !== undefined) waiting.no(new Error(m.error));
    else waiting.yes(m.result);
  });

  // The schema builder of this host, so that `pi.zod` there is the one here.
  const host = readFileSync(process.argv[1], "utf8");
  const from = host.indexOf("// Schemas:");
  send({ hello: { schemas: host.slice(from, host.indexOf("// End of schemas.", from)) } });
  const { events, tools, commands } = await told;

  for (const name of events) pi.on(name, (event, ctx) => call("event", name, event, ctx));
  for (const tool of tools)
    pi.registerTool({
      ...tool,
      execute: (id, params, _signal, update, ctx) =>
        call("tool", tool.name, { id, params }, ctx, update),
    });
  for (const { name, description } of commands)
    pi.registerCommand(name, {
      description,
      handler: (args, ctx) => call("command", name, args, ctx),
    });
  socket.unref();
}
