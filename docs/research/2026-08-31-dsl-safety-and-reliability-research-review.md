# Research-backed controls for executable DSLs

Date: 2026-08-31  
Scope: SQL, HTML/CSS, Make/CMake, Terraform/HCL, Kubernetes YAML, and GraphQL, mapped to the repository-wide DSL audit completed on the same date.

## Evidence boundary

This note distinguishes three kinds of evidence:

- **Empirical or formal research** reports measurements, attacks, analyses, or a formal model. It can justify a design direction, but does not by itself define a product requirement.
- **Normative specifications and first-party platform contracts** define required or supported behavior. They are the authority for details such as GraphQL partial errors, PostgreSQL read-only transactions, CSP, SRI, and Kubernetes admission.
- **Repository application** is the engineering conclusion for this codebase. Where Make/CMake, Terraform, Kubernetes, or GraphQL documents are absent, the recommendation is prospective rather than proof of a current syntax defect.

The common result is: **parse into a typed representation, validate semantics before execution, enforce authority again at the executor, bound resource use independently, and preserve enough provenance to reproduce the result.** Text search, escaping functions used across contexts, and “read-only” labels are not equivalent controls.

## SQL

Halfond and Orso's AMNESIA work combines static identification of legitimate query structures with runtime monitoring of queries before database execution [1]. The durable lesson is structural: compare parsed query shape at the trust boundary instead of searching raw text for suspicious substrings. This supports parameterized queries for data values and a real dialect parser for any user-authored query feature.

The database must still enforce capability and resource limits. PostgreSQL defines `READ ONLY` transactions as rejecting DML and DDL classes, subject to documented exceptions, and separately provides `statement_timeout` [2, 3]. A row limit is a result-size control, not an execution-cost control; read-only queries can still consume CPU, memory, locks, and time.

Repository application:

1. Remove or strongly govern the legacy `/query` path in [`src/main.rs`](../../src/main.rs) and [`src/database.rs`](../../src/database.rs). Enforce authentication, a least-privilege read-only database role, a read-only transaction, one parsed statement, a statement timeout, and cancellation.
2. Replace the lexical `" limit "` check and post-`fetch_all` truncation in [`src/company_os/schema_catalog.rs`](../../src/company_os/schema_catalog.rs). Parse the outer query, impose a database-side bound, and stream at most `limit + 1` rows.
3. Replace or explicitly demote [`src/harness/sql_parser.rs`](../../src/harness/sql_parser.rs). Its current substring parser should not make AST, join, projection, or lineage claims. Use a maintained parser configured for the actual dialect, followed by deny tests for mutating CTEs, functions with side effects, comments, nested limits, multi-statements, and semicolon handling.
4. Treat parser validation, database authority, timeout/cancellation, and bounded fetching as independent layers; none substitutes for the others.

## HTML and CSS

Weinberger et al. show that XSS sanitization is context-sensitive: HTML text, HTML attributes, URLs, CSS, and JavaScript strings need different handling, and framework sanitizers fail when they cannot determine the eventual context [4]. The practical conclusion is to avoid string construction across language boundaries. Build DOM nodes, put untrusted text in `textContent`, and attach behavior with `addEventListener`; do not interpolate data into inline handlers or assign it to `innerHTML`.

CSP was designed as a second containment layer rather than a replacement for output safety [5]. A large empirical study by Weichselbaum et al. found host allowlist policies frequently bypassable and recommended nonce- or hash-based “strict CSP” patterns [6]. The W3C SRI recommendation lets a browser verify that a fetched script matches an expected digest [7]. Therefore a high-authority page should self-host pinned scripts where possible, use SRI for unavoidable cross-origin assets, remove inline script and event handlers, and deploy a nonce/hash-based CSP without `unsafe-inline`.

Accessibility is normative rather than an inference from security papers. WCAG 2.2 requires keyboard focus to be visible and adds a focus-appearance criterion concerning size and contrast [8]. A mere color shift after removing the native outline is not a robust focus indicator.

Repository application:

