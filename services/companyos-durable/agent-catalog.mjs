import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";

// Agent frontmatter deliberately accepts scalar values and string lists only.
function frontmatter(source, path) {
  const match = source.match(/^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)([\s\S]*)$/);
  if (!match) return { instructions: source };
  const result = { instructions: match[2] };
  let list;
  for (const line of match[1].split(/\r?\n/)) {
    if (!line.trim() || line.trim().startsWith("#")) continue;
    const item = line.match(/^\s+-\s+(.+)$/);
    if (item && list) { result[list].push(item[1].trim().replace(/^['"]|['"]$/g, "")); continue; }
    const field = line.match(/^([\w-]+):\s*(.*?)\s*$/);
    if (!field) throw new Error(`Unsupported agent frontmatter in ${path}: ${line}`);
    const [, key, raw] = field; list = undefined;
    if (!raw) { result[key] = []; list = key; }
    else if (raw.startsWith("[")) result[key] = raw.slice(1, -1).split(",").map(x => x.trim().replace(/^['"]|['"]$/g, "")).filter(Boolean);
    else result[key] = raw.replace(/^['"]|['"]$/g, "");
  }
  return result;
}
const strings = value => value === undefined ? undefined : Array.isArray(value) ? value : value.split(",").map(x => x.trim()).filter(Boolean);
export async function loadAgentCatalog({ cwd, globalDirs = [] } = {}) {
  const catalog = new Map();
  for (const directory of [...globalDirs, join(cwd, ".agents/agents"), join(cwd, ".pi/agents")]) {
    let files;
    try { files = await readdir(directory); } catch (error) { if (error.code === "ENOENT") continue; throw error; }
    for (const filename of files.sort().filter(file => file.endsWith(".md"))) {
      const data = frontmatter(await readFile(join(directory, filename), "utf8"), join(directory, filename));
      const name = data.name || filename.slice(0, -3);
      const model = data.model ? (() => { const slash = data.model.indexOf("/"); if (slash < 1) throw new Error(`Agent ${name} model requires provider/modelId`); return { provider: data.model.slice(0, slash), modelId: data.model.slice(slash + 1) }; })() : undefined;
      const maxDepth = data.maxDepth ?? data.max_depth;
      if (maxDepth !== undefined && (!/^\d+$/.test(maxDepth) || Number(maxDepth) > 16)) throw new Error(`Invalid maxDepth for ${name}`);
      catalog.set(name.toLowerCase(), { name, instructions: data.instructions, model, tools: strings(data.tools),
        disallowedTools: strings(data.disallowedTools ?? data.disallowed_tools), allowedSubagents: strings(data.allowed_subagents ?? data.allowedSubagents),
        ...(maxDepth !== undefined ? { maxDepth: Number(maxDepth) } : {}) });
    }
  }
  return catalog;
}
