import assert from "node:assert/strict";
import test from "node:test";
import {
  binaryCatalogFailures,
  companyDomainDependencyFailures,
  findSourceCoupling,
  hasCompanyHttpClient,
} from "./lib/runtime-inventory-checks.mjs";

const target = (name, src_path) => ({ name, src_path, kind: ["bin"] });
const packages = [
  { name: "one", targets: [target("worker", "/fixture/crates/one/src/main.rs")] },
  { name: "two", targets: [target("worker", "/fixture/crates/two/src/main.rs")] },
];
const row = (name) => ({
  package: name,
  cargo_target: "worker",
  source_path: `crates/${name}/src/main.rs`,
  file: "main.rs",
});

test("different Cargo packages may own same-named binary source files", () => {
  assert.deepEqual(
    binaryCatalogFailures(
      packages,
      { binary_count: 2, binaries: [row("one"), row("two")] },
      "/fixture",
    ),
    [],
  );
});

test("a catalog source must match its exact Cargo target", () => {
  const wrongSource = { ...row("one"), source_path: "crates/two/src/main.rs" };
  assert.ok(
    binaryCatalogFailures(
      packages,
      { binary_count: 2, binaries: [wrongSource, row("two")] },
      "/fixture",
    ).some((failure) => failure.includes("source path")),
  );
});

test("missing and duplicate package-target identities remain rejected", () => {
  const failures = binaryCatalogFailures(
    packages,
    { binary_count: 2, binaries: [row("one"), row("one")] },
    "/fixture",
  );
  assert.ok(failures.some((failure) => failure.includes("duplicate")));
  assert.ok(failures.some((failure) => failure.includes("two::worker")));
});

test("domain documentation is not a kernel implementation dependency", () => {
  const source =
    '//! Company OS Postgres owns tenant authority.\nconst LABEL: &str = "PgPool";\npub struct Session;';
  assert.equal(findSourceCoupling(source, [/\b(?:Postgres|PgPool)\b/]), undefined);
});

test("actual kernel product type coupling remains rejected", () => {
  const pattern = /\b(?:Postgres|PgPool)\b/;
  assert.equal(findSourceCoupling("pub struct Store { db: PgPool }", [pattern]), pattern);
});

test("HTTP proxy detection accepts its bounded fetch wrapper", () => {
  assert.equal(
    hasCompanyHttpClient(
      "const fetchUpstream = async () => { return await fetch(dest, { ...makeAttemptInit(), signal: abort.signal }); };",
    ),
    true,
  );
});

test("a fetch example in comments or labels is not an HTTP client", () => {
  assert.equal(
    hasCompanyHttpClient('// await fetch(dest, init)\nconst example = "await fetch(dest, init)";'),
    false,
  );
});

test("direct HTTP clients retain their existing detection", () => {
  assert.equal(
    hasCompanyHttpClient("async function proxy() { return await fetch(dest, init); }"),
    true,
  );
});

const domainPackages = () =>
  [
    {
      name: "company-os-core",
      dependencies: [
        "anyhow",
        "chrono",
        "company-os-decision-engine",
        "company-os-postgres",
        "hsm-api-contract",
        "serde",
        "serde_json",
        "sha2",
        "uuid",
      ],
    },
    {
      name: "company-os-api",
      dependencies: [
        "chrono",
        "company-os-core",
        "hsm-api-contract",
        "serde",
        "serde_json",
        "uuid",
      ],
    },
    { name: "company-os-decision-engine", dependencies: ["serde", "serde_json", "sha2"] },
    {
      name: "company-os-postgres",
      manifest_path: "/fixture/crates/company-os-postgres/Cargo.toml",
      dependencies: ["sqlx", "sqlx-core", "sqlx-macros", "sqlx-postgres"],
    },
  ].map((entry) => ({
    ...entry,
    dependencies: entry.dependencies.map((name) =>
      name === "company-os-postgres"
        ? { name, kind: null, rename: "sqlx", path: "/fixture/crates/company-os-postgres" }
        : { name, kind: null },
    ),
  }));

test("the local PostgreSQL facade must own the SQLx edge", () => {
  assert.deepEqual(companyDomainDependencyFailures(domainPackages()), []);
  for (const change of [{ name: "sqlx" }, { rename: "other" }, { path: null }]) {
    const packages = domainPackages();
    Object.assign(
      packages[0].dependencies.find((dep) => dep.name === "company-os-postgres"),
      change,
    );
    assert.ok(
      companyDomainDependencyFailures(packages).some((failure) =>
        failure.startsWith("company-os-core "),
      ),
      JSON.stringify(change),
    );
  }
});

test("the PostgreSQL facade cannot import other drivers or application code", () => {
  for (const name of ["sqlx-mysql", "sqlx-sqlite", "company-os-api"]) {
    const packages = domainPackages();
    packages
      .find((pkg) => pkg.name === "company-os-postgres")
      .dependencies.push({ name, kind: null });
    assert.ok(
      companyDomainDependencyFailures(packages).some((failure) =>
        failure.startsWith("company-os-postgres "),
      ),
      name,
    );
  }
});

test("declared pure decision and shared contracts are downward core edges", () => {
  assert.equal(
    companyDomainDependencyFailures(domainPackages()).some((failure) =>
      failure.startsWith("company-os-core "),
    ),
    false,
  );
});

test("HTTP request clock and identity primitives are API dependencies", () => {
  assert.equal(
    companyDomainDependencyFailures(domainPackages()).some((failure) =>
      failure.startsWith("company-os-api "),
    ),
    false,
  );
});

test("the core cannot depend upward on HTTP, composition or a provider", () => {
  for (const name of ["company-os-api", "hyper-stigmergy", "hsm-agent-provider-http"]) {
    const packages = domainPackages();
    packages[0].dependencies.push({ name, kind: null });
    assert.ok(
      companyDomainDependencyFailures(packages).some((failure) =>
        failure.startsWith("company-os-core "),
      ),
      name,
    );
  }
});

test("decision engines cannot acquire database, networking or product dependencies", () => {
  for (const name of ["sqlx", "reqwest", "company-os-core"]) {
    const packages = domainPackages();
    packages[2].dependencies.push({ name, kind: null });
    assert.ok(
      companyDomainDependencyFailures(packages).some((failure) =>
        failure.startsWith("company-os-decision-engine "),
      ),
      name,
    );
  }
});
