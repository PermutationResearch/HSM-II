import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";

const script = resolve(import.meta.dirname, "validate-sensitive-dsls.mjs");

function write(root, path, contents) {
  const target = join(root, path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, contents, "utf8");
}

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "sensitive-dsls-"));
  const bin = join(root, "bin");
  const log = join(root, "validator.log");
  mkdirSync(bin);
  const fake = `#!/bin/sh
name="$(basename "$0")"
printf '%s %s\n' "$name" "$*" >> "$DSL_VALIDATOR_LOG"
case "$name $*" in
  "helm template "*|"kustomize build "*) printf 'apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: %s\n' "$name" ;;
  "kubeconform "*" -") cat >> "$DSL_VALIDATOR_LOG" || exit 1 ;;
esac
exit 0
`;
  for (const name of [
    "checkmake",
    "cmake-lint",
    "terraform",
    "helm",
    "kustomize",
    "kubeconform",
    "hsm-graphql-validate",
  ]) {
    const target = join(bin, name);
    writeFileSync(target, fake, "utf8");
    chmodSync(target, 0o755);
  }
  write(
    root,
    "config.json",
    JSON.stringify({
      version: 1,
      graphql: { mappings: [{ schema: "api/schema.graphqls", documents: ["api/*.graphql"] }] },
      kubernetes: {
        version: "1.31.2",
        schemaLocation: "https://schemas.invalid/{{.ResourceKind}}.json",
      },
    }),
  );
  return { root, bin, log };
}

test("dispatcher invokes real validator boundaries for every supported DSL", () => {
  const { root, bin, log } = fixture();
  const files = [
    "Makefile",
    "cmake/CMakeLists.txt",
    "infra/main.tf",
    "api/schema.graphqls",
    "api/query.graphql",
    "chart/Chart.yaml",
    "chart/templates/deployment.yaml",
    "overlay/kustomization.yaml",
    "overlay/deployment.yaml",
    "raw-service.yaml",
  ];
  write(root, "Makefile", "all:\n\t@true\n");
  write(root, "cmake/CMakeLists.txt", "cmake_minimum_required(VERSION 3.20)\n");
  write(root, "infra/main.tf", 'terraform { required_version = ">= 1.9" }\n');
  write(root, "api/schema.graphqls", "type Query { ok: Boolean! }\n");
  write(root, "api/query.graphql", "query Check { ok }\n");
  write(root, "chart/Chart.yaml", "apiVersion: v2\nname: checked\nversion: 0.1.0\n");
  write(root, "chart/templates/deployment.yaml", "apiVersion: apps/v1\nkind: Deployment\n");
  write(root, "overlay/kustomization.yaml", "resources:\n  - deployment.yaml\n");
  write(root, "overlay/deployment.yaml", "apiVersion: apps/v1\nkind: Deployment\n");
  write(root, "raw-service.yaml", "apiVersion: v1\nkind: Service\n");

  const result = spawnSync(
    process.execPath,
    [script, "--root", root, "--config", "config.json", ...files],
    {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}:${process.env.PATH ?? ""}`, DSL_VALIDATOR_LOG: log },
    },
  );
  assert.equal(result.status, 0, result.stderr);
  const calls = readFileSync(log, "utf8");
  for (const expected of [
    "checkmake Makefile",
    "cmake-lint cmake/CMakeLists.txt",
    "terraform fmt -check -recursive .",
    "terraform init -backend=false -input=false -no-color",
    "terraform validate -no-color",
    "hsm-graphql-validate schema api/schema.graphqls",
    "hsm-graphql-validate document api/schema.graphqls api/query.graphql",
    "helm lint",
    "helm template",
    "kustomize build",
    "kubeconform -strict -summary",
    "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: helm\n",
    "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: kustomize\n",
  ])
    assert.ok(calls.includes(expected), `missing validator call: ${expected}\n${calls}`);
});

test("GraphQL documents without an explicit schema mapping fail closed", () => {
  const { root, bin, log } = fixture();
  write(
    root,
    "config.json",
    JSON.stringify({ version: 1, graphql: { mappings: [] }, kubernetes: {} }),
  );
  write(root, "query.graphql", "query Check { ok }\n");
  const result = spawnSync(
    process.execPath,
    [script, "--root", root, "--config", "config.json", "query.graphql"],
    {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}:${process.env.PATH ?? ""}`, DSL_VALIDATOR_LOG: log },
    },
  );
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /has no schema mapping/);
});

test("a recognized DSL fails when its validator is absent", () => {
  const { root } = fixture();
  write(root, "Makefile", "all:\n\t@true\n");
  const result = spawnSync(
    process.execPath,
    [script, "--root", root, "--config", "config.json", "Makefile"],
    {
      encoding: "utf8",
      env: { ...process.env, PATH: join(root, "empty-bin") },
    },
  );
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /required validator 'checkmake' is not installed/);
});
