import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { buildNode, pump, type Summarize } from "../src/optchat/compactor.ts";
import { DEFAULT_MEMORY_CONFIG, type MemoryConfig, OptChatMemory, partCount, partStart, utf8Bytes } from "../src/optchat/memory.ts";

const CONFIG: MemoryConfig = { ...DEFAULT_MEMORY_CONFIG, node: 64, view: 400, tries: 3 };

/** Deterministic stand-in for the compactor model: a short line naming what it covers. */
const summarize: Summarize = async ({ turns }) => {
  const last = turns[turns.length - 1]!.text;
  const body = last.slice(last.lastIndexOf("bytes:\n") + 7);
  const lines = body.split("\n");
  if (last.includes("Merge these two lines")) return `m(${lines[0]!.slice(0, 14)}|${lines[1]!.slice(0, 14)})`;
  return `s(${body.slice(0, 30)})`;
};

async function withMemory<T>(fn: (memory: OptChatMemory, sql: SqlStorage) => T | Promise<T>, config = CONFIG): Promise<T> {
  const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(`memory-${crypto.randomUUID()}`));
  return runInDurableObject(stub, (_instance, state) => fn(new OptChatMemory(state.storage.sql, config), state.storage.sql));
}

function long(i: number): string {
  return `message ${i} `.padEnd(200, "x");
}

/** The view always tiles [0, T): contiguous, no gaps, no overlaps, aligned binary parts. */
function expectTiling(memory: OptChatMemory): void {
  let next = 0;
  for (const part of memory.view()) {
    expect(partStart(part), "view parts must be contiguous").toBe(next);
    expect(partStart(part) % partCount(part), "parts are aligned binary nodes").toBe(0);
    next = partStart(part) + partCount(part);
  }
  expect(next, "view must cover every message").toBe(memory.count());
}

