// Prints the srt settings for scripts/srt-run.sh as JSON.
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
      join(root, ".env"),
      join(root, ".env.local"),
    ],
    allowRead: [],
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
    denyWrite: [
      join(root, ".env"),
      join(root, ".env.local"),
      join(root, ".githooks"),
      join(root, "tools/srt"),
    ],
  },
  credentials: {
    envVars: Object.keys(process.env)
      .filter((name) => secretName.test(name))
      .map((name) => ({ name, mode: "deny" })),
  },
};

process.stdout.write(JSON.stringify(policy));
