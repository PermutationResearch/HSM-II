import { existsSync } from "node:fs";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(new URL("../web/company-console/package.json", import.meta.url));

async function stream(page, body, timeout) {
  return page.evaluate(
    async ({ body, timeout }) => {
      const response = await fetch("/api/agent-chat-reply/stream", {
        method: "POST",
        credentials: "same-origin",
        redirect: "error",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
        signal: AbortSignal.timeout(timeout),
      });
      if (!response.headers.get("content-type")?.startsWith("application/x-ndjson")) {
        throw new Error(`Expected AgentChat NDJSON (HTTP ${response.status})`);
      }
      const lines = (await response.text()).split("\n").filter((line) => line.trim());
      try {
        return { status: response.status, events: lines.map((line) => JSON.parse(line)) };
      } catch {
        throw new Error("Malformed AgentChat NDJSON");
      }
    },
    { body, timeout },
  );
}

function turnResult(events, { model, marker }) {
  const done = events.at(-1);
  if (
    done?.type !== "done" ||
    done.ok !== true ||
    done.finalized !== true ||
    events.slice(0, -1).some((event) => event.type === "done" || event.type === "error")
  ) {
    throw new Error("AgentChat did not complete with a single successful terminal event");
  }
  if (done.outcome !== "final_answer") {
    throw new Error("AgentChat did not produce a conversational answer");
  }

  let provider = null;
  let observedModel = null;
  for (const event of events) {
    for (const evidence of [
      event,
      event.host_model_binding,
      event.run_receipt,
      event.run_receipt?.host_model_binding,
    ]) {
      if (!evidence) continue;
      if (
        evidence.fallback ||
        evidence.fallback_reason ||
        evidence.model_source === "company_adopted_fallback" ||
        evidence.source === "company_adopted_fallback" ||
        (evidence.provider != null && evidence.provider !== "ollama") ||
        (evidence.model != null && evidence.model !== model) ||
        (evidence.effective_model != null && evidence.effective_model !== model)
      ) {
        throw new Error("AgentChat reported a fallback or a different model binding");
      }
      provider = evidence.provider ?? provider;
      observedModel = evidence.effective_model ?? evidence.model ?? observedModel;
    }
  }
  if (typeof done.reply !== "string" || !done.reply.trim() || done.reply.trim() !== marker) {
    throw new Error("AgentChat reply did not match the offline challenge");
  }
  return { provider, model: observedModel };
}

export async function browserTurn({
  base,
  operator,
  principal,
  companyId,
  taskId,
  persona,
  model,
  marker,
}) {
  const url = new URL(base);
  if (
    !["http:", "https:"].includes(url.protocol) ||
    !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)
  ) {
    throw new Error("Offline certification requires a loopback console");
  }
  if (
    ![operator, principal, companyId, taskId, persona, model, marker].every(
      (value) => typeof value === "string" && value.trim(),
    )
  ) {
    throw new Error("Missing offline certification inputs");
  }
  if (/:cloud|-cloud|:free/i.test(model))
    throw new Error("Offline certification requires a local model");
  const body = {
    companyId,
    taskId,
    persona,
    forceWorkerDispatch: false,
    skillSelectionMode: "off",
    hostModelBinding: {
      schema: "hsm.company_os.host_model_binding.v1",
      source: "zeron_selected",
      attestation: { authority: "zeron", reference: `offline-certification:${taskId}` },
      provider: "ollama",
      model,
      effective_model: model,
      fallback_policy: "deny",
    },
    notes: [
      {
        at: new Date().toISOString(),
        actor: "operator",
        text: `Reply with exactly this text and nothing else:\n${marker}`,
      },
    ],
  };

  const { chromium } = require("playwright");
  const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
  const executablePath =
    process.env.HSM_CHROME_EXECUTABLE ||
    process.env.CHROME_PATH ||
    (existsSync(chrome) ? chrome : undefined);
  const browser = await chromium.launch({ headless: true, executablePath, timeout: 30_000 });
  try {
    const context = await browser.newContext();
    const cookie = (name, value) => ({
      name,
      value,
      url: url.origin,
      httpOnly: true,
      sameSite: "Strict",
    });
    await context.addCookies([cookie("op_token", operator)]);
    const probe = await context.newPage();
    await assert.rejects(
      probe.goto("http://192.0.2.1/", { timeout: 5000 }),
      /net::ERR_ACCESS_DENIED/,
      "Chromium did not enforce the offline policy",
    );
    await probe.close();
    const page = await context.newPage();
    const session = await page.goto(`${url.origin}/api/operator-session`, { timeout: 30_000 });
    if (
      !session?.ok() ||
      new URL(page.url()).origin !== url.origin ||
      !(await session.json()).authenticated
    ) {
      throw new Error("Offline console operator session failed");
    }

    const denied = await stream(page, body, 30_000);
    if (
      denied.status !== 403 ||
      denied.events.length !== 1 ||
      denied.events[0].type !== "error" ||
      denied.events[0].code !== "chat_principal_unbound"
    ) {
      throw new Error("AgentChat did not reject the missing company principal");
    }
    await context.addCookies([
      cookie("hsm_principal_token", encodeURIComponent(principal)),
      cookie("hsm_principal_company_id", companyId),
    ]);
    const { status, events } = await stream(page, body, 180_000);
    if (status !== 200) throw new Error(`Authenticated AgentChat failed (HTTP ${status})`);
    return turnResult(events, { model, marker });
  } finally {
    await browser.close();
  }
}