describe("OptChat log", () => {
  it("is dense and append-only in the database itself", async () => {
    await withMemory((memory, sql) => {
      memory.append("user", "hello", "k0");
      memory.append("talk", "hi", "k1");
      expect(() => sql.exec("UPDATE optchat_messages SET text = 'x' WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("DELETE FROM optchat_messages WHERE i = 0")).toThrow(/append-only/);
      expect(() => sql.exec("INSERT INTO optchat_messages (i, kind, text, size, date, source_key) VALUES (5, 'user', 'x', 1, 'd', 'k5')")).toThrow(/dense/);
      expect(memory.append("user", "hello again", "k0")).toEqual({ i: 0, duplicate: true });
      expect(memory.count()).toBe(2);
    });
  });

  it("keeps short messages verbatim as free level-0 lines and caps tool results", async () => {
    await withMemory((memory) => {
      memory.append("user", "ship it on friday", "a");
      expect(memory.node(0, 0)).toMatchObject({ text: "user: ship it on friday", free: true });
      memory.append("echo", "y".repeat(50_000), "b");
      const echo = memory.message(1)!;
      expect(echo.text.length).toBeLessThanOrEqual(DEFAULT_MEMORY_CONFIG.cap + 100);
      expect(echo.text).toContain("characters cut");
      expect(memory.node(0, 1), "a long message waits for the compactor").toBeUndefined();
      expect(memory.render()).toContain("1+1|(not summarized yet: zoom it)");
    });
  });

  it("tree nodes are immutable and need their sources", async () => {
    await withMemory((memory, sql) => {
      memory.append("user", "a", "a");
      expect(() => sql.exec("UPDATE optchat_nodes SET text = 'x'")).toThrow(/immutable/);
      expect(() => sql.exec("DELETE FROM optchat_nodes")).toThrow(/immutable/);
      expect(() =>
        sql.exec(
          "INSERT INTO optchat_nodes (level, idx, start_i, end_i, text, size, source_digest, algorithm_version, free, tries, created_at) VALUES (1, 0, 0, 2, 'x', 1, '', 'v', 0, 0, 'd')",
        ),
      ).toThrow(/sources/);
    });
  });
});

describe("OptChat compactor and view", () => {
  it("compresses level 0 strictly in order: only the first unbuilt message may start", async () => {
    await withMemory((memory) => {
      for (let i = 0; i < 4; i++) memory.append("tool", long(i), `k${i}`);
      expect(memory.startable(new Set(), 8)).toEqual([{ level: 0, idx: 0 }]);
    });
  });

  it("keeps the view tiled, within budget and never split, and every message reachable by zoom", async () => {
    await withMemory(async (memory) => {
      let previous = memory.view();
      for (let i = 0; i < 40; i++) {
        memory.append(i % 3 === 0 ? "user" : "tool", i % 2 === 0 ? `short ${i}` : long(i), `k${i}`);
        await pump(memory, summarize, { agentName: "Pi" });
        expectTiling(memory);
        expect(memory.settled()).toBe(true);
        expect(memory.viewBytes(), "a settled view fits its budget").toBeLessThanOrEqual(CONFIG.view);
        // Never split: every earlier part lies inside one current part.
        const current = memory.view();
        for (const old of previous) {
          expect(current.some((part) => partStart(part) <= partStart(old) && partStart(old) + partCount(old) <= partStart(part) + partCount(part))).toBe(true);
        }
        previous = current;
      }
      expect(memory.view().length, "older history is coarser than recent history").toBeLessThan(40);
      expect(memory.view().some((part) => part.level > 1)).toBe(true);

      // Nothing is dropped: zooming down from the view reaches every message verbatim.
      const reached = new Map<number, string>();
      const open = (id: number, n: number) => {
        if (n === 1) {
          reached.set(id, memory.zoom(id, 1));
          return;
        }
        const lines = memory.zoom(id, n).split("\n");
        expect(lines).toHaveLength(2);
        for (const line of lines) {
          const [range] = line.split("|");
          const [start, count] = range!.split("+").map(Number);
          open(start!, count!);
        }
      };
      for (const part of memory.view()) open(partStart(part), partCount(part));
      expect(reached.size).toBe(40);
      for (let i = 0; i < 40; i++) expect(reached.get(i)).toBe(`${i}+0|${memory.message(i)!.kind}: ${memory.message(i)!.text}`);
      expect(memory.zoom(3, 2)).toBe("No line 3+2.");
      expect(memory.zoom(0, 64)).toBe("No line 0+64.");
    });
  });

  it("enforces the byte limit by feedback and keeps the shortest try", async () => {
    await withMemory(async (memory) => {
      memory.append("tool", long(0), "k0");
      const seen: number[] = [];
      const stubborn: Summarize = async ({ turns }) => {
        seen.push(turns.length);
        if (turns.length > 1) expect(turns[turns.length - 1]!.text).toMatch(/^That line is \d+ bytes; the limit is 64/);
        return "z".repeat(100 - turns.length * 5);
      };
      await buildNode(memory, { level: 0, idx: 0 }, stubborn, "Pi");
      expect(seen).toEqual([1, 3, 5]);
      const node = memory.node(0, 0)!;
      expect(node.tries).toBe(3);
      expect(node.text).toBe("z".repeat(75));
      expect(utf8Bytes(node.text)).toBeGreaterThan(CONFIG.node);
    });
  });

  it("gives the compactor the view as context and no ids", async () => {
    await withMemory(async (memory) => {
      memory.append("user", "the budget is 4000", "k0");
      memory.append("tool", long(1), "k1");
      let prompt = "";
      await buildNode(memory, { level: 0, idx: 1 }, async ({ turns }) => {
        prompt = turns[0]!.text;
        return "s";
      }, "Pi");
      expect(prompt).toContain("<chat>\nuser: the budget is 4000\n</chat>");
      expect(prompt).not.toMatch(/\d+\+\d+\|/);
      expect(prompt).toContain("Compress this message into one line of at most 64 bytes:\ntool: message 1");
    });
  });

  it("records a failing node once, skips it, and builds it on retry", async () => {
    await withMemory(async (memory) => {
      memory.append("tool", long(0), "k0");
      const reports: unknown[] = [];
      const failing: Summarize = async () => {
        throw new Error("provider down");
      };
      let result = await pump(memory, failing, { agentName: "Pi", report: (e) => reports.push(e) });
      expect(result.failed).toHaveLength(1);
      result = await pump(memory, failing, { agentName: "Pi", report: (e) => reports.push(e) });
      expect(reports, "only the first failure of a node is reported").toHaveLength(1);
      expect(memory.failures()).toEqual([{ level: 0, idx: 0, error: "provider down", attempts: 2 }]);
      await pump(memory, summarize, { agentName: "Pi" });
      expect(memory.settled()).toBe(true);
      expect(memory.failures()).toEqual([]);
    });
  });
});
