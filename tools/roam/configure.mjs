import { mkdir, readFile, readdir, rename, stat, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline/promises";
import { parseArgs } from "node:util";
import { location } from "./profiles.mjs";

const engines = ["codex", "claude", "omp", "local"];
const folder = join(homedir(), ".config", "blood-roam", "agents");
const usage = `blood-agent roam [NAME] [--engine ENGINE] [--model ID] [--url BASE] [--save]
blood-agent roam [NAME] --edit
blood-agent roam --list

Choose codex, claude, omp or local. Use local for an OpenAI-compatible
provider. Set AGENT_API_KEY outside the profile if the provider needs a key.
--save configures the conversation without connecting. Use Ctrl-L in an
idle conversation to change models. Ctrl-Q closes the pane.

blood-agent roam writing --engine codex --model gpt-6.1-sol
blood-agent roam review --engine local --model my-model --url http://127.0.0.1:11434/v1`;

export function settings({ engine, model = "", url = "" }) {
  if (!engines.includes(engine)) throw Error("Choose codex, claude, omp or local.");
  if (
    typeof model !== "string" ||
    model.startsWith("-") ||
    model.length > 256 ||
    /[\x00-\x1f\x7f]/.test(model)
  )
    throw Error("Use the model ID from your provider.");
  if (engine !== "local") {
    if (url) throw Error("Only local accepts an endpoint URL.");
    return { engine, model };
  }
  if (!model.trim()) throw Error("Enter a model ID for the compatible endpoint.");
  const endpoint = new URL(url || "http://127.0.0.1:11434/v1");
  const loopback = ["127.0.0.1", "[::1]", "localhost"].includes(endpoint.hostname);
  if (
    endpoint.username ||
    endpoint.password ||
    endpoint.search ||
    endpoint.hash ||
    !(endpoint.protocol === "https:" || (loopback && endpoint.protocol === "http:"))
  )
    throw Error("Use an HTTPS base URL or local HTTP, without credentials, query or fragment.");
  return { engine, model, url: endpoint.href.replace(/\/$/, "") };
}

export function label(config) {
  return config.engine + " / " + (config.model || "provider default");
}

export function profilePath(id) {
  // The same identifier rules apply to paired devices and local conversations.
  location(id, homedir());
  return join(folder, id + ".json");
}

export async function saved(id) {
  const path = profilePath(id);
  const info = await stat(path);
  if (!info.isFile() || info.uid !== process.getuid() || info.mode & 0o077)
    throw Error("Model profile must be a private file (0600).");
  return settings(JSON.parse(await readFile(path, "utf8")));
}

async function choose(old) {
  if (!process.stdin.isTTY)
    throw Error("Choose an engine with --engine or open an interactive terminal.");
  const io = createInterface({ input: process.stdin, output: process.stdout });
  const ask = async (title, current) => {
    const value = (await io.question(title + (current ? " [" + current + "]" : "") + " > ")).trim();
    return value || current || "";
  };
  try {
    console.log("\n1  Codex     2  Claude     3  OMP     4  OpenAI-compatible or local");
    const choice = await ask("Engine number or name", old?.engine);
    const engine = engines[Number(choice) - 1] || choice.toLowerCase();
    if (!engines.includes(engine)) throw Error("Unknown engine. Use 1, 2, 3 or 4.");
    const previous = engine === old?.engine ? old : {};
    const value = await ask(
      engine === "local" ? "Model ID" : "Model ID or - for provider default",
      previous.model,
    );
    const url =
      engine === "local"
        ? await ask("API base URL", previous.url || "http://127.0.0.1:11434/v1")
        : "";
    return settings({ engine, model: value === "-" ? "" : value, url });
  } finally {
    io.close();
  }
}

async function configure([id, ...args]) {
  const { values } = parseArgs({
    args,
    options: {
      engine: { type: "string" },
      model: { type: "string" },
      url: { type: "string" },
      help: { type: "boolean", short: "h" },
      list: { type: "boolean" },
      edit: { type: "boolean" },
      save: { type: "boolean" },
    },
  });
  if (values.help) return console.log(usage);
  await mkdir(folder, { recursive: true, mode: 0o700 });
  if (values.list) {
    const names = (await readdir(folder)).filter((name) => name.endsWith(".json")).sort();
    if (!names.length) console.log("No conversations yet. Enter a name to start one.");
    for (const name of names) {
      const key = name.slice(0, -5);
      try {
        console.log("  " + key + "   " + label(await saved(key)));
      } catch {
        console.log("  Unreadable profile");
      }
    }
    return;
  }
  const path = profilePath(id);
  let old;
  try {
    old = await saved(id);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  const options = values.engine || values.model !== undefined || values.url !== undefined;
  if (old && !options && !values.edit) return;
  if (old && (options || values.edit))
    console.log(
      "Changing models shares recent conversation text with the selected provider on your next turn.",
    );
  const base = !values.engine || values.engine === old?.engine ? old : {};
  const config = options ? settings({ ...base, ...values }) : await choose(old);
  const tmp = path + "." + process.pid;
  await writeFile(tmp, JSON.stringify(config) + "\n", { flag: "wx", mode: 0o600 });
  await rename(tmp, path);
  console.log("Saved " + id + "   " + label(config));
}

if (import.meta.main) {
  try {
    await configure(process.argv.slice(2));
  } catch (error) {
    console.error(
      "Blood Roam: " +
        (error instanceof SyntaxError || error instanceof TypeError
          ? "Check your model options and URL. See blood-agent roam --help."
          : error.message),
    );
    process.exitCode = 2;
  }
}