1. In [`web_interface/viz/index.html`](../../web_interface/viz/index.html), replace single-quoted inline handler interpolation with DOM construction and registered listeners. Escaping one more character would remain fragile because the underlying context mixing is the defect.
2. In [`web_interface/static/chat.html`](../../web_interface/static/chat.html), render messages as text or pass explicitly supported markup through a well-maintained, allowlist-based sanitizer.
3. Self-host or integrity-pin the studio's CDN libraries and introduce a strict CSP. Roll it out in report-only mode first, measure violations, then enforce it.
4. Restore a clearly visible `:focus-visible` treatment in the kanban stylesheet and test keyboard navigation, forced colors, reduced motion, and contrast. Avoid broad `transition: all` declarations because they animate unintended properties and complicate reduced-motion behavior.

## Make/CMake and build DSLs

Mokhov, Mitchell, and Peyton Jones model build systems by separating dependency discovery, scheduling, and rebuilding [9]. Their analysis makes accurate dependencies—not the syntax of a particular Makefile—the core correctness condition. Undeclared file, environment, network, clock, or toolchain inputs make incremental builds unsound.

Lamb and Zacchiroli define reproducible builds as independently producing bit-for-bit identical outputs from the same source and discuss their value for connecting reviewed source to distributed binaries [10]. Nix's purely functional deployment model similarly isolates declared inputs to prevent hidden environmental dependencies [11]. These results recommend hermetic execution, pinned toolchains and dependencies, normalized time/path/locale inputs, content-addressed caches, and independent rebuild comparison.

No Makefile or CMake file currently exists in the audited repository. If either DSL is added:

1. Prefer target-scoped inputs, outputs, include paths, compile definitions, and dependencies over global mutable configuration.
2. Make generated files explicit outputs, declare generator/tool versions, and keep network access out of ordinary build actions.
3. Pin the compiler/toolchain and dependency graph; record the exact container or environment used for releases.
4. Add clean-build, incremental-build, parallel-build, and double-build reproducibility tests. A successful single local build is weak evidence.

## Terraform/HCL and Kubernetes YAML

Rahman, Mahdavi-Hezaveh, and Williams' mapping study treats infrastructure as code as a software-engineering discipline with testing, maintainability, and security concerns [12]. Rahman, Parnin, and Williams then operationalize recurring security smells in IaC scripts, including hard-coded secrets, suspicious comments, weak cryptography, permissive access, and insecure transport [13]. The implication is to subject infrastructure definitions to the same typed validation, review, test, and provenance expectations as application code.

For Terraform, first-party guidance provides `terraform fmt`, `terraform validate`, speculative plans, provider version constraints, and the dependency lock file [14]. Validation alone checks syntax and internal consistency; the reviewed plan is the semantic artifact. State and plan files may contain sensitive values even when marked sensitive in configuration, so they require encrypted, access-controlled storage and must not enter logs or source control.

For Kubernetes, the API server and its OpenAPI schema—not generic YAML parsing—define validity. Server-side dry-run exercises defaulting and admission without persistence; ValidatingAdmissionPolicy and admission webhooks enforce organization policy [15]. Pod Security Standards define Baseline and Restricted profiles [16]. Resource requests/limits and immutable image digests address scheduling/resource isolation and release provenance, respectively [17].

No Terraform/HCL or Kubernetes manifests currently exist here; the AWS document is a preparation contract, not executable provisioning. Recommended admission gate when these surfaces appear:

1. Parse YAML with duplicate-key rejection, then validate rendered objects against the target cluster version using server-side dry-run.
2. Enforce policy for least privilege, Pod Security Restricted where feasible, non-root execution, read-only root filesystems, capability drops, seccomp, network policy, resource requests/limits, approved registries, and digest-pinned images.
3. For Terraform, run formatting, validation, policy checks, secret scanning, and a reviewed speculative plan with pinned providers. Protect remote state with encryption, access control, versioning, and locking.
4. Test final rendered artifacts, not only templates. Helm/Kustomize generation can create risks absent from source fragments.
5. Extend [`src/company_os/review_manifest.rs`](../../src/company_os/review_manifest.rs) so CMake, Terraform, Kubernetes/Helm/Kustomize, and GraphQL files receive the same sensitive-path review treatment as migrations and Dockerfiles.

