// Every value omp allows for every enum setting (enums-omp.json, collected from
// `omp config set NAME zzz`): our program takes it, and the code that reads the
// setting knows it, or it is listed here with why it needs no words of its own.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { BIN } from "./chat-bench.mjs";

const HERE = new URL(".", import.meta.url).pathname;
const ENUMS = JSON.parse(readFileSync(join(HERE, "enums-omp.json"), "utf8"));

const words = (s) => s.split(" ");

/** Values that go to the provider, the program or a model's level as they are said. */
const SENT = {
  defaultThinkingLevel: words("persistent"),
  textVerbosity: words("low medium high"),
  "tier.openai": words("flex scale ultrafast"),
  "tier.anthropic": words("priority"),
  "tier.google": words("flex priority"),
  "tier.subagent": words("auto default flex scale priority ultrafast"),
  "tier.advisor": words("flex scale priority ultrafast"),
  "providers.fireworksTier": words("standard priority"),
  "providers.openrouterVariant": words("default nitro floor online exacto"),
  "live.model": words("openai/gpt-live-1.1 xai/grok-voice-3.0"),
  "exa.searchMode": words("lite full"),
};

/** Values that are what the reader does when no other value matched, or that
 *  it reads by their parts. */
const PLAIN = {
  "retry.usageReservePolicy": words("confirm"),
  "retry.fallbackRevertPolicy": words("cooldown-expiry"),
  "providers.cacheRetention": words("short"),
  "providers.cacheWarmingStrategy": words("keepalive"),
  "providers.tinyModelDtype": words("q1 q1f16"), // no tag of this precision
  "advisor.syncBacklog": words("off 3 5"), // any number is read, and off is none
  "advisor.reviewMode": words("agent-end"),
  // A grid's size and whether it goes by sentences are read off its name.
  "snapcompact.shape": words(
    "8x8r-bw 8x8r-sent 8x8u-bw 8x8u-sent 6x6u-bw 6x6u-sent 5x8-bw 5x8-sent 6x12-dim 8x13-bw " +
      "8on16-bw 8on22-bw 11on16-bw cjk16-bw doc-8on16-bw doc-8on16-sent doc-8on16-sent-dim",
  ),
  "mnemopi.llmMode": words("smol remote"), // every value but none uses the model
  modelRoleStorage: words("session project"), // every value but global keeps it for this run
  "title.icons": words("nf+emoji"), // read by its ending
  "usage.refreshInterval": words("30s 1m off"), // a number and its unit
  "statusLine.contextLine": words("embedded"),
  "tui.resizeScrollback": words("preserve"),
  "tui.autoGraph": words("smart always"), // every value but off draws
  "display.shimmer": words("disabled"),
  treeFilterMode: words("default"),
  "marketplace.autoUpdate": words("notify"),
  "session.worktreeScope": words("directory"),
  "dev.autoqaConsent": words("unset"),
  "tools.agentCursorStyle": words("raster"),
  "isolation.backend": words("apfs btrfs zfs reflink block-clone rcopy"), // a copy
  "worktree.onStart": words("create"),
  "worktree.onExit": words("remove"),
  "stt.submitTrigger": words("never"),
  "share.store": words("blob"),
  "collab.autoStart": words("control"),
};

/** Values matched by name in a file that is handed the setting's word. */
const MATCHED = {
  "retry.fallbackOn": "think_retry.blood",
  "retry.usageReservePolicy": "think_usage.blood",
  "retry.fallbackRevertPolicy": "think_retry.blood",
  "advisor.syncBacklog": "think_advisor.blood",
  "advisor.continueSeverity": "think_advisor.blood",
  "advisor.reviewMode": "think_advisor.blood",
  "snapcompact.systemPrompt": "think_frames.blood",
  "task.isolation.commits": "think_hands.blood",
  "task.maxEffort": "think_prompt.blood",
  "display.toolActivity": "view.blood",
  "tui.vimModeDisplay": "keys.blood",
  "spelling.autocomplete": "words.blood",
  "marketplace.autoUpdate": "market.blood",
  "stt.submitTrigger": "voice.blood",
};

/** Settings nothing reads: each needs a vendor's own service. */
const UNREAD = words(
  "tier.devin providers.anthropic.slowMode providers.openaiWebsockets live.provider spotlight.thinking",
);

test("config set takes every value omp allows for an enum", (t) => {
  const root = mkdtempSync(join(tmpdir(), "agent-enums-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { PATH: process.env.PATH, HOME: root, AGENT_CONFIG: join(root, "config") };
  const refused = [];
  for (const [name, [, values]] of Object.entries(ENUMS))
    for (const value of values)
      try {
        execFileSync(BIN, ["config", "set", name, value], { env, stdio: "pipe" });
      } catch (e) {
        refused.push(`${name} ${value}: ${e.stderr}`.trim());
      }
  assert.deepEqual(refused, []);
});

test("the reader of each enum knows each of its values", () => {
  const code = readdirSync(HERE)
    // `.blood` is also the name of the compiler's own folder.
    .filter((f) => /^\w+\.blood$/.test(f) && !/_tests\.blood$|^start_checks/.test(f))
    .map((f) => readFileSync(join(HERE, f), "utf8").replace(/^priv const OMP_DEFAULTS.*$/m, ""));
  const unknown = [];
  for (const [name, [ours, values]] of Object.entries(ENUMS)) {
    if (UNREAD.includes(name)) continue;
    const keys = [name, ours].map((n) => `"${n.split(".").at(-1)}"`);
    const readers = code.filter((text) => keys.some((k) => text.includes(k))).join("\n");
    const matched = MATCHED[name] ? readFileSync(join(HERE, MATCHED[name]), "utf8") : "";
    for (const value of values)
      if (
        !`${readers}${matched}`.includes(`"${value}"`) &&
        !SENT[name]?.includes(value) &&
        !PLAIN[name]?.includes(value)
      )
        unknown.push(`${name} (${ours}): ${readers ? value : "no reader"}`);
  }
  assert.deepEqual(unknown, []);
});
