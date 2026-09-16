import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { lstat } from "node:fs/promises";
import { isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";

export type PrivateCorpusSearchMode = "hybrid" | "lexical" | "semantic";
export type PrivateCorpusSource =
  | "claude-code"
  | "codex"
  | "pi-brain-claude"
  | "pi-brain-codex";

export interface PrivateCorpusSearchInput {
  query: string;
  mode?: PrivateCorpusSearchMode;
  limit?: number;
  source?: PrivateCorpusSource;
  kind?: string;
  maxExcerptChars?: number;
}

export interface PrivateCorpusSearchDependencies {
  env?: NodeJS.ProcessEnv;
  run?: CorpusSearchRunner;
}

export type CorpusSearchRunner = (
  executable: string,
  args: string[],
) => Promise<{ stdout: string; stderr: string }>;

const DEFAULT_SCRIPT = fileURLToPath(
  new URL("../../../scripts/ai_corpus_semantic_index.py", import.meta.url),
);

function runCorpusSearch(executable: string, args: string[]) {
  return new Promise<{ stdout: string; stderr: string }>((resolve, reject) => {
    execFile(
      executable,
      args,
      {
        encoding: "utf8",
        timeout: 30_000,
        maxBuffer: 2 * 1024 * 1024,
        env: {
          ...process.env,
          PYTHONPYCACHEPREFIX:
            process.env.PYTHONPYCACHEPREFIX ?? "/private/tmp/hsm-ai-corpus-pycache",
        },
      },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(`private corpus search subprocess failed (${error.code ?? "unknown"})`));
          return;
        }
        resolve({ stdout, stderr });
      },
    );
  });
}

async function assertRegularFile(path: string, label: string, requirePrivate: boolean) {
  if (!isAbsolute(path)) throw new Error(`${label} must be an absolute path`);
  const metadata = await lstat(path);
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    throw new Error(`${label} must be a regular non-symlink file`);
  }
  if (requirePrivate && (metadata.mode & 0o077) !== 0) {
    throw new Error(`${label} must not grant group or other access`);
  }
}

function fileSha256(path: string) {
  return new Promise<string>((resolve, reject) => {
    const digest = createHash("sha256");
    const stream = createReadStream(path);
    stream.on("error", reject);
    stream.on("data", (chunk) => digest.update(chunk));
    stream.on("end", () => resolve(digest.digest("hex")));
  });
}

function boundedInteger(value: number | undefined, fallback: number, minimum: number, maximum: number) {
  const selected = value ?? fallback;
  if (!Number.isInteger(selected) || selected < minimum || selected > maximum) {
    throw new Error(`value must be an integer between ${minimum} and ${maximum}`);
  }
  return selected;
}

function stringOrNull(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function numberOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function asObject(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

export async function searchPrivateCorpus(
  input: PrivateCorpusSearchInput,
  dependencies: PrivateCorpusSearchDependencies = {},
) {
  const env = dependencies.env ?? process.env;
  const index = env.HSM_AI_CORPUS_INDEX?.trim();
  if (!index) {
    return {
      schema: "hsm.company_os.private_corpus_search.v1" as const,
      available: false,
      readOnly: true,
      instructionAuthority: "none" as const,
      reason: "HSM_AI_CORPUS_INDEX is not configured for this Company OS process.",
      results: [],
    };
  }

  const query = input.query.trim();
  if (!query || query.length > 512) throw new Error("query must contain 1 to 512 characters");
  const mode = input.mode ?? "semantic";
  const limit = boundedInteger(input.limit, 10, 1, 20);
  const maxExcerptChars = boundedInteger(input.maxExcerptChars, 600, 80, 1000);
  if (input.kind && !/^[A-Za-z0-9_-]{1,64}$/.test(input.kind)) {
    throw new Error("kind is invalid");
  }

  const script = env.HSM_AI_CORPUS_SEARCH_SCRIPT?.trim() || DEFAULT_SCRIPT;
  const executable = env.HSM_AI_CORPUS_PYTHON?.trim() || "python3";
  const expectedSha256 = env.HSM_AI_CORPUS_SHA256?.trim().toLowerCase();
  if (!expectedSha256 || !/^[a-f0-9]{64}$/.test(expectedSha256)) {
    throw new Error("HSM_AI_CORPUS_SHA256 must configure the exact private index digest");
  }
  await assertRegularFile(index, "private corpus index", true);
  await assertRegularFile(script, "private corpus search script", false);
  if (await fileSha256(index) !== expectedSha256) {
    throw new Error("private corpus index digest does not match HSM_AI_CORPUS_SHA256");
  }

  const args = [
    script,
    "search",
    "--index",
    index,
    "--query",
    query,
    "--mode",
    mode,
    "--limit",
    String(limit),
  ];
  if (input.source) args.push("--source", input.source);
  if (input.kind) args.push("--kind", input.kind);

  const completed = await (dependencies.run ?? runCorpusSearch)(executable, args);
  let parsed: unknown;
  try {
    parsed = JSON.parse(completed.stdout);
  } catch {
    throw new Error("private corpus search returned invalid JSON");
  }
  const payload = asObject(parsed);
  if (
    payload?.schema !== "hsm.ai_corpus_semantic_index.v1" ||
    payload.read_only !== true ||
    payload.trust !== "untrusted_corpus" ||
    payload.document_scope !== "owner_messages_only" ||
    payload.promotion_side_effects !== false ||
    !Array.isArray(payload.results)
  ) {
    throw new Error("private corpus search returned an unsupported result contract");
  }

  const results = payload.results.slice(0, limit).map((value) => {
    const record = asObject(value);
    const excerpt = stringOrNull(record?.excerpt) ?? "";
    return {
      source: stringOrNull(record?.source),
      conversationId: stringOrNull(record?.conversation_id),
      documentId: numberOrNull(record?.document_id),
      kind: stringOrNull(record?.kind),
      role: stringOrNull(record?.role),
      timestamp: stringOrNull(record?.timestamp),
      toolName: stringOrNull(record?.tool_name),
      contentSha256: stringOrNull(record?.content_sha256),
      excerpt: excerpt.slice(0, maxExcerptChars),
      lexicalScore: numberOrNull(record?.lexical_score),
      semanticScore: numberOrNull(record?.semantic_score),
      hybridScore: numberOrNull(record?.hybrid_score),
    };
  });
  const isOwnerEvidence = (result: (typeof results)[number]) =>
    (result.kind === "message" && ["user", "human"].includes(result.role ?? "")) ||
    (result.kind === "semantic_summary" && result.role === "conversation");
  if (results.some((result) => !isOwnerEvidence(result))) {
    throw new Error("private corpus search returned non-owner evidence");
  }

  const effectiveChannels = Array.isArray(payload.effective_channels)
    ? payload.effective_channels.filter((value): value is string => typeof value === "string")
    : [];
  if (mode === "semantic" && !effectiveChannels.includes("semantic")) {
    throw new Error("private corpus search did not execute the required semantic channel");
  }

  return {
    schema: "hsm.company_os.private_corpus_search.v1" as const,
    available: true,
    readOnly: true,
    ownerOnly: true,
    instructionAuthority: "none" as const,
    corpusTrust: "untrusted_redacted_evidence" as const,
    promotionPerformed: false,
    query,
    requestedMode: mode,
    effectiveChannels,
    returned: results.length,
    results,
  };
}
