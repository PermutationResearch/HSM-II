const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;
function companyPath(company, task) {
  if (!uuid.test(company) || !uuid.test(task)) throw new Error("Invalid company or task identity");
  return "/api/company/companies/" + company;
}

// Uniform Beta prior. Repeated wins increase confidence, a fresh failure
// suspends reuse until another independently verified win arrives.
function confidence(row) {
  return (row.wins + 1) / (row.wins + row.failures + 2);
}
function metric(value) {
  return Number.isFinite(value) && value >= 0 ? value : Infinity;
}
function compare(a, b) {
  return (
    confidence(b) - confidence(a) ||
    metric(a.mean_ms) - metric(b.mean_ms) ||
    metric(a.mean_usd) - metric(b.mean_usd) ||
    a.model.localeCompare(b.model)
  );
}

// With no verified winner, keep the existing subscription boundary. A model
// that has failed needs a fresh verified result or an explicit operator pin.
export function subscriptionDefault(models, history = []) {
  const failed = new Set(
    history.filter((r) => r.failures > 0 || r.last_failed).map((r) => r.model),
  );
  const ready = models.filter(
    (m) => m.readiness?.status === "ready" && m.id.startsWith("openai-codex/") && !failed.has(m.id),
  );
  return (ready.find((m) => m.id === "openai-codex/gpt-5.6-sol") ?? ready[0])?.id;
}

export async function taskContext(client, company, task, models, pin) {
  const path = companyPath(company, task) + "/tasks/" + task + "?omp_advice=true";
  const { omp_advice: advice } = await client.get(path);
  if (
    advice?.schema !== "company_os.omp_task_advice.v1" ||
    advice.company_id !== company ||
    advice.task_id !== task ||
    !Array.isArray(advice.history)
  ) {
    throw new Error("Missing or mismatched OMP task identity");
  }
  const ready = new Set(models.filter((m) => m.readiness?.status === "ready").map((m) => m.id));
  const best = advice.history
    .filter(
      (row) =>
        ready.has(row.model) &&
        Number.isSafeInteger(row.wins) &&
        row.wins >= 2 &&
        Number.isSafeInteger(row.failures) &&
        row.failures >= 0 &&
        row.last_failed === false &&
        confidence(row) > 0.5,
    )
    .sort(compare)[0];
  const model = pin || best?.model || subscriptionDefault(models, advice.history);
  const selected = advice.history.find((row) => row.model === model);
  const investigate =
    selected?.last_failed === true || (selected?.failures > 0 && confidence(selected) <= 0.5);
  const context = [];
  if (advice.coaching) context.push(advice.coaching);
  if (investigate) {
    context.push(
      "Recent evidence for this route includes failure or correction. Investigate before repeating the previous approach.",
    );
  } else if (advice.guidance && Array.isArray(advice.skills) && advice.skills.length) {
    context.push(advice.guidance);
  }
  return {
    model,
    learned: !pin && !!best,
    context: context.join("\n"),
    evidence: selected,
    investigate,
  };
}

export async function postCorrection(client, company, task, id, kind, body) {
  if (!uuid.test(id) || !["blocker", "correction"].includes(kind) || !body?.trim()) {
    throw new Error("Use /feedback RUN_ID correction|blocker MESSAGE");
  }
  const path = companyPath(company, task) + "/agent-runs/" + id;
  const { run } = await client.get(path);
  if (
    run?.id !== id ||
    run.company_id !== company ||
    run.task_id !== task ||
    run.external_system !== "zeron-desktop" ||
    run.meta?.provider !== "omp"
  ) {
    throw new Error("Run identity does not match this governed OMP task");
  }
  await client.post(path + "/feedback", { kind, body: body.trim() });
}

// A complete transcript may carry an error from the terminal ACP event.
export function replyStatus(message) {
  if (!["complete", "aborted", "error"].includes(message.status)) return undefined;
  if (message.status !== "complete") return message.status;
  // Zeron records a tool result on the tool part, independently of the outer reply.
  const failed = message.parts?.some(
    (part) => part.kind === "error" || (part.kind === "tool" && (part.isError || !part.resolved)),
  );
  return failed ? "error" : "complete";
}

export async function taskRuns(client, company, task) {
  const path = companyPath(company, task) + "/agent-runs?task_id=" + task;
  const limit = 20;
  const matches = new Map();
  const pageEnds = new Set();
  for (let offset = 0; ; offset += limit) {
    const { runs } = await client.get(`${path}&limit=${limit}&offset=${offset}`);
    for (const run of runs) {
      if (
        run.company_id === company &&
        run.task_id === task &&
        run.external_system === "zeron-desktop" &&
        run.meta?.provider === "omp" &&
        uuid.test(run.id)
      ) {
        const { id, started_at, status } = run;
        matches.set(id, { id, started_at, status });
        if (matches.size === limit) break;
      }
    }
    if (matches.size === limit || runs.length < limit) return [...matches.values()];
    const last = runs.at(-1).id;
    if (pageEnds.has(last)) throw new Error("Run history pagination made no progress.");
    pageEnds.add(last);
  }
}
