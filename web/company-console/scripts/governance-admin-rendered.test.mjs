import test from "node:test";
import assert from "node:assert/strict";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

import {
  GovernancePolicySaveControl,
  GovernanceTokenActions,
  nextAdminTokenAfterRotation,
  tokenIsUsable,
} from "../app/components/workspace/governance-admin-controls.ts";

test("expired principal tokens render with disabled lifecycle actions", () => {
  const expired = { status: "active", expires_at: "2000-01-01T00:00:00Z" };
  assert.equal(tokenIsUsable(expired), false);

  const html = renderToStaticMarkup(
    React.createElement(GovernanceTokenActions, {
      token: expired,
      authorityBlocked: false,
      onRotate() {},
      onRevoke() {},
    }),
  );

  assert.match(html, /Rotate/);
  assert.match(html, /Revoke/);
  assert.equal((html.match(/disabled=""/g) ?? []).length, 2);
});

test("usable principal tokens render enabled lifecycle actions", () => {
  const active = { status: "active", expires_at: "2999-01-01T00:00:00Z" };
  assert.equal(tokenIsUsable(active), true);

  const html = renderToStaticMarkup(
    React.createElement(GovernanceTokenActions, {
      token: active,
      authorityBlocked: false,
      onRotate() {},
      onRevoke() {},
    }),
  );

  assert.doesNotMatch(html, /disabled=""/);
});

test("policy Save stays disabled until a loaded, cleanly editable draft is dirty", () => {
  const unsafeStates = [
    { loading: true, fetching: false, error: false, dirty: true },
    { loading: false, fetching: true, error: false, dirty: true },
    { loading: false, fetching: false, error: true, dirty: true },
    { loading: false, fetching: false, error: false, dirty: false },
  ];
  for (const state of unsafeStates) {
    const html = renderToStaticMarkup(
      React.createElement(GovernancePolicySaveControl, { ...state, pending: false, authorityBlocked: false, onSave() {} }),
    );
    assert.match(html, /disabled=""/, JSON.stringify(state));
  }

  const ready = renderToStaticMarkup(
    React.createElement(GovernancePolicySaveControl, {
      loading: false,
      fetching: false,
      error: false,
      dirty: true,
      pending: false,
      authorityBlocked: false,
      onSave() {},
    }),
  );
  assert.doesNotMatch(ready, /disabled=""/);
});

test("rotating the authenticating credential replaces only that active session token", () => {
  assert.equal(
    nextAdminTokenAfterRotation("old-token", {
      token: "replacement-token",
      rotated_authenticated_token: true,
    }),
    "replacement-token",
  );
  assert.equal(
    nextAdminTokenAfterRotation("admin-token", {
      token: "someone-elses-token",
      rotated_authenticated_token: false,
    }),
    "admin-token",
  );
});
