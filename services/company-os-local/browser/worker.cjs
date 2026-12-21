// Transport adapter for the Rust browser plan. All page content is untrusted.
// Chrome has a dead proxy. Only this host-side request handler talks to a site.
const http = require("node:http");
const https = require("node:https");
const { chromium } = require(process.env.COMPANY_PLAYWRIGHT_MODULE);

class Rejected extends Error {}
function requireSafe(condition, message) {
  if (!condition) throw new Rejected(message);
}

function allowed(url, plan) {
  return url.origin === plan.origin && !url.username && !url.password;
}

// Keep hostname/SNI for normal certificate checks but pin the socket to the
// address approved in Rust. Never forward browser cookies or authorization.
function readPublic(req, url, plan, budget) {
  return new Promise((resolve, reject) => {
    const client = url.protocol === "https:" ? https : http;
    const socket = client.request(
      url,
      {
        method: req.method(),
        headers: {
          accept: req.headers().accept || "*/*",
          "accept-encoding": "identity",
          "user-agent": req.headers()["user-agent"],
        },
        lookup: (_host, opts, callback) => {
          const family = plan.ip.includes(":") ? 6 : 4;
          if (opts.all) callback(null, [{ address: plan.ip, family }]);
          else callback(null, plan.ip, family);
        },
        signal: budget.abort.signal,
        agent: false,
      },
      (stream) => {
        // route.continue() would delegate redirects to Chrome. Serve responses
        // directly, and permit redirects only to another path in this origin.
        const headers = {};
        for (const name of [
          "content-type",
          "content-security-policy",
          "x-content-type-options",
          "referrer-policy",
        ]) {
          if (typeof stream.headers[name] === "string") headers[name] = stream.headers[name];
        }
        const location = stream.headers.location;
        try {
          if (location && stream.statusCode >= 300 && stream.statusCode < 400) {
            const next = new URL(location, url);
            requireSafe(allowed(next, plan), "Redirect leaves the approved site");
            headers.location = next.href;
          }
          requireSafe(
            !/attachment/i.test(stream.headers["content-disposition"] || ""),
            "Download blocked",
          );
        } catch (e) {
          stream.destroy();
          reject(e);
          return;
        }
        const chunks = [];
        stream.on("data", (chunk) => {
          budget.bytes += chunk.length;
          if (budget.bytes > 8_000_000) stream.destroy(new Error("Response limit"));
          else chunks.push(chunk);
        });
        stream.on("error", reject);
        stream.on("end", () =>
          resolve({ status: stream.statusCode, headers, body: Buffer.concat(chunks) }),
        );
      },
    );
    socket.on("error", reject);
    socket.setTimeout(8000, () => socket.destroy(new Error("Timeout")));
    socket.end();
  });
}

async function interact(page, step, records) {
  // Resolve once so that a replaced element cannot receive the approved input.
  const locator = page.locator("css=" + step.selector);
  if (step.action === "read") {
    const visible = locator.filter({ visible: true });
    await visible.first().waitFor({ state: "visible" });
    const text = (await visible.allInnerTexts()).join("\n").trim();
    requireSafe(text.length > 0, "Selected content is empty.");
    records.push(text);
    return;
  }
  await locator.waitFor({ state: "visible" });
  const handle = await locator.elementHandle();
  try {
    const safe = await handle.evaluate((el, action) => {
      const field = el.closest("input,textarea,select,button,a,label") || el;
      const hint = ["id", "name", "autocomplete", "placeholder", "aria-label"]
        .map((k) => field.getAttribute(k) || "")
        .join(" ");
      if (
        /password|passwd|username|sign.?in|log.?in|one.time|auth|api.?key|secret|security.?code|credit.?card|cc-|otp|upload|download/i.test(
          hint,
        )
      )
        return false;
      if (
        field.closest("[download],input[type=file],input[type=password]") ||
        field.form?.querySelector("input[type=password]")
      )
        return false;
      if (action === "fill")
        return (
          field === el &&
          (el.tagName === "TEXTAREA" ||
            (el.tagName === "INPUT" && ["search", "text", "number"].includes(el.type)))
        );
      if (action === "select") return field === el && el.tagName === "SELECT";
      if (action !== "click") return false;
      if (field.tagName === "LABEL" && field.control) return false;
      if (field.tagName === "INPUT") return ["button", "radio", "checkbox"].includes(field.type);
      if (field.tagName === "BUTTON") return !field.form || field.type === "button";
      if (field.tagName === "A")
        return /^https?:$/.test(field.protocol) && field.origin === location.origin;
      return true;
    }, step.action);
    requireSafe(safe, "Control blocked. Use a public filter or navigation control.");
    if (step.action === "fill") await handle.fill(step.value);
    if (step.action === "select") await handle.selectOption(step.value);
    if (step.action === "click") await handle.click();
  } finally {
    await handle.dispose().catch(() => {});
  }
}

