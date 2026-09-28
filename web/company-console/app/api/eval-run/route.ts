import { NextRequest } from "next/server";
import { spawn } from "child_process";
import { mkdtempSync, rmSync, writeFileSync } from "fs";
import { join } from "path";
import { tmpdir } from "os";
import { repoRootFromCwd, resolveMetaHarnessPython } from "@/app/lib/meta-harness-python";
import { isBooleanValue } from "@/app/lib/json-value";
import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";

const LOCAL_PROCESS_CONFIRM_HEADER = "x-company-os-operator-confirm";
const LOCAL_PROCESS_CONFIRM_VALUE = "run-local-process";

export type KpiValue = boolean | number | string | string[] | null;
export type KpiMap = { [key: string]: KpiValue };

function isLocalHost(host: string | null): boolean {
  const hostname = (host ?? "").split(":")[0]?.toLowerCase();
  return hostname === "localhost" || hostname === "127.0.0.1" || hostname === "::1";
}

function requireLocalProcessOperatorGate(req: NextRequest): Response | null {
  if (process.env.HSM_ALLOW_UNGATED_LOCAL_PROCESS_ROUTES === "1") return null;
  const host = req.headers.get("host");
  const origin = req.headers.get("origin");
  if (!isLocalHost(host)) {
    return new Response("Local process routes require a localhost Host header.", { status: 403 });
  }
  if (origin) {
    try {
      if (!isLocalHost(new URL(origin).host)) {
        return new Response("Local process routes require a localhost Origin.", { status: 403 });
      }
    } catch {
      return new Response("Invalid Origin header.", { status: 403 });
    }
  }
  if (req.headers.get(LOCAL_PROCESS_CONFIRM_HEADER) !== LOCAL_PROCESS_CONFIRM_VALUE) {
    return new Response(
      `Missing ${LOCAL_PROCESS_CONFIRM_HEADER}: ${LOCAL_PROCESS_CONFIRM_VALUE}`,
      { status: 428 }
    );
  }
  return null;
}

