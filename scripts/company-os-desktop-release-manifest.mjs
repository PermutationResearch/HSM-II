#!/usr/bin/env node

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";

const SCHEMA = "hsm.company_os.desktop_release_manifest.v1";

function parseArgs(argv) {
  const options = {};
  const accepted = new Set(["--candidate-evidence", "--lifecycle", "--sbom", "--source-manifest", "--output"]);
  for (let index = 0; index < argv.length; index += 1) {
    const key = argv[index];
    if (!accepted.has(key)) throw new Error(`unknown option: ${key}`);
    const value = argv[++index];
    if (!value) throw new Error(`${key} requires a value`);
    options[key.slice(2).replaceAll("-", "_")] = value;
  }
  for (const key of ["candidate_evidence", "lifecycle", "sbom", "source_manifest", "output"]) {
    if (!options[key]) throw new Error(`--${key.replaceAll("_", "-")} is required`);
  }
  return options;
}

function readJson(path, label) {
  try { return JSON.parse(readFileSync(path, "utf8")); }
  catch (error) { throw new Error(`${label} is invalid JSON: ${error.message}`); }
}

function digest(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function evidenceFile(path) {
  return { file: basename(path), bytes: statSync(path).size, sha256: digest(path) };
}

export function buildDesktopReleaseManifest(options) {
  const candidatePath = resolve(options.candidate_evidence);
  const lifecyclePath = resolve(options.lifecycle);
  const sbomPath = resolve(options.sbom);
  const sourcePath = resolve(options.source_manifest);
  const candidate = readJson(candidatePath, "candidate evidence");
  const lifecycle = readJson(lifecyclePath, "lifecycle evidence");
  const sbom = readJson(sbomPath, "SBOM");
  const source = readJson(sourcePath, "source manifest");
  if (candidate.schema !== "hsm.company_os.desktop_arm64_release_candidate.v1" || candidate.ok !== true) {
    throw new Error("candidate evidence is not a verified desktop arm64 candidate");
  }
  if (lifecycle.schema !== "hsm.company_os.desktop_lifecycle_evidence.v1" || lifecycle.status !== "passed") {
    throw new Error("lifecycle evidence is not passed");
  }
  if (sbom.bomFormat !== "CycloneDX" || sbom.specVersion !== "1.5") throw new Error("SBOM is not CycloneDX 1.5");
  if (source.schema !== "hsm.company_os.release_manifest.v1" || !/^sha256:[0-9a-f]{64}$/.test(source?.source?.tree_digest ?? "")) {
    throw new Error("source manifest is missing a valid tree digest");
  }
  for (const repository of ["root", "desktop"]) {
    if (!/^[0-9a-f]{40}$/.test(source?.source?.[repository]?.commit ?? "")) {
      throw new Error(`source manifest is missing the ${repository} commit`);
    }
  }
  for (const workspace of ["root", "desktop"]) {
    if (!/^sha256:[0-9a-f]{64}$/.test(source?.contracts?.cargo_locks?.[workspace]?.sha256 ?? "")) {
      throw new Error(`source manifest is missing the ${workspace} Cargo.lock digest`);
    }
  }
  const candidateDigest = candidate?.artifacts?.dmg?.sha256;
  if (!/^[0-9a-f]{64}$/.test(candidateDigest ?? "")) throw new Error("candidate DMG digest is invalid");
  if (lifecycle?.candidate?.sha256 !== candidateDigest) throw new Error("lifecycle evidence belongs to a different DMG");
  const phases = lifecycle.phases?.map((phase) => phase.name) ?? [];
  for (const phase of ["clean_install", "launch", "proof_receipt", "restart", "provider_failure", "provider_recovery", "upgrade", "rollback", "uninstall", "purge_uninstall"]) {
    if (!phases.includes(phase)) throw new Error(`lifecycle evidence is missing ${phase}`);
  }
  if (typeof candidate.verified_at !== "string" || Number.isNaN(Date.parse(candidate.verified_at))) {
    throw new Error("candidate evidence is missing its frozen verification timestamp");
  }
  const upgrade = lifecycle.phases.find((phase) => phase.name === "upgrade");
  const rollback = lifecycle.phases.find((phase) => phase.name === "rollback");
  if (!String(upgrade?.details?.version ?? "").trim() || !String(rollback?.details?.version ?? "").trim()) {
    throw new Error("lifecycle evidence is missing upgrade or rollback version evidence");
  }
  return {
    schema: SCHEMA,
    product: "Company OS Desktop",
    version: candidate.version,
    platform: candidate.platform,
    minimumMacOS: "11.0",
    candidateId: lifecycle.candidateId,
    status: "verified-not-published",
    createdAt: candidate.verified_at,
    source: {
      treeDigest: source.source.tree_digest,
      repositories: {
        root: source.source.root.commit,
        desktop: source.source.desktop.commit,
      },
      lockfiles: source.contracts.cargo_locks,
      manifest: evidenceFile(sourcePath),
    },
    signing: {
      teamId: candidate.team_id,
      developerId: true,
      notarized: true,
      stapled: true,
    },
    artifacts: candidate.artifacts,
    evidence: {
      candidate: evidenceFile(candidatePath),
      lifecycle: evidenceFile(lifecyclePath),
      sbom: evidenceFile(sbomPath),
    },
    rollback: {
      candidateVersion: upgrade.details.version,
      predecessorVersion: rollback.details.version,
    },
    publication: { published: false, channel: null, url: null },
  };
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const output = resolve(options.output);
  const manifest = buildDesktopReleaseManifest(options);
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, `${JSON.stringify(manifest, null, 2)}\n`, { mode: 0o644 });
  process.stdout.write(`${output}\n`);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try { main(); } catch (error) {
    process.stderr.write(`desktop release manifest: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
