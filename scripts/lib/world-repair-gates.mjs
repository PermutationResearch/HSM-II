export const WORLD_REPAIR_GATES = ["world_candidate_accepted", "world_regression_verified", "world_dependencies_verified", "world_completion_bound"];
function parse(result, label) {
  if (result.status !== 0) throw new Error(`${label} failed`);
  try { return JSON.parse(result.stdout); } catch { throw new Error(`${label} returned invalid JSON`); }
}
export function publishWorldRepairGates(config, evidence, command) {
  if (!/^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(evidence?.bead_id || "") || !Number.isSafeInteger(evidence.generation) || evidence.generation < 1 || !/^[a-f0-9]{64}$/.test(evidence.evidence_digest || "") || !Array.isArray(evidence.gates) || evidence.gates.length !== WORLD_REPAIR_GATES.length || WORLD_REPAIR_GATES.some((gate) => evidence.gates.filter((row) => row.gate === gate).length !== 1)) throw new Error("invalid exact world repair gate evidence");
  const read = () => parse(command(config, ["gate", "list", evidence.bead_id, "--robot", "--no-auto-import", "--no-auto-flush"]), "world repair gate readback");
  const initial = read();
  const transition = initial.gated_transitions?.find((row) => row.from === initial.current_status && row.to === "closed");
  if (!transition || WORLD_REPAIR_GATES.some((gate) => !transition.gates.some((row) => row.gate === gate))) throw new Error("world repair closure policy is missing required gates");
  for (const gate of evidence.gates) {
    if (!["pass", "fail"].includes(gate.status) || typeof gate.evidence !== "string" || !gate.evidence || gate.evidence.length > 512) throw new Error("invalid world repair gate verdict");
    const provider = "company-os-world-verifier";
    const note = JSON.stringify({ schema: "hsm.world_repair_gate.v1", generation: evidence.generation, evidence_digest: evidence.evidence_digest, evidence: gate.evidence });
    const before = read();
    const previous = (before.history || []).filter((row) => row.gate === gate.gate && row.to_status === "closed" && row.from_status === before.current_status).sort((a, b) => b.id - a.id)[0];
    const requirement = before.gated_transitions?.find((row) => row.from === before.current_status && row.to === "closed")?.gates.find((row) => row.gate === gate.gate);
    if (previous?.note === note && previous.provider === provider && previous.passed === (gate.status === "pass") && requirement?.satisfied === (gate.status === "pass")) continue;
    const recorded = command(config, ["gate", "report", evidence.bead_id, "--gate", gate.gate, "--provider", provider, "--status", gate.status, "--to", "closed", "--note", note, "--json"]);
    parse(recorded, "governed world repair gate report");
    const after = read();
    const latest = (after.history || []).filter((row) => row.gate === gate.gate && row.to_status === "closed" && row.from_status === after.current_status).sort((a, b) => b.id - a.id)[0];
    if (!latest || latest.note !== note || latest.provider !== provider || latest.passed !== (gate.status === "pass")) throw new Error("world repair gate publication ambiguous");
  }
  return { bead_id: evidence.bead_id, generation: evidence.generation, evidence_digest: evidence.evidence_digest, status: "observed" };
}
