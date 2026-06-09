import { asObject } from "@/app/lib/runtime-contract";

export type RunOutputCompressionBadge = "raw_available" | "compressed" | "compression_failed";

export type CompressedRunOutput = {
  eventSeq: number | null;
  command: string;
  summarizer: string;
  rawOutput: string;
  compactOutput: string;
  rawAvailable: boolean;
  compressed: boolean;
  compressionFailed: boolean;
  badges: RunOutputCompressionBadge[];
};

type OutputEvent = {
  event_seq?: number;
  tool_name?: string | null;
  payload?: Record<string, unknown> | null;
};

type CommandSummarizer = {
  name: string;
  pattern: RegExp;
  summarize: (rawOutput: string) => string;
};

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function commandFromPayload(payload: Record<string, unknown>, fallback: string | null): string {
  return text(payload.command) ?? text(payload.cmd) ?? text(payload.args) ?? fallback ?? "command";
}

function rawOutputFromPayload(payload: Record<string, unknown>): string | null {
  const rawOutput = text(payload.raw_output) ?? text(payload.rawOutput);
  if (rawOutput) return rawOutput;
  const stdout = text(payload.stdout);
  const stderr = text(payload.stderr);
  return [stdout, stderr].filter((item): item is string => !!item).join("\n") || null;
}

function firstLines(rawOutput: string, limit: number): string {
  return rawOutput.split(/\r?\n/).filter(Boolean).slice(0, limit).join("\n");
}

function summarizeGitStatus(rawOutput: string): string {
  const lines = rawOutput.split(/\r?\n/).filter(Boolean);
  const changed = lines.filter((line) => /^[ MADRCU?!]{1,2}\s+/.test(line)).slice(0, 8);
  if (changed.length === 0) return firstLines(rawOutput, 8) || "git status reported no changed files.";
  return changed.join("\n");
}

function summarizeGitDiff(rawOutput: string): string {
  const lines = rawOutput.split(/\r?\n/);
  const headers = lines.filter((line) => line.startsWith("diff --git ") || line.startsWith("@@")).slice(0, 12);
  return headers.join("\n") || firstLines(rawOutput, 12);
}

function summarizeTestOutput(rawOutput: string): string {
  const lines = rawOutput.split(/\r?\n/).filter(Boolean);
  const signal = lines.filter((line) => /fail|pass|error|panic|test result|tests?/i.test(line)).slice(-12);
  return signal.join("\n") || firstLines(rawOutput, 12);
}

function summarizeRg(rawOutput: string): string {
  const lines = rawOutput.split(/\r?\n/).filter(Boolean);
  const count = lines.length;
  const shown = lines.slice(0, 10).join("\n");
  return count > 10 ? `${shown}\n... ${count - 10} more rg match${count - 10 === 1 ? "" : "es"}` : shown;
}

function summarizeCurl(rawOutput: string): string {
  const lines = rawOutput.split(/\r?\n/).filter(Boolean);
  const status = lines.find((line) => /^HTTP\/\d/.test(line));
  const errors = lines.filter((line) => /error|failed|timeout|could not/i.test(line)).slice(0, 5);
  return [status, ...errors, ...lines.slice(0, status ? 4 : 8)].filter((line): line is string => !!line).join("\n");
}

const COMMAND_SUMMARIZERS: CommandSummarizer[] = [
  { name: "git status", pattern: /\bgit\s+status\b/, summarize: summarizeGitStatus },
  { name: "git diff", pattern: /\bgit\s+diff\b/, summarize: summarizeGitDiff },
  { name: "npm test", pattern: /\bnpm\s+(run\s+)?test\b/, summarize: summarizeTestOutput },
  { name: "cargo test", pattern: /\bcargo\s+test\b/, summarize: summarizeTestOutput },
  { name: "rg", pattern: /(^|\s)rg(\s|$)/, summarize: summarizeRg },
  { name: "curl", pattern: /(^|\s)curl(\s|$)/, summarize: summarizeCurl },
];

function summarizerFor(command: string): CommandSummarizer {
  return COMMAND_SUMMARIZERS.find((summarizer) => summarizer.pattern.test(command)) ?? {
    name: "generic",
    pattern: /.*/,
    summarize: (rawOutput) => firstLines(rawOutput, 12),
  };
}

export const RunOutputCompressor = {
  fromEvents(events: OutputEvent[]): CompressedRunOutput[] {
    return events.flatMap((event): CompressedRunOutput[] => {
      const payload = asObject(event.payload) ?? {};
      const rawOutput = rawOutputFromPayload(payload);
      if (!rawOutput) return [];

      const command = commandFromPayload(payload, text(event.tool_name));
      const summarizer = summarizerFor(command);
      try {
        const compactOutput = summarizer.summarize(rawOutput).trim() || rawOutput;
        const compressed = compactOutput.length < rawOutput.length;
        return [
          {
            eventSeq: typeof event.event_seq === "number" ? event.event_seq : null,
            command,
            summarizer: summarizer.name,
            rawOutput,
            compactOutput,
            rawAvailable: true,
            compressed,
            compressionFailed: false,
            badges: compressed ? ["raw_available", "compressed"] : ["raw_available"],
          },
        ];
      } catch {
        return [
          {
            eventSeq: typeof event.event_seq === "number" ? event.event_seq : null,
            command,
            summarizer: summarizer.name,
            rawOutput,
            compactOutput: `Compression failed; showing raw output\n${rawOutput}`,
            rawAvailable: true,
            compressed: false,
            compressionFailed: true,
            badges: ["raw_available", "compression_failed"],
          },
        ];
      }
    });
  },
};
