// Local installation only. No package manager, plugin runtime or download.
import { execFileSync } from "node:child_process";
import {
  accessSync,
  chmodSync,
  constants,
  copyFileSync,
  existsSync,
  mkdirSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL(".", import.meta.url));
const home = homedir();
const config =
  process.env.AGENT_CONFIG || join(process.env.XDG_CONFIG_HOME || join(home, ".config"), "agent");
const pack = join(config, "packs", "blood-tla");
const data = join(home, ".local", "share", "blood-tla");
const bin = join(home, ".local", "bin", "blood-tla");
const source = resolve(process.env.BLOOD_TLA_BIN || join(root, "blood-tla"));
const jar = join(data, "tla2tools.jar");
const engine = resolve(process.env.TLA2TOOLS_JAR || jar);
const java =
  process.env.BLOOD_TLA_JAVA || execFileSync("which", ["java"], { encoding: "utf8" }).trim();
if (!java.startsWith("/")) throw Error("BLOOD_TLA_JAVA must be an absolute path");
for (const path of [bin, pack, pack + ".off", data]) {
  if (existsSync(path)) throw Error("Existing installation or name conflict at " + path);
}
accessSync(source, constants.X_OK);
accessSync(engine, constants.R_OK);
accessSync(java, constants.X_OK);
const example = join(root, "examples", "Claim.tla");
const check = execFileSync(source, ["check", example, "--json"], {
  env: { ...process.env, TLA2TOOLS_JAR: engine, BLOOD_TLA_JAVA: java },
  encoding: "utf8",
});
if (JSON.parse(check).status !== "checked") throw Error("Engine check failed");

const skill = join(pack, "skills", "blood-tla", "SKILL.md");
for (const folder of [dirname(bin), dirname(skill), join(data, "examples")]) {
  mkdirSync(folder, { recursive: true, mode: 0o700 });
}
function copy(from, to) {
  copyFileSync(from, to, constants.COPYFILE_EXCL);
}
copy(engine, jar);
copy(source, bin);
chmodSync(bin, 0o755);
copy(join(root, "skills", "blood-tla", "SKILL.md"), skill);
for (const file of ["Claim.tla", "Claim.cfg", "Broken.cfg"]) {
  copy(join(root, "examples", file), join(data, "examples", file));
}
const catalog = JSON.parse(execFileSync(source, ["catalog"], { encoding: "utf8" }));
const quote = (word) => "'" + word.replaceAll("'", "'\\''") + "'";
const env = "TLA2TOOLS_JAR=" + quote(jar) + " BLOOD_TLA_JAVA=" + quote(java);
const tools = {};
for (const { name, description, inputSchema } of catalog.tools) {
  tools["tla__" + name] = {
    about: description,
    input: inputSchema,
    run: env + " " + quote(bin) + " tool " + quote(name),
  };
}
writeFileSync(join(pack, "pack.json"), JSON.stringify({ tools }, null, 2) + "\n", {
  flag: "wx",
  mode: 0o600,
});
console.log("Installed " + bin + " and " + pack);
