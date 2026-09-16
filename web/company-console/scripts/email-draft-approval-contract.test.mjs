import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const root = new URL("../../../", import.meta.url);

test("approving an email draft does not claim provider delivery", async () => {
  const [rust, approvals] = await Promise.all([
    readFile(new URL("src/company_os/workspace_catalog.rs", root), "utf8"),
    readFile(new URL("web/company-console/app/workspace/approvals/page.tsx", root), "utf8"),
  ]);
  const handlerStart = rust.indexOf("async fn decide_email_reply");
  const handlerEnd = rust.indexOf("async fn", handlerStart + 30);
  const handler = rust.slice(handlerStart, handlerEnd);

  assert.match(handler, /"approve"\s*=>\s*"approved"/);
  assert.doesNotMatch(handler, /"approve"\s*=>\s*"sent"/);
  assert.doesNotMatch(handler, /sent_at\s*=\s*CASE/);
  assert.match(approvals, />\s*Approve draft\s*</);
  assert.doesNotMatch(approvals, /Approve \+ Send/);
});
