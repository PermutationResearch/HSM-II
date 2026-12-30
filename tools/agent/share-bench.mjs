// A relay of one's own and the page at a shared link, for the tests of sharing.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { webcrypto } from "node:crypto";
import { BIN } from "./chat-bench.mjs";

/** `agent relay` on a port of its own. */
export async function relay(t, env) {
  const port = 20000 + (process.pid % 20000);
  const child = spawn(BIN, ["relay", "--bind", `127.0.0.1:${port}`], { env, stdio: "ignore" });
  t.after(() => child.kill());
  const url = `http://127.0.0.1:${port}`;
  for (let k = 0; k < 200; k++) {
    if (
      await fetch(`${url}/healthz`).then(
        (r) => r.ok,
        () => false,
      )
    )
      return url;
    await new Promise((r) => setTimeout(r, 25));
  }
  assert.fail("no relay");
}

/** What the page at a link shows: the same steps its script takes. */
export async function opened(link) {
  const [address, key] = link.split("#");
  const page = await (await fetch(address)).text();
  const shown = [];
  const out = {
    set textContent(x) {
      shown.push(x);
    },
  };
  const script = page.slice(page.indexOf("<script>") + 8, page.indexOf("</script>"));
  const at = new URL(address);
  await new Function("document", "location", "fetch", "crypto", "atob", `return ${script}`)(
    { getElementById: () => out },
    { pathname: at.pathname, hash: `#${key}` },
    (path) => fetch(new URL(path, at)),
    webcrypto,
    atob,
  );
  return shown.at(-1);
}
