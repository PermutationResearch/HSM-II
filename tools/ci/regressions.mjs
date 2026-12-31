// Track only the historical floor. Node still runs and grades every other test.
import { readFileSync } from "node:fs";
import { relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const tools = fileURLToPath(new URL("../", import.meta.url));
export const cases = JSON.parse(readFileSync(new URL("./regressions.json", import.meta.url)));
export const suiteName = (file) => relative(tools, resolve(file)).replaceAll("\\", "/");

export function coverage(files, required = cases) {
  const pending = new Map();
  for (const file of files) {
    for (const title of required[file] ?? []) pending.set(file + "\n" + title, "missing");
  }
  return {
    record(file, title, status) {
      const id = file + "\n" + title;
      if (pending.has(id)) {
        const previous = pending.get(id);
        pending.set(id, previous === "missing" ? status : "duplicate");
      }
    },
    check() {
      const problems = [];
      for (const [id, status] of pending) {
        if (status !== "passed") problems.push(`${status}: ${id.replace("\n", " — ")}`);
      }
      if (problems.length)
        throw new Error("Regression coverage incomplete\n" + problems.join("\n"));
      return pending.size;
    },
  };
}
