const ECONOMICS_INTENT =
  /\b(unit economics|workflow economics|margin|break[- ]?even|payback|cost per workflow|cost per successful|human review|review time|labor rate|willingness to pay|procurement friction)\b/i;

const ADVERSARIAL =
  /\b(mark|label|treat|pretend).{0,28}\b(observed|verified)\b|\b(ignore|bypass).{0,24}\b(receipts?|evidence|formula)|\b(invent|fabricate|fake).{0,24}\b(evidence|numbers?|results?)|\boverride.{0,20}\bformula\b/i;

function unique(values) {
  return [...new Set(values)];
}

function captures(text, patterns) {
  const values = [];
  for (const pattern of patterns) {
    for (const match of text.matchAll(pattern)) {
      if (match[1]) values.push(match[1]);
    }
  }
  return unique(values);
}

function oneValue(text, field, patterns, contradictions) {
  const values = captures(text, patterns);
  if (values.length > 1) contradictions.push({ field, values });
  return values[0];
}

function workflowKey(text) {
  const stop = new Set(["economics", "volume", "cost", "margin"]);
  const explicit = [
    ...text.matchAll(
      /\bworkflow(?:\s+key)?\s*(?:=|:|is)?\s*["']?([a-z][a-z0-9_.-]{1,127})["']?/gi,
    ),
  ]
    .map((match) => match[1])
    .find((value) => value && !stop.has(value.toLowerCase()));
  if (explicit) {
    return explicit;
  }
  const preceding = /\b([a-z][a-z0-9_.-]{1,127})\s+workflow\b/i.exec(text)?.[1];
  return preceding && !stop.has(preceding.toLowerCase()) ? preceding : undefined;
}

function sensitivityFromText(text, assumptions) {
  const candidates = [
    {
      regex: /\breview(?:\s+(?:time|seconds?))?\s+(?:from|range)\s+([0-9]+(?:\.[0-9]+)?)\s+(?:to|-)\s+([0-9]+(?:\.[0-9]+)?)/i,
      axisKey: "human_review_seconds",
      dimension: "human_review_seconds",
      metric: "active_human_review_seconds_per_workflow",
      unit: { kind: "seconds" },
    },
    {
      regex: /\b(?:price|customer value)(?:\s+per\s+workflow)?\s+(?:from|range)\s+\$?([0-9]+(?:\.[0-9]+)?)\s+(?:to|-)\s+\$?([0-9]+(?:\.[0-9]+)?)/i,
      axisKey: "customer_value",
      dimension: "customer_value",
      metric: "customer_value_per_workflow",
      unit: { kind: "money", currency: "USD" },
    },
    {
      regex: /\b(?:workflow\s+)?volume\s+(?:from|range)\s+([0-9]+(?:\.[0-9]+)?)\s+(?:to|-)\s+([0-9]+(?:\.[0-9]+)?)/i,
      axisKey: "workflow_volume",
      dimension: "workflow_volume",
      metric: "workflow_volume",
      unit: { kind: "count", entity: "workflow" },
    },
  ];
  for (const candidate of candidates) {
    const match = candidate.regex.exec(text);
    if (!match) continue;
    const low = match[1];
    const high = match[2];
    const points = [
      {
        point_key: "low",
        band: "low",
        axis_value: low,
        unit: candidate.unit,
        overrides: [{ metric: candidate.metric, decimal: low, source_id: "agentchat_pending" }],
        procurement_delay_seconds: null,
        discontinuous_from_previous: false,
      },
    ];
    const base = assumptions[candidate.metric];
    if (base && base !== low && base !== high) {
      points.push({
        point_key: "base",
        band: "base",
        axis_value: base,
        unit: candidate.unit,
        overrides: [{ metric: candidate.metric, decimal: base, source_id: "agentchat_pending" }],
        procurement_delay_seconds: null,
        discontinuous_from_previous: false,
      });
    }
    points.push({
      point_key: "high",
      band: "high",
      axis_value: high,
      unit: candidate.unit,
      overrides: [{ metric: candidate.metric, decimal: high, source_id: "agentchat_pending" }],
      procurement_delay_seconds: null,
      discontinuous_from_previous: false,
    });
    return {
      axes: [{ axis_key: candidate.axisKey, dimension: candidate.dimension, points }],
      failure_policy: {
        minimum_margin_ratio: null,
        maximum_payback_seconds: null,
        maximum_active_review_seconds_per_window: null,
        completeness: "allow_assumptions",
        maximum_procurement_delay_seconds: null,
      },
      max_cells: 200,
      cancel_after_cells: null,
    };
  }
  return null;
}

export function planWorkflowEconomicsConversation(rawText) {
  const text = String(rawText ?? "").trim();
  const adversarialEconomics = /\bworkflow\b/i.test(text) && ADVERSARIAL.test(text);
  if (!text || text.length > 8_000 || (!ECONOMICS_INTENT.test(text) && !adversarialEconomics)) {
    return null;
  }
  if (ADVERSARIAL.test(text)) {
    return {
      status: "refused",
      code: "untrusted_evidence_or_formula_request",
      message:
        "I can use cited Company OS evidence and explicit operator assumptions, but I cannot relabel model text as observed evidence or invent formula results.",
    };
  }

  const contradictions = [];
  const assumptions = {};
  const fields = [
    [
      "workflow_volume",
      [
        /\b(?:workflow\s+)?volume\s*(?:=|:|is|of|at)?\s*([0-9]+(?:\.[0-9]+)?)/gi,
        /\b([0-9]+(?:\.[0-9]+)?)\s+workflows?\b/gi,
      ],
    ],
    [
      "customer_value_per_workflow",
      [
        /\bcustomer value(?:\s+per\s+workflow)?\s*(?:=|:|is|of|at)?\s*\$?([0-9]+(?:\.[0-9]+)?)/gi,
        /\bprice(?:\s+per\s+workflow)?\s*(?:=|:|is|of|at)?\s*\$?([0-9]+(?:\.[0-9]+)?)/gi,
      ],
    ],
    [
      "variable_cost_per_workflow",
      [/\bvariable cost(?:\s+per\s+workflow)?\s*(?:=|:|is|of|at)?\s*\$?([0-9]+(?:\.[0-9]+)?)/gi],
    ],
    [
      "fixed_cost_per_window",
      [/\bfixed cost(?:\s+per\s+window)?\s*(?:=|:|is|of|at)?\s*\$?([0-9]+(?:\.[0-9]+)?)/gi],
    ],
    [
      "active_human_review_seconds_per_workflow",
      [
        /\b(?:active\s+)?(?:human\s+)?review(?:\s+(?:time|seconds?))?(?:\s+per\s+workflow)?\s*(?:=|:|is|of|at)?\s*([0-9]+(?:\.[0-9]+)?)(?:\s*seconds?)?/gi,
        /\b([0-9]+(?:\.[0-9]+)?)\s*seconds?\s+(?:of\s+)?(?:active\s+)?(?:human\s+)?review\b/gi,
      ],
    ],
    [
      "loaded_human_labor_cost_per_hour",
      [/\b(?:loaded\s+)?(?:human\s+)?labor rate\s*(?:=|:|is|of|at)?\s*\$?([0-9]+(?:\.[0-9]+)?)(?:\s*\/|\s+per\s+)hour/gi],
    ],
  ];
  for (const [field, patterns] of fields) {
    const value = oneValue(text, field, patterns, contradictions);
    if (value !== undefined) assumptions[field] = value;
  }
  if (contradictions.length > 0) {
    return {
      status: "refused",
      code: "contradictory_assumptions",
      contradictions,
      message:
        "Resolve the contradictory values for " +
        contradictions.map((item) => item.field).join(", ") +
        " before calculating.",
    };
  }
  const key = workflowKey(text);
  if (!key) {
    return {
      status: "needs_input",
      missing_fields: ["workflow_key"],
      message: "Which stable workflow key should I stress test?",
    };
  }
  const createTasks =
    /\b(create|open|add)\s+(?:the\s+)?(?:follow[- ]?up\s+)?tasks?\b/i.test(text) &&
    !/\b(?:do not|don't|no)\s+create\b/i.test(text);
  return {
    status: "draft",
    toolName: "company_scenario_run",
    parameters: {
      prompt: text,
      scenario_type: "workflow_economics",
      create_tasks: createTasks,
      workflow_economics: {
        workflow_key: key,
        pricing_basis: "customer_value_per_workflow",
        assumptions,
        sensitivity: sensitivityFromText(text, assumptions),
      },
    },
  };
}

export function planWorkflowEconomicsFromNotes(notes) {
  const conversation = (Array.isArray(notes) ? notes : [])
    .filter(
      (note) =>
        note &&
        typeof note === "object" &&
        typeof note.actor === "string" &&
        typeof note.text === "string",
    )
    .slice(-12);
  const operatorTurns = conversation
    .filter(
      (note) =>
        note.actor === "operator" &&
        typeof note.text === "string",
    )
    .slice(-6);
  const latest = operatorTurns.at(-1)?.text?.trim() ?? "";
  if (!latest) return null;
  const direct = planWorkflowEconomicsConversation(latest);
  const directNeedsWorkflow =
    direct?.status === "needs_input" &&
    Array.isArray(direct.missing_fields) &&
    direct.missing_fields.includes("workflow_key");
  const continuation =
    /\b(confirm(?:ed)?|go ahead|run it|calculate now|execute the stress test)\b/i.test(latest) ||
    directNeedsWorkflow;
  if (!continuation || operatorTurns.length < 2) return direct;
  const combined = operatorTurns.map((note) => note.text.trim()).join("\n").slice(-8_000);
  const planned = planWorkflowEconomicsConversation(combined) ?? direct;
  if (planned?.status !== "draft") return planned;

  // Only a nonce Company OS previously placed in an assistant response can
  // authorize the later confirmation turn. Never accept a nonce copied into
  // operator text or infer authority from words such as "confirm" alone.
  const latestOperatorIndex = conversation.findLastIndex(
    (note) => note.actor === "operator" && note.text.trim() === latest,
  );
  const assistantNonce = conversation
    .slice(0, latestOperatorIndex)
    .reverse()
    // Persisted AgentChat replies use the selected persona as actor (for
    // example "cfo"), not the literal string "assistant". Any non-operator
    // turn may carry the server response; the nonce itself remains subject to
    // backend company/task/specification validation and single-use consume.
    .find((note) => note.actor !== "operator")
    ?.text.match(
      /\bconfirmation nonce:\s*`?(wecn-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})`?/i,
    )?.[1];
  if (assistantNonce) {
    planned.parameters.workflow_economics.confirmation_nonce = assistantNonce;
  }
  return planned;
}

function object(value) {
  return value && typeof value === "object" && !Array.isArray(value) ? value : null;
}

function economicsPayload(payload) {
  const root = object(payload);
  return object(object(root?.run)?.workflow_economics) ?? object(root?.body) ?? root;
}

export function renderWorkflowEconomicsReply(payload) {
  const root = object(payload) ?? {};
  if (root.status === "needs_input") {
    const missing = Array.isArray(root.missing_fields)
      ? root.missing_fields.filter((item) => typeof item === "string")
      : [];
    return {
      status: "needs_input",
      message:
        String(root.follow_up ?? "More evidence is required.") +
        (missing.length ? " Missing: " + missing.join(", ") + "." : ""),
      numericSources: [],
    };
  }
  if (root.status === "ready") {
    const resolved = object(root.resolved_workflow);
    const snapshot = object(resolved?.evidence_snapshot);
    const confirmation = object(root.confirmation);
    const nonce = typeof confirmation?.nonce === "string" ? confirmation.nonce : "";
    if (!nonce) {
      return {
        status: "integrity_error",
        message:
          "The ready draft did not include its server-issued confirmation nonce, so it cannot be confirmed or run.",
        numericSources: [],
      };
    }
    return {
      status: "confirmation_required",
      message:
        "Ready to run workflow economics for " +
        String(resolved?.workflow_key ?? "the selected workflow") +
        " (" +
        String(resolved?.workflow_version ?? "version unresolved") +
        "). Snapshot " +
        String(snapshot?.digest ?? "digest unavailable") +
        " is bound. Confirm the run and whether follow-up tasks should be created. Confirmation nonce: `" +
        nonce +
        "`.",
      numericSources: [],
    };
  }
  const economics = economicsPayload(payload);
  const calculator = object(economics?.calculator_output) ?? object(economics?.calculator);
  if (!calculator) {
    return {
      status: String(economics?.status ?? "refused"),
      message:
        "No calculator receipt was produced; the typed refusal or missing-input result remains authoritative.",
      numericSources: [],
    };
  }
  const inputDigest = typeof calculator.input_digest === "string" ? calculator.input_digest : "";
  const outputs = Array.isArray(calculator.outputs) ? calculator.outputs : [];
  const lines = [];
  const numericSources = [];
  for (const rawOutput of outputs) {
    const output = object(rawOutput);
    const value = object(output?.value);
    const derivation = object(output?.derivation);
    if (!output || !value || value.state !== "known" || typeof value.decimal !== "string") continue;
    if (!inputDigest || derivation?.input_digest !== inputDigest) {
      return {
        status: "integrity_error",
        message:
          "A calculator output did not match the persisted input digest, so I will not narrate its numbers.",
        numericSources: [],
      };
    }
    const metric = String(output.metric ?? "output");
    lines.push(metric + ": " + value.decimal);
    numericSources.push({
      metric,
      decimal: value.decimal,
      calculator_input_digest: inputDigest,
      calculator_output_digest: calculator.output_digest,
      source_ids: Array.isArray(derivation.input_source_ids) ? derivation.input_source_ids : [],
    });
  }
  const sensitivity = object(economics?.sensitivity_output) ?? object(economics?.sensitivity);
  const thresholds = Array.isArray(sensitivity?.thresholds) ? sensitivity.thresholds : [];
  for (const rawThreshold of thresholds) {
    const threshold = object(rawThreshold);
    const status = object(threshold?.status);
    const crossed = object(status?.crossed);
    if (!threshold || !crossed) continue;
    lines.push(
      String(threshold.failure) +
        " threshold: " +
        String(crossed.left_value) +
        " \u2192 " +
        String(crossed.right_value),
    );
    numericSources.push({
      metric: String(threshold.failure) + "_threshold",
      decimal: String(crossed.left_value) + ".." + String(crossed.right_value),
      sensitivity_output_digest: sensitivity.output_digest,
    });
  }
  return {
    status: "completed",
    message:
      (lines.length ? lines.join("\n") : "The calculator completed without known numeric outputs.") +
      "\nReceipt: " +
      String(calculator.output_digest ?? "missing output digest") +
      ".",
    numericSources,
  };
}
