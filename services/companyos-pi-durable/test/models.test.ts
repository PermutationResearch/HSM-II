import { afterEach, describe, expect, it, vi } from "vitest";
import { createModelPlane, summarizerFor } from "../src/models.ts";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("model provider seam", () => {
  it("requires an explicit provider and model", () => {
    expect(() => createModelPlane({})).toThrow(/MODEL_PROVIDER and MODEL_ID/);
    expect(() => createModelPlane({ MODEL_PROVIDER: "openai-ish", MODEL_ID: "x" })).toThrow(/unsupported MODEL_PROVIDER/);
    expect(() => createModelPlane({ MODEL_PROVIDER: "anthropic", MODEL_ID: "claude-unknown-9" })).toThrow(/unknown Anthropic model/);
  });

  it("calls Anthropic with the key from the Worker secret and nothing else from env", async () => {
    const seen: { url: string; headers: Record<string, string>; body: string }[] = [];
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const request = new Request(input as RequestInfo, init);
      const headers: Record<string, string> = {};
      request.headers.forEach((value, key) => {
        headers[key] = value;
      });
      seen.push({ url: request.url, headers, body: await request.text() });
      return Response.json({ type: "error", error: { type: "authentication_error", message: "invalid x-api-key" } }, { status: 401 });
    });
    const plane = createModelPlane({
      MODEL_PROVIDER: "anthropic",
      MODEL_ID: "claude-opus-5-5",
      COMPACTOR_MODEL_ID: "claude-sonnet-5-5",
      ANTHROPIC_API_KEY: "sk-ant-test-secret",
      OPERATOR_TOKEN: "operator-secret-must-not-leak",
    });
    expect(plane.agentModel).toEqual({ provider: "anthropic", modelId: "claude-opus-5-5" });
    await expect(summarizerFor(plane)({ system: "s", turns: [{ role: "user", text: "compress me" }] })).rejects.toThrow(/compactor model failed/);
    expect(seen.length).toBeGreaterThan(0);
    expect(new URL(seen[0]!.url).origin).toBe("https://api.anthropic.com");
    expect(seen[0]!.headers["x-api-key"]).toBe("sk-ant-test-secret");
    expect(JSON.parse(seen[0]!.body)).toMatchObject({ model: "claude-sonnet-5-5" });
    expect(JSON.stringify(seen)).not.toContain("operator-secret-must-not-leak");
  });
});
