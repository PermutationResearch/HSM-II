import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import OperatorLoginForm from "../app/operator-login/OperatorLoginForm.tsx";

test("configured operator sign-in offers the key instead of an unavailable local action", () => {
  const html = renderToStaticMarkup(
    React.createElement(OperatorLoginForm, { localLoginAvailable: false, keyLoginAvailable: true }),
  );
  assert.doesNotMatch(html, /Continue on this device/);
  assert.match(html, /type="password"/);
  assert.match(html, /<code>company-os open<\/code> signs you in without it/);
});

test("closed operator configuration explains what must be configured", () => {
  const html = renderToStaticMarkup(
    React.createElement(OperatorLoginForm, {
      localLoginAvailable: false,
      keyLoginAvailable: false,
    }),
  );
  assert.doesNotMatch(html, /Continue on this device/);
  assert.match(html, /Sign-in is not configured/);
});

test("explicit local mode offers device continuation", () => {
  const html = renderToStaticMarkup(
    React.createElement(OperatorLoginForm, { localLoginAvailable: true, keyLoginAvailable: false }),
  );
  assert.match(html, /Continue on this device/);
});
