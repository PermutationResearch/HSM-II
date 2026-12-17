// Run from HSM-II after compiling the native service. Only the explicitly
// requested --public check contacts an external site, with no business data.
const { spawn } = require("node:child_process");
const { createServer } = require("node:http");
const path = require("node:path");
const assert = require("node:assert/strict");
const { once } = require("node:events");
const root = path.resolve(__dirname, "../../..");
const company = path.join(root, "external/company-os-t3/company");
const requests = [];

async function browse(origin, steps = [], url = origin) {
  const worker = spawn(path.join(company, "native/target/debug/company-local"), [], {
    env: {
      COMPANY_BROWSER_HELPER: path.join(__dirname, "worker.cjs"),
      COMPANY_BROWSER_NODE: process.execPath,
      COMPANY_BROWSER_CHROME:
        process.env.CHROME_BIN || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
      COMPANY_PLAYWRIGHT_MODULE:
        process.env.COMPANY_PLAYWRIGHT_MODULE || path.join(company, "node_modules/playwright-core"),
      COMPANY_BROWSER_TEST_ORIGIN: origin || "",
    },
  });
  const completion = once(worker, "close");
  worker.stdin.end(JSON.stringify({ op: "browse", url, steps }));
  let result = "";
  for await (const chunk of worker.stdout) result += chunk;
  assert.equal((await completion)[0], 0);
  return JSON.parse(result);
}
async function fixture() {
  const leaks = [];
  const external = createServer((req, res) => {
    leaks.push(req.url);
    res.end("denied");
  });
  external.listen(0, "127.0.0.1");
  await once(external, "listening");
  const other = "http://127.0.0.1:" + external.address().port;
  const site = createServer((req, res) => {
    requests.push(req.method + " " + req.url);
    if (req.url === "/records") return res.end("confirmed");
    if (req.url === "/go") {
      res.writeHead(302, { location: other + "/redirect" });
      return res.end();
    }
    res.setHeader("content-type", "text/html; charset=utf-8");
    res.end(`<!doctype html><title>Order status</title>
      <input id="search"><input type="password" id="credential">
      <select id="filter"><option value="a">All</option><option value="b">Booked</option></select>
      <button id="run">Check</button>
      <script>
        document.querySelector("#run").onclick=async()=>{
          const p=await Promise.allSettled([
            fetch("/records").then(r=>r.text()),fetch("/write",{method:"POST"}),
            fetch("${other}/direct"),fetch("/go")
          ]);
          const record=document.createElement("p");
          record.id="result";
          record.textContent=document.querySelector("#search").value+" "+document.querySelector("#filter").value+" "+p[0].value;
          document.body.appendChild(record);
          const second=document.createElement("p");
          second.textContent="delivery ready";
          document.body.appendChild(second);
        };
      </script>`);
  });
  site.listen(0, "127.0.0.1");
  await once(site, "listening");
  const origin = "http://127.0.0.1:" + site.address().port;
  try {
    const result = await browse(origin, [
      { action: "fill", selector: "#search", value: "order 17" },
      { action: "select", selector: "#filter", value: "b" },
      { action: "click", selector: "#run" },
      { action: "read", selector: "p" },
    ]);
    assert.equal(result.data?.text, "order 17 b confirmed\ndelivery ready", JSON.stringify(result));
    assert(result.data.blocked >= 3);
    assert.equal(requests.includes("GET /records"), true);
    assert.deepEqual(
      requests.filter((r) => !r.startsWith("GET ")),
      [],
    );
    assert.deepEqual(leaks, []);
    const rejected = await browse(origin, [
      { action: "fill", selector: "#credential", value: "placeholder" },
    ]);
    assert.match(rejected.error, /Control blocked/);
    const missing = await browse(origin, [
      { action: "read", selector: "button" },
      { action: "read", selector: "h1" },
    ]);
    assert.match(missing.error, /Step 2.*selector/);
    const blocked = await browse(origin, [], other + "/outside");
    assert(blocked.error);
    assert.deepEqual(leaks, []);
    console.log(
      "Live Chrome passed: fill, select, click, dynamic read, blocked writes, cross-origin requests, redirects and password input.",
    );
  } finally {
    await Promise.all([site, external].map((s) => new Promise((resolve) => s.close(resolve))));
  }
}
async function main() {
  await fixture();
  if (process.argv.includes("--public")) {
    const example = await browse("", [{ action: "read", selector: "p" }], "https://example.com/");
    assert.equal(example.data?.title, "Example Domain", JSON.stringify(example));
    assert.match(example.data.text, /documentation examples/);
    console.log("Public HTTPS read passed.");
  }
}
main().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
