// Source-matching rules shared by the runtime inventory contract and the
// binary-catalog tests, kept in one module so every consumer keys and scans
// sources the same way.

import { basename, relative, sep } from "node:path";

/**
 * Catalog key for a Cargo bin target.
 *
 * A bin in a `src/bin/` directory keeps its file name, which Cargo already
 * makes unique per package and the A8 catalog has always used. Every other bin
 * target (a crate's `src/main.rs`, a `[[bin]] path` elsewhere) is keyed by its
 * repository-relative path, so nine crates each shipping `main.rs` stay
 * distinct entries instead of colliding on a basename.
 */
export function binaryCatalogKey(srcPath, repositoryRoot) {
  const path = relative(repositoryRoot, srcPath).split(sep).join("/");
  const parts = path.split("/");
  return parts.at(-2) === "bin" && parts.at(-3) === "src" ? basename(path) : path;
}

/**
 * Drop whole-line `//` comments (including `///` and `//!` docs) from Rust
 * source before a forbidden-token scan, so prose such as "the Company OS
 * Postgres ledger" cannot read as coupling. Only whole lines are removed: a
 * trailing comment after code is kept, so code on that line is never hidden.
 */
export function stripRustLineComments(source) {
  return source
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("//"))
    .join("\n");
}
