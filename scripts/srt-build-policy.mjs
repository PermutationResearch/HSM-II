// Prints the srt settings for scripts/srt-run.sh as JSON.
import { spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(process.env.ROOT);
const cargoHome = process.env.CARGO_HOME || join(homedir(), ".cargo");
const list = (value) =>
  value
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

const registries = "index.crates.io,static.crates.io,registry.npmjs.org";
const secretName = /(^|_)(KEY|TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIALS?|DATABASE_URL)$/i;
// Every folder can hold its own: web/company-console/.env.local, for example.
// srt stops a listed file's folders from being moved out of the checkout, but it
// cannot do that for a pattern, so the files that exist now are listed as well.
const envNames = [".env", ".env.*", ".envrc"];
const skipped = ["(", "-name", "node_modules", "-o", "-name", "target", "-o", "-name", ".git", ")"];
const wanted = ["(", ...envNames.flatMap((name) => ["-o", "-name", name]).slice(1), ")"];
const found = spawnSync(
  "find",
  [root, ...skipped, "-prune", "-o", ...wanted, "!", "-name", ".env.example", "-print0"],
  { encoding: "utf8" },
);
// find also reports folders that vanish while it runs; only a missing result is fatal.
if (found.status === null) throw found.error ?? new Error("find did not finish");
const envFiles = [
  ...envNames.map((name) => join(root, "**", name)),
  ...found.stdout.split("\0").filter(Boolean),
];

const policy = {
  network: {
    allowedDomains: list(process.env.HSM_SRT_ALLOWED_DOMAINS ?? registries),
    deniedDomains: [],
  },
  filesystem: {
    denyRead: [
      "~/.ssh",
      "~/.aws",
      "~/.gnupg",
      "~/.netrc",
      "~/.npmrc",
      "~/.config/gcloud",
      "~/.config/gh",
      "~/.docker/config.json",
      "~/.codex/auth.json",
      "~/Library/Keychains",
      "~/Library/Application Support",
      join(cargoHome, "credentials.toml"),
      ...envFiles,
    ],
    allowRead: [join(root, "**/.env.example")],
    // Only Cargo's caches: ~/.cargo/bin and config.toml would outlive the build.
    allowWrite: [
      root,
      ...list(process.env.HSM_CARGO_TARGET_DIR ?? ""),
      ...list(process.env.HSM_SRT_EXTRA_ALLOW_WRITE ?? ""),
      join(cargoHome, "registry"),
      join(cargoHome, "git"),
      join(cargoHome, ".package-cache"),
      join(cargoHome, ".package-cache-mutate"),
      process.env.npm_config_cache,
    ],
    denyWrite: [...envFiles, join(root, ".githooks"), join(root, "tools/srt")],
  },
  credentials: {
    envVars: Object.keys(process.env)
      .filter((name) => secretName.test(name))
      .map((name) => ({ name, mode: "deny" })),
  },
};

process.stdout.write(JSON.stringify(policy));
