// Conformance with the one OptChat schema (docs/company-os/optchat.v1.json).
import { describe, expect, it } from "vitest";
import contract from "../../../docs/company-os/optchat.v1.json";
import { DEFAULT_MEMORY_CONFIG, KINDS, OPTCHAT_ALGORITHM, UNBUILT_PLACEHOLDER } from "../src/optchat/memory.ts";

describe("OptChat contract", () => {
  it("uses the contract's algorithm, kinds, limits and placeholder", () => {
    expect(OPTCHAT_ALGORITHM).toBe(contract.algorithm);
    expect([...KINDS]).toEqual(contract.kinds);
    expect(DEFAULT_MEMORY_CONFIG.node).toBe(contract.limits.node_bytes);
    expect(DEFAULT_MEMORY_CONFIG.view).toBe(contract.limits.view_bytes);
    expect(DEFAULT_MEMORY_CONFIG.cap).toBe(contract.limits.message_cap_chars);
    expect(UNBUILT_PLACEHOLDER).toBe(contract.unbuilt_placeholder);
  });

  it("projects world events under the contract's key", () => {
    expect(contract.external_projection.world.key).toBe("world:<company_world_events.id>");
  });
});
