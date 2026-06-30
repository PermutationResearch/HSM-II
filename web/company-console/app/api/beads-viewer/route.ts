import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";

import { NextResponse } from "next/server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COMMAND_TIMEOUT_MS = 5_000;
const MAX_OUTPUT_BYTES = 768 * 1024;
const MAX_ERROR_CHARS = 2_000;
const REPUTATION_TIMEOUT_MS = 2_000;
const MAX_REPUTATION_CANDIDATES = 12;

type JsonCommandResult = {
  ok: boolean;
  command: string;
  duration_ms: number;
  status?: number | null;
  data?: unknown;
  error?: string;
  stderr?: string;
  raw?: string;
};

type ReputationSnapshot = {
  query: string;
  available: boolean;
  score: number | null;
  verdict: string;
  reasons: string[];
  route: "ready" | "review" | "approval";
  error?: string;
};

type BeadCandidate = {
  id: string;
  title?: string;
};

function repoRootFromCwd(): string {
  const cwd = process.cwd();
  if (existsSync(resolve(cwd, ".beads")) || existsSync(resolve(cwd, "scripts", "company-os-up.sh"))) {
    return cwd;
  }

  const parent = resolve(cwd, "..", "..");
  if (existsSync(resolve(parent, ".beads")) || existsSync(resolve(parent, "scripts", "company-os-up.sh"))) {
    return parent;
  }

  return cwd;
}

function truncate(value: string, maxChars = MAX_ERROR_CHARS): string {
  return value.length > maxChars ? `${value.slice(0, maxChars)}...` : value;
}

function parseJsonCommand(command: string, args: string[], cwd: string): JsonCommandResult {
  const started = Date.now();
  const display = [command, ...args].join(" ");
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: MAX_OUTPUT_BYTES,
    timeout: COMMAND_TIMEOUT_MS,
  });
  const duration_ms = Date.now() - started;
  const stdout = result.stdout ?? "";
  const stderr = result.stderr ?? "";

  if (result.error) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: result.status,
      error: result.error.message,
      stderr: truncate(stderr),
    };
  }

  if (result.status !== 0) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: result.status,
      error: `command exited with status ${result.status}`,
      stderr: truncate(stderr),
      raw: truncate(stdout),
    };
  }

  try {
    return {
      ok: true,
      command: display,
      duration_ms,
      status: result.status,
      data: stdout.trim() ? JSON.parse(stdout) : null,
      stderr: stderr.trim() ? truncate(stderr) : undefined,
    };
  } catch (error) {
    return {
      ok: false,
      command: display,
      duration_ms,
      status: result.status,
      error: error instanceof Error ? error.message : "failed to parse JSON output",
      stderr: truncate(stderr),
      raw: truncate(stdout),
    };
  }
}

function reputationBaseUrl(): string {
  return (process.env.HSM_REPUTATION_API_URL ?? process.env.HSM_SENTINEL_REPUTATION_URL ?? "http://127.0.0.1:8091").replace(/\/+$/, "");
}

function scoreFromPayload(payload: unknown): number | null {
  if (!payload || typeof payload !== "object") return null;
  const obj = payload as Record<string, unknown>;
  for (const key of ["score", "reputation", "confidence", "trust_score"]) {
    const value = obj[key];
    if (typeof value === "number" && Number.isFinite(value)) return Math.max(0, Math.min(1, value));
  }
  for (const key of ["reputation", "trust"]) {
    const nested = obj[key];
    if (nested && typeof nested === "object") {
      const value = (nested as Record<string, unknown>).score;
      if (typeof value === "number" && Number.isFinite(value)) return Math.max(0, Math.min(1, value));
    }
  }
  return null;
}

function routeForReputation(score: number | null, verdict: string): ReputationSnapshot["route"] {
  const normalized = verdict.toLowerCase();
  if (score != null && score < 0.4) return "approval";
  if (["blocked", "untrusted", "risky", "low"].includes(normalized)) return "approval";
  if (score != null && score < 0.7) return "review";
  return "ready";
}

