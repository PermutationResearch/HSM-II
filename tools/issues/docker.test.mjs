// Builds and starts the two containers of docker/. It needs Docker and Blood, so
// it runs only with ISSUES_DOCKER=1. Nothing is pushed, and nothing reaches GitHub.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, rmSync, writeFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

const DIR = fileURLToPath(new URL("./docker/", import.meta.url));
const skip = process.env.ISSUES_DOCKER === "1" ? false : "set ISSUES_DOCKER=1";

test("two containers: the login stays in one, and the model's side still works", { skip }, (t) => {
  const settings = `${DIR}config.json`;
  const override = `${DIR}test-override.yml`;
  assert.ok(!existsSync(settings), "docker/config.json is yours; move it away to test");
  writeFileSync(settings, JSON.stringify({ repos: [{ name: "o/r", dir: "/repos/r" }] }), {
    mode: 0o644,
  });
  // A folder in place of GitHub.
  writeFileSync(
    override,
    "services:\n  proxy:\n    environment:\n      ISSUES_PROXY_FORGE: /repos/forge\n",
  );
  const env = {
    ...process.env,
    GH_TOKEN: "not-a-real-token",
    ISSUES_PROXY_KEY: randomBytes(16).toString("hex"),
  };
  const run = (program, args) =>
    spawnSync(program, args, { cwd: DIR, env, encoding: "utf8", timeout: 600_000 });
  const compose = (...a) =>
    run("docker", ["compose", "-p", "issues-test", "-f", "compose.yml", "-f", override, ...a]);
  const ok = (r) => {
    assert.equal(r.status, 0, r.stdout + r.stderr);
    return r.stdout;
  };
  const inside = (service, script) => compose("exec", "-T", service, "sh", "-c", script);
  t.after(() => {
    compose("down", "-v");
    rmSync(settings, { force: true });
    rmSync(override, { force: true });
  });

  ok(run("sh", ["build.sh"]));
  ok(compose("up", "-d", "--build", "--wait", "--wait-timeout", "120"));
  assert.equal(ok(inside("issues", 'echo "${GH_TOKEN-none}"')).trim(), "none");
  assert.equal(ok(inside("proxy", 'echo "${GH_TOKEN-none}"')).trim(), "not-a-real-token");
  assert.equal(ok(inside("issues", "id -u")).trim(), "10001");
  ok(
    inside(
      "proxy",
      `set -e; export HOME=/tmp; git config --global user.name T; git config --global user.email t@example.com
       git init -q --bare -b main /repos/forge/o/r.git; git clone -q /repos/forge/o/r.git /repos/r
       cd /repos/r; git commit -q --allow-empty -m one; git push -q origin main`,
    ),
  );
  const asked = ok(
    inside(
      "issues",
      "cd /repos/r && issues forward /usr/bin/git git ls-remote origin refs/heads/main",
    ),
  );
  assert.match(asked, /[0-9a-f]{40}\s+refs\/heads\/main/);
  ok(inside("issues", "cd /repos/r && issues forward /usr/bin/git git fetch -q origin main"));
  const refused = inside(
    "issues",
    "cd /repos/r && issues forward /usr/bin/gh gh repo delete o/r --yes",
  );
  assert.notEqual(refused.status, 0);
  assert.match(refused.stderr, /issues proxy: refused/);
  // The other side cannot write the proxy's own copy of the repository.
  assert.notEqual(inside("issues", "touch /mirrors/x").status, 0);
  // bubblewrap confines the model's commands inside the container.
  const shell = ok(
    inside(
      "issues",
      `mkdir -p /tmp/w && code-agent shell /tmp/w --run='echo confined; echo "key=\${ISSUES_PROXY_KEY-none}"; touch /repos/r/x || echo read-only'`,
    ),
  );
  assert.match(shell, /confined[^]*key=none[^]*read-only/);
});