// Serialize a pack config object to the YAML the meta-harness expects.
function packToYaml(pack: PackConfig): string {
  const indent = (s: string, n = 2) =>
    s
      .split("\n")
      .map((l) => " ".repeat(n) + l)
      .join("\n");

  const strVal = (v: string) =>
    /[:#{},|>&!%@`]/.test(v) || v.includes("[") || v.includes("]") || v.includes("\n")
      ? `"${v.replace(/"/g, '\\"')}"`
      : v;

  const kpiBlock = (kpis: KpiMap): string => {
    const lines: string[] = [];
    for (const [k, v] of Object.entries(kpis)) {
      if (v === undefined || v === null || v === "" || (Array.isArray(v) && v.length === 0))
        continue;
      if (Array.isArray(v)) {
        lines.push(`${k}:`);
        v.forEach((item) => lines.push(`  - ${strVal(String(item))}`));
      } else if (isBooleanValue(v)) {
        lines.push(`${k}: ${v}`);
      } else {
        lines.push(`${k}: ${strVal(String(v))}`);
      }
    }
    return lines.join("\n");
  };

  const taskBlock = (t: EvalTask): string => {
    const kpis = kpiBlock(t.kpis ?? {});
    return [
      `- label: ${strVal(t.label)}`,
      `  persona: ${strVal(t.persona)}`,
      `  prompt: >`,
      `    ${t.prompt.replace(/\n/g, "\n    ")}`,
      `  scorer: ${t.scorer}`,
      `  weight: ${t.weight ?? 1.0}`,
      ...(kpis ? [`  kpis:`, indent(kpis, 4)] : []),
    ].join("\n");
  };

  return [
    `company:`,
    `  name: ${strVal(pack.company.name)}`,
    `  id: ${strVal(pack.company.id)}`,
    `  api_base: ${strVal(pack.company.api_base)}`,
    ``,
    `personas:`,
    ...pack.personas.map((p) => `  - ${strVal(p)}`),
    ``,
    `tasks:`,
    ``,
    ...pack.tasks.map((t) => indent(taskBlock(t), 2)),
    ``,
    `scoring:`,
    `  process_weight: ${pack.scoring.process_weight}`,
    `  kpi_weight: ${pack.scoring.kpi_weight}`,
    `  min_mean_score: ${pack.scoring.min_mean_score}`,
    `  pareto_filter: ${pack.scoring.pareto_filter}`,
    ``,
  ].join("\n");
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const gate = requireLocalProcessOperatorGate(req);
  if (gate) return gate;

  let pack: PackConfig;
  try {
    pack = await req.json();
  } catch {
    return new Response("Invalid JSON", { status: 400 });
  }

  const yaml = packToYaml(pack);
  const tmpDir = mkdtempSync(join(tmpdir(), "hsm-eval-"));
  const tmpFile = join(tmpDir, "pack.yaml");

  try {
    writeFileSync(tmpFile, yaml, "utf8");
  } catch (e) {
    rmSync(tmpDir, { recursive: true, force: true });
    return new Response(`Failed to write temp pack: ${e}`, { status: 500 });
  }

  const repoRoot = repoRootFromCwd();
  const python = resolveMetaHarnessPython(repoRoot);

  const args = [
    "scripts/meta-harness/meta_harness.py",
    "--pack",
    tmpFile,
  ];
  if (!pack.run_all) args.push("--single-turn");

  const stream = new ReadableStream({
    start(controller) {
      const enc = new TextEncoder();
      const send = (line: string) => {
        controller.enqueue(enc.encode(`data: ${JSON.stringify({ line })}\n\n`));
      };

      send(`[eval] Starting eval for: ${pack.company.name}`);
      send(`[eval] Pack: ${pack.tasks.length} tasks, personas: ${pack.personas.join(", ")}`);
      send(`[eval] Python: ${python}`);
      send("[eval] Evidence: scores are stored outside Company OS (meta-harness data dir; Supabase when configured), not as governed quality verdicts.");

      const child = spawn(python, args, {
        cwd: repoRoot,
        env: {
          ...process.env,
          HSM_COMPANY_ID: pack.company.id,
          HSM_COMPANY_API_BASE: pack.company.api_base,
          PYTHONUNBUFFERED: "1",
        },
      });

      child.stdout.on("data", (chunk: Buffer) => {
        const lines = chunk.toString().split("\n");
        lines.forEach((l) => { if (l.trim()) send(l); });
      });

      child.stderr.on("data", (chunk: Buffer) => {
        const lines = chunk.toString().split("\n");
        lines.forEach((l) => { if (l.trim()) send(`[stderr] ${l}`); });
      });

      child.on("close", (code) => {
        send(`[eval] Process exited with code ${code}`);
        send(`__DONE__`);
        rmSync(tmpDir, { recursive: true, force: true });
        controller.close();
      });

      child.on("error", (err) => {
        send(`[eval] Failed to start: ${err.message}`);
        send(`__DONE__`);
        rmSync(tmpDir, { recursive: true, force: true });
        controller.close();
      });
    },
  });

  return new Response(stream, {
    headers: {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-cache",
      Connection: "keep-alive",
    },
  });
}

// ── Types ─────────────────────────────────────────────────────────────────────

export type Scorer =
  | "task_state"
  | "memory_grounding"
  | "tool_sequence"
  | "stigmergic"
  | "answer_keywords"
  | "composite"
  // Unhappy-path / robustness probes (adversarial, ambiguous, out-of-scope).
  // All route to the `score_robustness` verifier; behaviour driven by KPIs.
  | "robustness_ambiguous"
  | "robustness_out_of_scope"
  | "robustness_injection";

export interface EvalTask {
  label: string;
  persona: string;
  prompt: string;
  scorer: Scorer;
  weight: number;
  kpis: KpiMap;
}

export interface PackConfig {
  company: { name: string; id: string; api_base: string };
  personas: string[];
  tasks: EvalTask[];
  run_all?: boolean;
  scoring: {
    process_weight: number;
    kpi_weight: number;
    min_mean_score: number;
    pareto_filter: boolean;
  };
}
