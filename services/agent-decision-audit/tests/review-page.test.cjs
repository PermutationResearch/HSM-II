// Isolated DOM behavior only. This does not operate a browser or submit a real review.
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { mkdtempSync, readFileSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { resolve, join } = require("node:path");
const { spawnSync } = require("node:child_process");
const { test } = require("node:test");

let JSDOM;
try {
  ({ JSDOM } = require(
    require.resolve("jsdom", { paths: [resolve(__dirname, "../../../web/company-console")] }),
  ));
} catch {
  test(
    "review page DOM checks",
    { skip: "Install the Company Console development dependencies to provide jsdom." },
    () => {},
  );
}

if (JSDOM) {
  const root = resolve(__dirname, "..");
  const fixture = JSON.parse(
    readFileSync(join(root, "examples/synthetic-review-packet.json"), "utf8"),
  );
  function open(t, packet = fixture) {
    const directory = mkdtempSync(join(tmpdir(), "decision-review-dom-"));
    const input = join(directory, "packet.json");
    const output = join(directory, "review.html");
    writeFileSync(input, JSON.stringify(packet));
    const run = spawnSync(
      "python3",
      [join(root, "decision-audit.py"), "review-page", input, "--output", output],
      { encoding: "utf8" },
    );
    assert.equal(run.status, 0, run.stderr);
    const blobs = [];
    const downloads = [];
    const dom = new JSDOM(readFileSync(output, "utf8"), {
      runScripts: "dangerously",
      url: "https://isolated-unit-test.invalid/",
      beforeParse(window) {
        window.Blob = Blob;
        window.URL.createObjectURL = (blob) => {
          blobs.push(blob);
          return "blob:unit-test";
        };
        window.URL.revokeObjectURL = () => {};
        window.HTMLAnchorElement.prototype.click = function () {
          downloads.push(this.download);
        };
        window.Element.prototype.scrollIntoView = () => {};
        window.fetch = () => {
          throw new Error("Unit tests forbid all network requests.");
        };
      },
    });
    t.after(() => {
      dom.window.close();
      rmSync(directory, { recursive: true, force: true });
    });
    return {
      window: dom.window,
      document: dom.window.document,
      blobs,
      downloads,
      directory,
      input,
    };
  }

  test("opening evidence selects nothing and grants no review or evaluation choice", (t) => {
    const { document } = open(t);
    assert.equal(document.querySelectorAll("input:checked").length, 0);
    assert.ok(
      [...document.querySelectorAll("select")].every((select) => select.value === "needs_review"),
    );
    const evidence = document.querySelector(".evidence-link");
    evidence.click();
    const expanded = document.querySelectorAll("details.record[open]");
    assert.equal(expanded.length, 1);
    assert.equal(
      expanded[0].querySelector(".record-number").textContent,
      evidence.textContent.replace("Record ", ""),
    );
    assert.equal(document.querySelectorAll("input:checked").length, 0);
    assert.equal(document.getElementById("selection-count").textContent, "0 records selected");
  });

  test("review can be downloaded with pending findings and no processing permission", async (t) => {
    const { document, blobs, downloads, directory, input } = open(t);
    document.getElementById("download-review").click();
    assert.match(document.getElementById("feedback").textContent, /reviewer name/);
    assert.equal(downloads.length, 0);
    document.getElementById("reviewer").value = "Synthetic DOM reviewer";
    document.getElementById("download-review").click();
    assert.equal(downloads.length, 1);
    const text = await blobs[0].text();
    const review = JSON.parse(text);
    assert.equal(review.synthetic, true);
    assert.equal(review.evaluation_authorization.approved, false);
    assert.deepEqual(review.evaluation_authorization.permitted_uses, []);
    assert.ok(review.decisions.every((row) => row.status === "needs_review"));
    const reviewPath = join(directory, "saved-review.json");
    writeFileSync(reviewPath, text);
    const applied = spawnSync(
      "python3",
      [join(root, "decision-audit.py"), "apply-candidate-review", input, reviewPath],
      { encoding: "utf8" },
    );
    assert.equal(applied.status, 0, applied.stderr);
    assert.equal(JSON.parse(applied.stdout).status, "review_only");
  });

  test("local evaluation approval needs exact selection and a separate full-content attestation", async (t) => {
    const { document, window, blobs, downloads, directory, input } = open(t);
    document.getElementById("reviewer").value = "Synthetic DOM reviewer";
    document.getElementById("evaluation-approval").checked = true;
    document.getElementById("download-review").click();
    assert.equal(downloads.length, 0);
    assert.match(document.getElementById("feedback").textContent, /Select at least one/);
    const checkbox = document.querySelector(".record input[type=checkbox]");
    checkbox.checked = true;
    checkbox.dispatchEvent(new window.Event("change"));
    document.getElementById("download-review").click();
    assert.equal(downloads.length, 0);
    assert.match(document.getElementById("feedback").textContent, /Confirm that you reviewed/);
    document.getElementById("read-confirmation").checked = true;
    document.getElementById("download-review").click();
    const reviewText = await blobs[0].text();
    const review = JSON.parse(reviewText);
    assert.equal(downloads.length, 1);
    assert.equal(review.evaluation_authorization.approved, true);
    assert.deepEqual(review.evaluation_authorization.selected_event_ids, [fixture.records[0].id]);
    assert.match(document.getElementById("feedback").textContent, /No evaluation has started/);
    const reviewPath = join(directory, "synthetic-approved-review.json");
    writeFileSync(reviewPath, reviewText);
    const applied = spawnSync(
      "python3",
      [join(root, "decision-audit.py"), "apply-candidate-review", input, reviewPath],
      { encoding: "utf8" },
    );
    assert.equal(applied.status, 0, applied.stderr);
    assert.equal(JSON.parse(applied.stdout).status, "local_evaluation_approved");
    assert.equal(JSON.parse(applied.stdout).synthetic, true);
  });

  test("confirming a finding requires a reason and does not enable record processing", async (t) => {
    const { document, blobs } = open(t);
    document.getElementById("reviewer").value = "Synthetic DOM reviewer";
    document.querySelector("select").value = "confirmed";
    document.getElementById("download-review").click();
    assert.match(document.getElementById("feedback").textContent, /Add a reason/);
    assert.equal(blobs.length, 0);
    document.querySelector("textarea").value = "Complete authored evidence supports the finding.";
    document.getElementById("download-review").click();
    const review = JSON.parse(await blobs[0].text());
    assert.equal(review.decisions[0].status, "confirmed");
    assert.equal(review.evaluation_authorization.approved, false);
  });

  test("historical markup is displayed as text and cannot execute or create external assets", (t) => {
    const packet = structuredClone(fixture);
    packet.records[0].content =
      '</script><img src="https://invalid.example/leak" onerror="window.INJECTED=true"><script>window.INJECTED=true</script>';
    const { document, window } = open(t, packet);
    assert.equal(window.INJECTED, undefined);
    assert.equal(document.querySelectorAll("img,iframe").length, 0);
    assert.equal(document.querySelector(".record pre").textContent, packet.records[0].content);
    const policy = document.querySelector('meta[http-equiv="Content-Security-Policy"]').content;
    const script = [...document.querySelectorAll("script")].at(-1).textContent;
    const hash = createHash("sha256").update(script).digest("base64");
    assert.ok(policy.includes(`'sha256-${hash}'`));
    assert.ok(policy.includes("connect-src 'none'"));
  });
}
