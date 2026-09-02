# Governed workspace clone policy

Company OS workspace cloning is owned by `company_os::vcs_broker`. The older
`company_os::cow_workspace` compatibility API is deprecated and does not select
a native CoW backend.

## Backend and containment policy

The broker always records the backend that actually materialized the clone:

1. On macOS, each regular file is cloned with `fclonefileat(2)` through the
   broker's bounded, validated traversal.
2. On Linux, each regular file is reflinked with `FICLONE` through the same
   traversal.
3. If the native primitive reports an unsupported filesystem or a cross-device
   clone, the partial probe is removed and the complete tree is materialized by
   the verified recursive-copy fallback.

Directories are recreated with broker-private modes. Relative symlinks are
copied only when their lexical target remains inside the content root. Absolute
or escaping symlinks, forbidden `.git`/`.jj` metadata, unsupported file types,
and trees over the broker's entry or byte budgets are refused. Source hard-link
aliases are intentionally materialized as independent destination files so one
agent write cannot mutate another path through a shared inode.

The backend receipt slugs remain `apple_clonefile`, `linux_reflink`, and
`recursive_copy` for ledger compatibility.

## Publication and reconciliation

Clone content is materialized under a private `.clone-*` direct child of the
publication directory. The broker verifies the staged digest, rechecks that the
parent digest did not move during traversal, synchronizes the tree, and then
publishes with a kernel-atomic, no-replace rename:

- macOS: `renameatx_np(RENAME_EXCL)`
- Linux: `renameat2(RENAME_NOREPLACE)`

Reconciliation remains explicit and compare-and-swap guarded. It stages the
clone, verifies both expected digests, and atomically exchanges it with the
parent using `RENAME_SWAP` on macOS or `RENAME_EXCHANGE` on Linux. CoW isolates
writes; it does not merge divergent agent changes.

## Capacity safeguard

The broker checks filesystem free space before materialization and again before
publication. `HSM_VCS_CLONE_MIN_FREE_BYTES` configures the low-water floor in
bytes; the default is 268,435,456 bytes (256 MiB). Invalid values fail closed.

This is an admission safeguard, not a reservation or an `ENOSPC` guarantee.
Native clones initially share blocks, but later agent writes require real free
blocks. Operators should set the floor from workload measurements, disk size,
concurrency, and expected divergence, and separately monitor live free space.

## Representative benchmark

Run:

```bash
cargo run --bin hsm_workspace_clone_bench
```

The deterministic fixture contains 2,000 small files, 32 one-MiB files, an
executable, nested directories, and a contained symlink. It compares native
auto-probing with forced recursive copy, mutates about one percent of files,
verifies source isolation, and emits JSON with backend, clone/mutation/cleanup
latencies, logical bytes, and free-space deltas.

The benchmark intentionally has no timing pass/fail threshold. Track results
over repeated realistic runs and filesystems: the Btrfs evaluation by Rodeh,
Bacik, and Mason ([DOI 10.1145/2501620.2501623](https://doi.org/10.1145/2501620.2501623))
documents fragmentation and performance tradeoffs around snapshot-heavy
workloads that a microbenchmark cannot rule out.