async function run(plan) {
  const budget = { count: 0, blocked: 0, bytes: 0, abort: new AbortController() };
  let browser;
  const timeout = setTimeout(() => {
    budget.abort.abort();
    void browser?.close().catch(() => {});
  }, 32000);
  try {
    browser = await chromium.launch({
      executablePath: process.env.COMPANY_BROWSER_CHROME,
      chromiumSandbox: true,
      headless: true,
      timeout: 10000,
      args: [
        "--proxy-server=http://blocked.invalid:1",
        "--proxy-bypass-list=<-loopback>",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--disable-background-networking",
        "--disable-extensions",
      ],
    });
    const context = await browser.newContext({
      serviceWorkers: "block",
      acceptDownloads: false,
      permissions: [],
    });
    context.setDefaultTimeout(5000);
    await context.routeWebSocket("**/*", (socket) => {
      budget.blocked++;
      return socket.close();
    });
    const page = await context.newPage();
    context.on("page", (other) => {
      if (other !== page) void other.close().catch(() => {});
    });
    await context.route("**/*", async (route) => {
      try {
        const req = route.request();
        const url = new URL(req.url());
        if (
          ++budget.count > 90 ||
          !allowed(url, plan) ||
          !["GET", "HEAD"].includes(req.method()) ||
          req.frame() !== page.mainFrame() ||
          !["document", "script", "stylesheet", "xhr", "fetch"].includes(req.resourceType())
        )
          throw new Error();
        await route.fulfill(await readPublic(req, url, plan, budget));
      } catch {
        budget.blocked++;
        await route.abort("blockedbyclient").catch(() => {});
      }
    });
    const response = await page.goto(plan.url, { waitUntil: "domcontentloaded", timeout: 12000 });
    requireSafe(response?.ok(), "The website did not return a readable page.");
    const records = [];
    for (const [index, step] of plan.steps.entries()) {
      requireSafe(allowed(new URL(page.url()), plan), "Navigation left the approved site.");
      try {
        await interact(page, step, records);
      } catch (error) {
        const reason =
          error instanceof Rejected
            ? error.message
            : step.action === "read"
              ? "Check the CSS selector or leave the steps empty to read the whole page."
              : "Check that the selector matches one visible control and the value is valid.";
        throw new Rejected(`Step ${index + 1} (${step.action}) failed. ${reason}`);
      }
    }
    const url = new URL(page.url());
    requireSafe(allowed(url, plan), "Navigation left the approved site.");
    const text = (
      records.length ? records.join("\n") : await page.locator("body").innerText()
    ).trim();
    requireSafe(text.length > 0, "No visible records on this page.");
    requireSafe(
      Buffer.byteLength(JSON.stringify(text)) <= 48000,
      "Too much text. Select a smaller section to read.",
    );
    return {
      text,
      title: (await page.title()).slice(0, 240),
      url: url.href,
      blocked: budget.blocked,
      steps: plan.steps.length,
    };
  } finally {
    clearTimeout(timeout);
    budget.abort.abort();
    await browser?.close();
  }
}

(async () => {
  let data = "";
  for await (const chunk of process.stdin) data += chunk;
  const result = await run(JSON.parse(data));
  process.stdout.write(JSON.stringify(result));
})().catch((error) => {
  const message =
    error instanceof Rejected
      ? error.message
      : "Browser could not finish. Check the site, selectors and installed Chrome.";
  process.stdout.write(JSON.stringify({ error: message }));
});
