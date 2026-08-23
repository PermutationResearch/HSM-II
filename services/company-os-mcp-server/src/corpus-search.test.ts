import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { searchPrivateCorpus } from "./corpus-search.js";

test("private corpus search is explicit, read-only, and bounds returned evidence", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-corpus-search-"));
  const index = join(root, "corpus.sqlite3");
  const script = join(root, "ai_corpus_semantic_index.py");
  writeFileSync(index, "private-index-fixture", { mode: 0o600 });
  writeFileSync(script, "# fixture", { mode: 0o600 });
  chmodSync(index, 0o600);
  chmodSync(script, 0o600);

  const calls: Array<{ executable: string; args: string[] }> = [];
  const response = await searchPrivateCorpus(
    {
      query: "wait_poller",
      mode: "lexical",
      limit: 3,
      source: "claude-code",
      maxExcerptChars: 80,
    },
    {
      env: {
        HSM_AI_CORPUS_INDEX: index,
        HSM_AI_CORPUS_SEARCH_SCRIPT: script,
        HSM_AI_CORPUS_PYTHON: "/usr/bin/python3",
      },
      run: async (executable, args) => {
        calls.push({ executable, args });
        return {
          stdout: JSON.stringify({
            schema: "hsm.ai_corpus_semantic_index.v1",
            query: "wait_poller",
            read_only: true,
            effective_channels: ["lexical"],
            results: [
              {
                source: "claude-code",
                conversation_id: "corpus_abc",
                document_id: 42,
                kind: "message",
                role: "assistant",
                timestamp: "2026-08-20T00:00:00Z",
                tool_name: null,
                content_sha256: "a".repeat(64),
                excerpt: "x".repeat(200),
                lexical_score: 1.5,
              },
            ],
          }),
          stderr: "",
        };
      },
    },
  );

  assert.equal(calls.length, 1);
  assert.equal(calls[0]?.executable, "/usr/bin/python3");
  assert.deepEqual(calls[0]?.args, [
    script,
    "search",
    "--index",
    index,
    "--query",
    "wait_poller",
    "--mode",
    "lexical",
    "--limit",
    "3",
    "--source",
    "claude-code",
  ]);
  assert.equal(response.schema, "hsm.company_os.private_corpus_search.v1");
  assert.equal(response.available, true);
  assert.equal(response.readOnly, true);
  assert.equal(response.instructionAuthority, "none");
  assert.equal(response.results.length, 1);
  assert.equal(response.results[0]?.excerpt.length, 80);
  assert.equal(JSON.stringify(response).includes(index), false);
});

test("private corpus search reports unavailable without an operator-configured index", async () => {
  let called = false;
  const response = await searchPrivateCorpus(
    { query: "rollback" },
    {
      env: {},
      run: async () => {
        called = true;
        throw new Error("must not run");
      },
    },
  );

  assert.equal(called, false);
  assert.equal(response.available, false);
  assert.equal(response.readOnly, true);
  assert.match(response.reason ?? "", /HSM_AI_CORPUS_INDEX/);
});
