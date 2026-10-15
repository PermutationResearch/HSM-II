// Conformance with the one OptChat schema (docs/company-os/optchat.v1.json)
// and its behavioural fixture (docs/company-os/optchat.v1.conformance.json),
// which is generated from the reference port in services/companyos-durable.
import { env } from "cloudflare:workers";
import { runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import contract from "../../../docs/company-os/optchat.v1.json";
import fixture from "../../../docs/company-os/optchat.v1.conformance.json";
import {
  DEFAULT_MEMORY_CONFIG,
  KINDS,
  mostDuePair,
  OPTCHAT_ALGORITHM,
  OptChatMemory,
  UNBUILT_PLACEHOLDER,
} from "../src/optchat/memory.ts";

type Step = {
  readonly append?: { readonly kind: string; readonly text: string };
  readonly build?: readonly [number, number, string];
  readonly view: readonly (readonly [number, number])[];
  readonly bytes: number;
  readonly target: number | null;
};

async function withMemory<T>(config: typeof DEFAULT_MEMORY_CONFIG, fn: (memory: OptChatMemory) => T | Promise<T>): Promise<T> {
  const stub = env.PI_AGENT.get(env.PI_AGENT.idFromName(`contract-${crypto.randomUUID()}`));
  return runInDurableObject(stub, (_instance, state) => fn(new OptChatMemory(state.storage.sql, config)));
}

describe("OptChat contract", () => {
  it("uses the contract's algorithm, kinds, limits and placeholder", () => {
    expect(OPTCHAT_ALGORITHM).toBe(contract.algorithm);
    expect([...KINDS]).toEqual(contract.kinds);
    expect(DEFAULT_MEMORY_CONFIG.node).toBe(contract.limits.node_bytes);
    expect(DEFAULT_MEMORY_CONFIG.view).toBe(contract.limits.view_bytes);
    expect(DEFAULT_MEMORY_CONFIG.cap).toBe(contract.limits.message_cap_chars);
    expect(UNBUILT_PLACEHOLDER).toBe(contract.unbuilt_placeholder);
  });

  it("projects a world event once, under the contract's key", async () => {
    expect(contract.external_projection.world.key).toBe("world:<company_world_events.id>");
    await withMemory(DEFAULT_MEMORY_CONFIG, (memory) => {
      const event = { id: "e-1", kind: "accepted", name: "invoice-total", created_at: "2026-10-07T00:00:00Z" };
      expect(memory.projectWorldEvents([event, event])).toEqual({ appended: 1, skipped: 1 });
      expect(memory.hasSource(contract.external_projection.world.key.replace("<company_world_events.id>", event.id))).toBe(true);
      expect(memory.message(0)).toMatchObject({ kind: "world", date: "2026-10-07T00:00:00.000Z" });
    });
  });

  it("caps every kind at the contract's message cap", async () => {
    await withMemory(DEFAULT_MEMORY_CONFIG, (memory) => {
      for (const [n, kind] of (["user", "talk", "tool", "echo", "note"] as const).entries()) {
        memory.append(kind, "z".repeat(contract.limits.message_cap_chars + 1_000), `cap-${n}`);
        expect(memory.message(n)!.text.length, kind).toBeLessThanOrEqual(contract.limits.message_cap_chars);
      }
    });
  });
});

describe("OptChat behavioural conformance", () => {
  it("ranks pairs as the reference does", () => {
    expect(fixture.ranking.length).toBeGreaterThan(0);
    for (const { name, total, view, expected } of fixture.ranking) {
      const parts = view.map(([level, idx]) => ({ level: level!, idx: idx! }));
      expect(mostDuePair(parts, total, () => true), name).toBe(expected);
    }
  });

  it("replays the reference scenario: view, rendered bytes and batch target after every step", async () => {
    const { limits, steps } = fixture.scenario as unknown as { limits: { node_bytes: number; view_bytes: number }; steps: Step[] };
    await withMemory({ ...DEFAULT_MEMORY_CONFIG, node: limits.node_bytes, view: limits.view_bytes }, async (memory) => {
      let appended = 0;
      for (const [n, step] of steps.entries()) {
        if (step.append) memory.append(step.append.kind as (typeof KINDS)[number], step.append.text, `scenario-${appended++}`);
        else if (step.build) await memory.putNode(step.build[0], step.build[1], step.build[2], { free: false, tries: 1 });
        const where = `step ${n}: ${JSON.stringify(step.append ?? step.build)}`;
        expect(memory.view().map(({ level, idx }) => [level, idx]), where).toEqual(step.view);
        expect(memory.viewBytes(), where).toBe(step.bytes);
        expect(new TextEncoder().encode(memory.render()).length, `${where}: render size`).toBe(step.bytes);
        expect(memory.viewTarget() ?? null, where).toBe(step.target);
      }
    });
  });
});