function collectBeadCandidates(value: unknown, out = new Map<string, BeadCandidate>()): Map<string, BeadCandidate> {
  if (!value || out.size >= MAX_REPUTATION_CANDIDATES) return out;
  if (Array.isArray(value)) {
    for (const item of value) collectBeadCandidates(item, out);
    return out;
  }
  if (typeof value !== "object") return out;
  const obj = value as Record<string, unknown>;
  const id = typeof obj.id === "string" ? obj.id : typeof obj.bead === "string" ? obj.bead : undefined;
  if (id && !out.has(id)) {
    out.set(id, {
      id,
      title: typeof obj.title === "string" ? obj.title : typeof obj.summary === "string" ? obj.summary : undefined,
    });
  }
  for (const nested of Object.values(obj)) collectBeadCandidates(nested, out);
  return out;
}

async function queryReputation(candidate: BeadCandidate): Promise<ReputationSnapshot> {
  const query = `bead:${candidate.id}${candidate.title ? ` title:${candidate.title}` : ""}`;
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), REPUTATION_TIMEOUT_MS);
  try {
    const url = new URL(`${reputationBaseUrl()}/reputation`);
    url.searchParams.set("query", query);
    const res = await fetch(url, { cache: "no-store", signal: ctrl.signal });
    const payload = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    const score = scoreFromPayload(payload);
    const verdict = typeof payload.verdict === "string" ? payload.verdict : res.ok ? "unknown" : `http_${res.status}`;
    const reasons = Array.isArray(payload.reasons) ? payload.reasons.filter((r): r is string => typeof r === "string") : [];
    return {
      query,
      available: res.ok,
      score,
      verdict,
      reasons,
      route: routeForReputation(score, verdict),
      error: res.ok ? undefined : `reputation-api HTTP ${res.status}`,
    };
  } catch (error) {
    const message = error instanceof Error ? error.message : "reputation unavailable";
    return {
      query,
      available: false,
      score: null,
      verdict: "unavailable",
      reasons: [],
      route: "review",
      error: message,
    };
  } finally {
    clearTimeout(timer);
  }
}

/** GET /api/beads-viewer - bounded local Beads / beads_viewer robot snapshot. */
export async function GET() {
  const cwd = repoRootFromCwd();
  const commands = {
    ready: parseJsonCommand("br", ["ready", "--json"], cwd),
    next: parseJsonCommand("bv", ["-robot-next"], cwd),
    triage: parseJsonCommand("bv", ["-robot-triage"], cwd),
    graph: parseJsonCommand("bv", ["-robot-graph"], cwd),
    metrics: parseJsonCommand("bv", ["-robot-metrics"], cwd),
  };
  const candidates = Array.from(
    collectBeadCandidates(commands.next.data, collectBeadCandidates(commands.triage.data, collectBeadCandidates(commands.ready.data))).values(),
  ).slice(0, MAX_REPUTATION_CANDIDATES);
  const reputationEntries = await Promise.all(candidates.map(queryReputation));
  const reputation = Object.fromEntries(candidates.map((candidate, index) => [candidate.id, reputationEntries[index]]));
  const reputationRouting = {
    approval: candidates.filter((candidate) => reputation[candidate.id]?.route === "approval").map((candidate) => candidate.id),
    review: candidates.filter((candidate) => reputation[candidate.id]?.route === "review").map((candidate) => candidate.id),
    ready: candidates.filter((candidate) => reputation[candidate.id]?.route === "ready").map((candidate) => candidate.id),
  };

  return NextResponse.json(
    {
      schema: "company_os.beads_viewer.workspace.v1",
      generated_at: new Date().toISOString(),
      cwd,
      commands,
      reputation,
      reputation_routing: reputationRouting,
    },
    {
      headers: { "Cache-Control": "no-store" },
    },
  );
}
