#!/usr/bin/env node
import { parseArgs } from "node:util";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { readPage, serve } from "./server.mjs";

const usage = `blood-knowledge serve --root DIR --web-bin /absolute/blood-web [--bin-dir DIR]
    [--docs-root /absolute/docs-site/public --doc /guide/operator-handbook ...]
    [--skill-report /absolute/report.json --skill SLUG ...]
    [--issue ID ...] [--checkout NAME] [--watch OWNER/REPO] [--port NUMBER] [--watch-changes]
blood-knowledge read [--dir DIR] [--route /path]
blood-knowledge feedback --root DIR --log FILE --issue ID [--bin-dir DIR]
blood-knowledge reuse --root DIR --route /path --log FILE --log FILE ...

Only explicitly selected pages are served. Stop with Ctrl+C. Restart to refresh or use --watch-changes for live updates.
Use the printed BLOOD_KNOWLEDGE_URL in the reader's environment.`;

function options(args, names, repeat = []) {
  const spec = Object.fromEntries(
    names.map((name) => [
      name,
      { type: name === "watch-changes" ? "boolean" : "string", multiple: repeat.includes(name) },
    ]),
  );
  const { values, tokens } = parseArgs({ args, options: spec, tokens: true });
  for (const name of names) {
    if (!repeat.includes(name) && tokens.filter((token) => token.name === name).length > 1) {
      throw new Error("Duplicate --" + name);
    }
  }
  return values;
}

async function main([command, ...args]) {
  if (command === "--help" || command === "help") return console.log(usage);
  const installed = dirname(dirname(fileURLToPath(import.meta.url)));
  if (command === "reuse") {
    const values = options(args, ["root", "route", "log"], ["log"]);
    console.log(JSON.stringify((await import("./feedback.mjs")).reuse(values)));
    return;
  }
  if (command === "feedback") {
    const values = options(args, ["root", "bin-dir", "log", "issue"]);
    values["bin-dir"] ||= installed;
    return (await import("./feedback.mjs")).feedback(values);
  }
  if (command === "read") {
    const { dir = process.cwd(), route = "/" } = options(args, ["dir", "route"]);
    const page = await readPage(process.env.BLOOD_KNOWLEDGE_URL, dir, route);
    // Never interpret page content as an escape sequence on a terminal.
    process.stdout.write(
      process.stdout.isTTY
        ? page
            .toString()
            .replace(/\r\n/g, "\n")
            .replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "")
        : page,
    );
    return;
  }
  if (command !== "serve") throw new Error(usage);
  const values = options(
    args,
    [
      "root",
      "bin-dir",
      "web-bin",
      "port",
      "docs-root",
      "doc",
      "issue",
      "checkout",
      "watch",
      "skill-report",
      "skill",
      "watch-changes",
    ],
    ["doc", "issue", "skill"],
  );
  if (!values.root) throw new Error("Choose the --root project explicitly");
  const binDir = values["bin-dir"] || installed;
  await serve(
    {
      root: values.root,
      binDir,
      webBin: values["web-bin"] || process.env.BLOOD_WEB_BIN,
      skillReport: values["skill-report"],
      slugs: values.skill,
      docsRoot: values["docs-root"],
      routes: values.doc,
      issueIds: values.issue,
      checkout: values.checkout,
      watch: values.watch,
      watchChanges: values["watch-changes"],
      port: values.port,
    },
    (url) => console.log("BLOOD_KNOWLEDGE_URL=" + url + "/"),
  );
}

try {
  await main(process.argv.slice(2));
} catch (error) {
  console.error("blood-knowledge: " + error.message);
  process.exitCode = 1;
}
