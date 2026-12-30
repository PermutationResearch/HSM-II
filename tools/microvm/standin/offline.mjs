// A second build of the same base takes its packages from the steps that were
// kept, and needs no network: `MV_BUILD_SECONDS=600 standin/try.sh offline.mjs`.
// The first build installs the packages for real, on the test machine itself.
import assert from "node:assert/strict";
import { execSync } from "node:child_process";
import { api, done, pause, step, user } from "./steps.mjs";

// A base as one that was pulled before, so that no registry is needed: pulling
// makes a disk, which this program does with a Mac's tool.
const image = "pulled";
const dir = `${process.env.MICROVM_HOME}/images/${image}`;
execSync(`sudo mkdir -p ${dir} && sudo cp ${process.env.MICROVM_HOME}/images/base/disk ${dir}/`);
execSync(`sudo tee ${dir}/about.json >/dev/null`, {
  input: JSON.stringify({ of: image, key: "p", env: [] }),
});
const built = async (name, steps) => {
  const { json } = await api("POST", "/v3/templates", user, { name });
  const at = `/templates/${name}/builds/${json.buildID}`;
  const r = await api("POST", `/v2${at}`, user, { fromImage: image, steps });
  assert.equal(r.status, 202, r.text);
  for (;;) {
    const { json } = await api("GET", `${at}/status`);
    if (json.status === "ready" || json.status === "error") {
      const lines = (await api("GET", `${at}/logs`)).json.logs.map((l) => l.message);
      return { status: json.status, lines };
    }
    await pause(500);
  }
};
const run = (command) => [{ type: "RUN", args: [command] }];
const reach = "curl -fsS -m 10 -o /dev/null https://deb.debian.org/";

await step(
  "a first build fetches its packages",
  async () => {
    const first = await built("first", run("true"));
    assert.equal(first.status, "ready", first.lines.slice(-15).join("\n"));
  },
  600_000,
);

// Nothing new may leave this machine. What was open before stays, or the machine
// would be lost to the one who runs the test.
const cut = (how) => {
  for (const tool of ["iptables", "ip6tables"])
    execSync(`sudo ${tool} ${how} OUTPUT ! -o lo -m conntrack --ctstate NEW -j REJECT`);
};
cut("-I");
try {
  await step(
    "a second build of the same base needs no network",
    async () => {
      assert.throws(() => execSync(reach, { stdio: "ignore" }));
      const second = await built("second", run("echo built without a network"));
      const log = second.lines.join("\n");
      assert.equal(second.status, "ready", log.slice(-900));
      assert.match(log, /RUN --user=root .*apt_install.* \(kept\)/);
      assert.match(log, /built without a network/);
      // A step that wants the network does not get it, as the test means.
      assert.equal((await built("third", run(reach))).status, "error");
    },
    120_000,
  );
} finally {
  cut("-D");
}
done();
