#!/usr/bin/env node
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const skill = join(root, "skills/install-anti-rust-slop");
const markdown = readFileSync(join(skill, "SKILL.md"), "utf8");
const metadata = readFileSync(join(skill, "agents/openai.yaml"), "utf8");
const errors = [];

const frontmatter = markdown.match(/^---\n([\s\S]*?)\n---\n/);
if (!frontmatter) {
  errors.push("SKILL.md must begin with YAML frontmatter");
} else {
  const keys = [...frontmatter[1].matchAll(/^([a-z_]+):/gm)].map((match) => match[1]);
  if (keys.join(",") !== "name,description") {
    errors.push("SKILL.md frontmatter must contain only name and description");
  }
  if (!frontmatter[1].includes("name: install-anti-rust-slop")) {
    errors.push("skill name must match its directory");
  }
}
if (/\[TODO|TODO:/.test(markdown)) {
  errors.push("SKILL.md contains unresolved TODO markers");
}
if (!metadata.includes('display_name: "Anti Rust Slop"')) {
  errors.push("agents/openai.yaml display name is missing or stale");
}
if (!metadata.includes("$install-anti-rust-slop")) {
  errors.push("agents/openai.yaml default prompt must mention the skill explicitly");
}

if (errors.length > 0) {
  for (const error of errors) console.error(`- ${error}`);
  process.exit(1);
}
console.log("Standalone skill metadata is valid.");

