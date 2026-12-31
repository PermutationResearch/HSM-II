// Parse without evaluating any test helpers, native launchers or provider code.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { SourceTextModule } from "node:vm";
import { tools } from "./regressions.mjs";

for (const dir of process.argv.slice(2)) {
  for (const file of readdirSync(join(tools, dir)).filter((name) => name.endsWith(".mjs"))) {
    const url = pathToFileURL(join(tools, dir, file));
    const mod = new SourceTextModule(readFileSync(url, "utf8"), { identifier: url.href });
    for (const request of mod.moduleRequests) {
      if (!request.specifier.startsWith(".")) continue;
      if (!statSync(new URL(request.specifier, url), { throwIfNoEntry: false })?.isFile()) {
        throw new Error(`${dir}/${file} imports missing ${request.specifier}`);
      }
    }
  }
}
