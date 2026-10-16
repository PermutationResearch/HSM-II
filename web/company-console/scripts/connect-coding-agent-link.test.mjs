import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ConnectCodingAgentLink } from "../app/components/workspace/ConnectCodingAgentLink.tsx";

const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const render = (id) => renderToStaticMarkup(React.createElement(ConnectCodingAgentLink, { companyId: id }));

test("the start page link opens agent setup for the active company", () => {
  const html = render(companyId);
  assert.match(html, /Connect your coding agent/);
  assert.match(html, new RegExp(`href="/outside-agents\\?company_id=${companyId}"`));
});

test("no link is offered until a valid company is active", () => {
  for (const id of [null, "", "not-a-company", `${companyId}&next=/evil`]) assert.equal(render(id), "", `nothing for ${JSON.stringify(id)}`);
});

test("the post-sign-in landing page renders the entry point with the workspace company", () => {
  const source = readFileSync(new URL("../app/components/workspace/FirstRunOnboarding.tsx", import.meta.url), "utf8");
  assert.match(source, /<ConnectCodingAgentLink companyId=\{companyId\} \/>/, "FirstRunOnboarding (/workspace/start) must render the link");
});