## GraphQL

The GraphQL specification requires an executable document to be parsed and validated against a schema before execution. Its response model explicitly permits both partial `data` and an `errors` list when field errors occur [18]. Dropping `errors` while returning partial data therefore discards semantically significant information; callers cannot distinguish complete from degraded results.

Hartig and Pérez give GraphQL a formal syntax, semantics, and complexity analysis, reinforcing that GraphQL is a typed query language rather than arbitrary JSON over HTTP [19]. Cha et al. demonstrate a linear-time static analysis that produces actionable upper bounds on query response cost while accounting for common GraphQL conventions [20]. Cost analysis should happen before resolver work, but it should be paired with runtime timeouts, concurrency limits, resolver/data-loader budgets, pagination ceilings, and telemetry because static size bounds do not capture every backend cost.

Wittern et al.'s empirical study of public GraphQL schemas provides evidence that schemas are substantial evolving API artifacts rather than incidental configuration [21]. Schema changes therefore need compatibility review, operation validation, ownership, and versioned evidence.

Repository application:

1. Do not advertise or ingest GraphQL as executable until [`src/company_os/tool_catalog.rs`](../../src/company_os/tool_catalog.rs) has a distinct GraphQL runtime. In the interim, reject the source kind explicitly instead of creating tools that fail at invocation.
2. The runtime should parse and validate operations against a pinned schema, allow only the intended operation type, coerce variables through declared input types, and keep credentials out of operation text and logs.
3. Preserve both `data` and sanitized `errors` in [`scripts/lib/hsm_intel_context.py`](../../scripts/lib/hsm_intel_context.py); expose an explicit complete/partial/failed status.
4. Enforce static depth, breadth, alias, pagination, and estimated-cost budgets before execution, plus runtime deadlines and cancellation. Prefer persisted or allowlisted operations for high-authority integrations.
5. Treat introspection, schema acquisition, schema version, operation hash, variables hash, policy decision, cost estimate, execution duration, and partial-error status as auditable provenance.

## Recommended order

1. **Immediate:** close the legacy SQL capability gap; stop buffering unbounded query results; remove HTML/JavaScript context mixing; stop silently discarding GraphQL partial errors.
2. **Next:** establish strict CSP/SRI, replace the heuristic SQL parser, and make GraphQL support truthful—either a typed runtime with cost admission or an explicit unsupported refusal.
3. **Before new DSL adoption:** add sensitive-path classification and CI gates for Make/CMake, Terraform, Kubernetes/Helm/Kustomize, and GraphQL.
4. **Release discipline:** pin images and toolchains, retain reviewed plans and operation/schema hashes, and add independent reproducibility checks.

## References

