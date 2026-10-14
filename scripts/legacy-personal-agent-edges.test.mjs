import assert from "node:assert/strict";
import test from "node:test";
import { countLegacyPersonalAgentEdges } from "./lib/legacy-personal-agent-edges.mjs";

test("documentation comments do not add legacy edges", () => {
  const source = `
    // EnhancedPersonalAgent shares this tool surface.
    /// See crate::personal for historical context.
    EnhancedPersonalAgent::initialize(home);
  `;
  assert.equal(countLegacyPersonalAgentEdges(source), 1);
});

test("nested Rust block comments do not hide or add code edges", () => {
  const source = `
    /* crate::personal /* EnhancedPersonalAgent */ legacy docs */
    hyper_stigmergy::personal::run();
  `;
  assert.equal(countLegacyPersonalAgentEdges(source), 1);
});

test("quoted literals and their comment delimiters are not source edges", () => {
  const source = String.raw`
    let label = "EnhancedPersonalAgent says \"hello\" // /*";
    let quote = '"';
    fn use_lifetime<'a>() { crate::personal::run(); }
  `;
  assert.equal(countLegacyPersonalAgentEdges(source), 1);
});

test("raw and byte raw literals preserve following real edges", () => {
  const source = `
    let label = br##"/* EnhancedPersonalAgent \"# // */"##;
    let simple = r"crate::personal // not a comment";
    EnhancedPersonalAgent::initialize(home);
  `;
  assert.equal(countLegacyPersonalAgentEdges(source), 1);
});