1. W. G. J. Halfond and A. Orso, “Preventing SQL injection attacks using AMNESIA,” *ICSE 2006*. [doi:10.1145/1134285.1134416](https://doi.org/10.1145/1134285.1134416).
2. PostgreSQL Global Development Group, [`SET TRANSACTION`](https://www.postgresql.org/docs/current/sql-set-transaction.html).
3. PostgreSQL Global Development Group, [`statement_timeout`](https://www.postgresql.org/docs/current/runtime-config-client.html#GUC-STATEMENT-TIMEOUT).
4. J. Weinberger et al., “A Systematic Analysis of XSS Sanitization in Web Application Frameworks,” *ESORICS 2011*. [doi:10.1007/978-3-642-23822-2_9](https://doi.org/10.1007/978-3-642-23822-2_9).
5. S. Stamm, B. Sterne, and G. Markham, “Reining in the Web with Content Security Policy,” *WWW 2010*. [doi:10.1145/1772690.1772784](https://doi.org/10.1145/1772690.1772784).
6. L. Weichselbaum et al., “CSP Is Dead, Long Live CSP!,” *ACM CCS 2016*. [doi:10.1145/2976749.2978363](https://doi.org/10.1145/2976749.2978363).
7. W3C, [Subresource Integrity](https://www.w3.org/TR/SRI/), Recommendation.
8. W3C, [Web Content Accessibility Guidelines (WCAG) 2.2](https://www.w3.org/TR/WCAG22/), Recommendation.
9. A. Mokhov, N. Mitchell, and S. Peyton Jones, “Build Systems à la Carte,” *PACMPL 2 (ICFP), 2018*. [doi:10.1145/3236774](https://doi.org/10.1145/3236774).
10. C. Lamb and S. Zacchiroli, “Reproducible Builds: Increasing the Integrity of Software Supply Chains,” *IEEE Software*, 2022. [doi:10.1109/MS.2021.3073045](https://doi.org/10.1109/MS.2021.3073045); [arXiv:2104.06020v1](https://arxiv.org/abs/2104.06020v1).
11. E. Dolstra, M. de Jonge, and E. Visser, “Nix: A Safe and Policy-Free System for Software Deployment,” *LISA 2004*. [USENIX paper](https://www.usenix.org/legacy/events/lisa04/tech/full_papers/dolstra/dolstra.pdf).
12. A. Rahman, R. Mahdavi-Hezaveh, and L. Williams, “A Systematic Mapping Study of Infrastructure as Code Research,” *Information and Software Technology* 108, 2019. [doi:10.1016/j.infsof.2018.12.004](https://doi.org/10.1016/j.infsof.2018.12.004).
13. A. Rahman, C. Parnin, and L. Williams, “The Seven Sins: Security Smells in Infrastructure as Code Scripts,” *ICSE 2019*. [doi:10.1109/ICSE.2019.00033](https://doi.org/10.1109/ICSE.2019.00033).
14. HashiCorp, [`terraform validate`](https://developer.hashicorp.com/terraform/cli/commands/validate), [dependency lock file](https://developer.hashicorp.com/terraform/language/files/dependency-lock), and [provider version constraints](https://developer.hashicorp.com/terraform/language/providers/requirements#best-practices-for-provider-versions).
15. Kubernetes, [Server-Side Dry-Run](https://kubernetes.io/docs/reference/using-api/api-concepts/#dry-run) and [Validating Admission Policy](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/).
16. Kubernetes, [Pod Security Standards](https://kubernetes.io/docs/concepts/security/pod-security-standards/).
17. Kubernetes, [Resource Management for Pods and Containers](https://kubernetes.io/docs/concepts/configuration/manage-resources-containers/) and [Images](https://kubernetes.io/docs/concepts/containers/images/).
18. GraphQL Foundation, [GraphQL Specification, October 2021](https://spec.graphql.org/October2021/), especially Validation, Executing Requests, and Response Format.
19. O. Hartig and J. Pérez, “Semantics and Complexity of GraphQL,” *WWW 2018*. [doi:10.1145/3178876.3186014](https://doi.org/10.1145/3178876.3186014).
20. A. Cha et al., “A Principled Approach to GraphQL Query Cost Analysis,” *ESEC/FSE 2020*. [doi:10.1145/3368089.3409670](https://doi.org/10.1145/3368089.3409670); [arXiv:2009.05632v1](https://arxiv.org/abs/2009.05632v1).
21. E. Wittern et al., “An Empirical Study of GraphQL Schemas,” *Service-Oriented Computing, 2019*. [doi:10.1007/978-3-030-33702-5_1](https://doi.org/10.1007/978-3-030-33702-5_1).

## Verification limits

Paper identities and publication metadata were cross-checked through Crossref; available abstracts were checked through arXiv or publisher/project pages. Semantic Scholar returned HTTP 429 during the cross-check, so no claim depends on it. This is a literature synthesis, not a new empirical evaluation. It does not change source code and does not claim that absent Make/CMake, Terraform, Kubernetes, or GraphQL documents were syntax-validated.
