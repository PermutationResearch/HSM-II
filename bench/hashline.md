# Hashline edit latency

On 2026-12-14, the in-memory work needed for workspace publication took
**87.03 ms per 381 edits** (91.13 ms on repeat). The same executable took
**133.21 ms** when asked for a fresh snapshot after every edit. Skipping that
unused result reduced elapsed time by **34.7%**. Both modes still create the
initial snapshot, validate the edit and return identical bytes and proofs.

Against the original 2,135.71 ms median, the full-snapshot workload improved
**16.0×**. For the subset of results consumed by the publisher, the cumulative
improvement was **23.4–24.5×** across two runs. The original API always
constructed the second snapshot. These are separate comparisons.

These results cover the hashline protocol used by
`src/company_os/workspace_hashline.rs`. A live request also pays for filesystem
access, leases, publication, database receipts, transport and possibly model
inference. Those costs are outside this measurement.

For [retained edit history](#retained-edit-history), the new opt-in API took
396–406 ms versus 869 ms for 4,572 edits, with 42% lower peak resident memory.
This separate measurement includes 12 successive edits per file.

## What ran

The request left the workload open. I used every directly tracked Rust file in
`src/company_os/` at `f61048e2fe67d555064a892fe6cfe7682fe8673d` (442,103 lines,
16,434,886 bytes). The corpus includes small modules and large handlers. This
gives each source file one edit per sweep, with no claim about live traffic.
Unrelated edits in the shared checkout were outside the inputs and crate.

The example preloads files and runs a single thread. Each timer starts before
`take_snapshot`, constructs a one-line insert before the middle line using its
real anchor, calls the selected edit API, and stops after dropping all results.
This includes path, digest, generation, fence and anchor checks, changed bytes,
proof, and, in full mode, a fresh snapshot. Files are never written. No state carries between
edits. CSV output, input reads, startup, compilation and the separate correctness
pass are outside the timers. A sweep is the sum of edit wall times. Each run
discards one complete warmup and retains 20 sweeps, including outliers.

The host was an Apple M4, 10 CPU cores, 16 GiB, macOS 26.5.1 (25F80), arm64.
Rust 1.99.0 (b940084d7, LLVM 23.1.1), locked dependencies, release profile
with symbols stripped, no native CPU overrides. No GPU. Builds used the
machine queue and a dedicated external target after the internal disk hit
the wrapper's free-space floor. No CPU pinning, frequency control or exclusive
host reservation was available. Timing and sampling runs were separate.
Two slow sweeps (3,027 and 2,834 ms) increased baseline dispersion. The
repeat of the saved binary is the stability check.

## Reproduction

Pin the corpus because the workspace publisher is itself a benchmark input.
Use the current example for both modes. For the original measurement, copy
`full_latency.rs` from the evidence archive to
`crates/hsm-hashline/examples/edit_latency.rs` in a clean checkout of the
baseline revision, along with `bench/hashline_stats.py`. This earlier driver
only calls the original API. Its timer includes the same request and result
destruction. Use Bash with the locked crates cached and a writable build volume.

```bash
set -eo pipefail
export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
test "$(rustc --version)" = 'rustc 1.99.0 (b940084d7 2026-09-28)'
export CARGO_TARGET_DIR=/Volumes/LaCie/CodexBuilds/hashline-01a27381
export TMPDIR="$CARGO_TARGET_DIR/tmp" RUSTC_WRAPPER='' CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER=''
rev=f61048e2fe67d555064a892fe6cfe7682fe8673d
p="$PWD/target/hashline-replay"
mkdir -p "$TMPDIR" "$p/frozen"
git archive "$rev" src/company_os | tar -x -C "$p/frozen"
git ls-tree -r --name-only "$rev" src/company_os | grep -E '^src/company_os/[^/]+[.]rs$' > "$p/paths"
bash scripts/build-queue.sh run -- cargo build --release --locked --offline -p hsm-hashline --example edit_latency
name=publication  # set to original for the baseline driver
cp "$CARGO_TARGET_DIR/release/examples/edit_latency" "$p/$name"
(
  cd "$p/frozen"
  "$p/$name" oracle < "$p/paths" | shasum -a 256 | tee "$p/$name.sha"
  grep -q '^1360ac7aac3f84c13758620a07455e463e837b2ce3d124c62fff01cf55e7af9d ' "$p/$name.sha"
  if [[ "$name" == publication ]]; then
    "$p/$name" 20 --publish < "$p/paths" > "$p/publication.csv"
  fi
  "$p/$name" 20 < "$p/paths" > "$p/$name-full.csv"
)
python3 bench/hashline_stats.py "$p/$name"*.csv
bash scripts/build-queue.sh run -- cargo test --offline --release --locked -p hsm-hashline
```

The oracle hashes the full Rust Debug representation of the initial snapshot,
result bytes, proof and new snapshot for each path in order. The hash above
is specific to this source set and toolchain. Recompute the baseline first
when either changes. All retained versions matched. The first byte-based
prototype grew by two bytes per collision instead of one. The oracle rejected
it before timing. A regression test observed eight hex digits instead of six.
A separate mutation replacing the extension loop with a single check produced
six instead of eight for a deeper collision. Both cases pass in the
40-test release suite before the shared-history addition, including the existing property and protocol tests.

## Measurement log

Each row builds on the previous kept change. Variance is population variance
of the 20 sweep times, in ms². The first exploratory run using the default
local build setup was 2,192 ms. All comparisons below use the same external
build configuration.

| Version                                     | Median ms | Variance ms² | Change in ms | Decision        |
| ------------------------------------------- | --------: | -----------: | -----------: | --------------- |
| Original                                    | 2,135.709 |   58,941.758 |              | Baseline        |
| Adjacent sorted prefixes                    | 1,328.690 |    1,427.962 |     −807.019 | Keep            |
| Direct lowercase hex digits                 |   440.045 |       14.324 |     −888.645 | Keep            |
| Binary digests, encode selected prefix only |   389.944 |        7.622 |      −50.101 | Keep            |
| Move line contents into snapshots           |   358.720 |       13.917 |      −31.224 | Keep            |
| Reuse original line count in proof          |   336.786 |        1.969 |      −21.934 | Keep            |
| One digest per distinct line per snapshot   |   302.156 |        7.606 |      −34.630 | Keep            |
| Try split_inclusive                         |   305.026 |        4.459 |       +2.870 | Revert, no gain |
| Software SHA repeat (final.csv)             |   297.091 |       19.171 |       −5.065 | Run variation   |
| Original binary repeated                    | 2,101.740 |    1,017.468 |              | Stability check |
| sha2 0.11 with ARM SHA                      |   146.246 |        0.251 |     −150.845 | Keep            |
| Try hashing all lines without the map       |   150.647 |        1.544 |       +4.401 | Revert          |
| Hardware repeat (accelerated.csv)           |   143.615 |        2.541 |       −2.631 | Run variation   |
| Paired original binary (paired.csv)         | 2,118.368 |    3,049.585 |              | Stability check |

Sorting already groups equal prefixes. After deduplication, the largest common
prefix of any distinct pair occurs between neighbors. The minimum length can
only increase, by at most 30 bytes total. That changes quadratic prefix searches
into a linear scan after sorting. Identical contents still get distinct line
numbers. Direct encoding removes 32 temporary formatted strings per digest,
over 28 million per sweep. Binary digests avoid full-length hex strings for
short anchors. Moving content avoids two sets of line clones. The proof avoids
one redundant split per edit. The final per-snapshot map reduces original-file
line hashes from 442,103 to 266,685. It adds temporary storage and lookup work,
so files with few repeats may benefit less. Removing the map cost 3% on
hardware SHA, down from an 11% cost on the software path. A 12-sweep recheck
also favored keeping it (145.91 vs 149.86 ms). The hardware and accelerated
binaries matched byte for byte. The difference between those runs is noise.

The root lockfile already contained both versions of sha2. Only hashline's
dependency edge changed there. Its separate proof workspace also has a new
lockfile resolution. The root depends unconditionally on hashline, so both
packages declare Rust 1.85, required by sha2 0.11.0. Measurements used 1.99.0.
The speedup on a CPU without hardware SHA remains unmeasured.

| Measurement                         | Original ms | Paired original ms | Accelerated ms |
| ----------------------------------- | ----------: | -----------------: | -------------: |
| Per edit p50                        |       2.703 |              2.574 |          0.237 |
| Per edit p99                        |      51.053 |             49.888 |          2.423 |
| Sweep under 1,000 lines (251 files) |     435.473 |            430.935 |         41.020 |
| Sweep 1,000–2,999 lines (100 files) |     726.437 |            719.949 |         54.766 |
| Sweep 3,000+ lines (30 files)       |     974.764 |            964.605 |         48.186 |

Percentiles pool 7,620 edit timings per run. Group medians need not sum to
the median of the whole sweep. As a post-hoc size check, the 12 files with
at least 5,000 lines took 627.26 ms (620.36 repeated) versus 27.00 ms, about
23×. This subgroup overlaps the last row.

## Profiles before line reuse

For symbols, use the same build environment with
`bash scripts/build-queue.sh run -- cargo rustc --offline --release --locked -p hsm-hashline --example edit_latency -- -C strip=none`.
Run the resulting binary with the same paths and enough sweeps to stay active
(3 originally, 34 with optimized software SHA, 60 with accelerated SHA). After 1.5 seconds use
`sample "$pid" 4 1 -mayDie -file "$p/$name.sample"`.
The flamegraphs group call stacks under the example's main function.
Separately, run `/usr/bin/time -l "$p/$name" 3 < "$p/paths" > /dev/null` on
the stripped binary. Those counters include startup, file reads, CSV output
and four sweeps including warmup.

| Process counter              |           Original | Optimized software SHA |        Accelerated |
| ---------------------------- | -----------------: | ---------------------: | -----------------: |
| Wall / user / system seconds | 8.58 / 8.48 / 0.06 |     1.20 / 1.18 / 0.01 | 0.61 / 0.59 / 0.01 |
| Cycles                       |     33,791,319,144 |          4,849,483,997 |      2,430,219,672 |
| Instructions                 |    172,219,822,842 |         20,950,113,420 |      9,078,492,897 |
| Instructions per cycle       |               5.10 |                   4.32 |               3.74 |
| Peak resident bytes          |         29,917,184 |             27,852,800 |         28,262,400 |

The instruction count fell by 95%, explaining the speedup despite lower IPC.
The original, optimized software and accelerated profiles contained 3,084,
3,403 and 3,402 main-thread samples respectively. Hex encoding including its
callees fell from 44.6% originally to 3.9% with software SHA. The share in
memcmp fell from 27.9% to 0.9%. SHA-256 compression then accounted for
57.9% of the software run. With sha2 0.11, the release binary contains
ARM sha256h and sha256h2 instructions (checked with otool -tvV), and compression
fell to 17.7% of the shorter run. That corresponds to about 172 ms versus
25 ms per sweep, consistent with the observed 151 ms improvement. Sampling
estimates are approximate and inclusive categories overlap.

CPU time nearly accounts for wall time. No managed GC, network, database,
wire serialization or explicit lock is in the timed path. The process counters
reported zero block I/O operations. Instruments' CPU Counters recording crashed
during cleanup. Its exported process table contained unlabeled arrays, so no
cache, branch, TLB or memory-stall attribution is claimed. A local single-thread
64 MiB memcpy probe (32 copies per trial, five trials after warmup) delivered
38.06 GB/s median payload throughput. One 16.43 MB copy at that rate would take
0.43 ms. This is a bandwidth scale estimate, not a bound for hashing or small
allocations. The integer digest and string workload has no useful FLOP model.

## Line splitting and allocation follow-up

The earlier hardware build spent 28.4% of samples under line splitting and
25.6% in allocator and free routines. These overlap because splitting used
to allocate one string per nonempty line. I followed the guidance on
[borrowing and vector sizing in The Rust Performance Book](https://nnethercote.github.io/perf-book/heap-allocations.html)
and benchmarked the changes independently. Rust's
[documented line semantics](https://doc.rust-lang.org/std/primitive.str.html#method.lines)
explain why the editor needs to retain each terminator and track EOF separately.
The [memchr documentation](https://docs.rs/memchr/latest/memchr/#why-use-this-crate)
distinguishes short-search latency from throughput. I tested the standard
library's delimiter iterator on the actual files and added no search dependency.

| Experiment                                       | Sweep median ms | Variance ms² | Allocation calls | Reallocations | Requested MB |
| ------------------------------------------------ | --------------: | -----------: | ---------------: | ------------: | -----------: |
| Previous hardware build, fresh run               |         148.021 |        2.441 |        2,162,686 |        14,913 |      381.825 |
| Borrow text and replacement slices               |         139.681 |      381.145 |        1,739,828 |        14,913 |      335.830 |
| Same build repeated after noisy run              |         139.078 |        4.108 |        1,739,828 |        14,913 |      335.830 |
| Reuse edited lines in the output snapshot        |         130.023 |        0.347 |        1,739,447 |        11,922 |      305.871 |
| Size the output buffer exactly                   |         129.909 |        1.175 |        1,739,447 |        11,541 |      273.010 |
| Try split_inclusive on borrowed lines, reverted  |         132.800 |        1.398 |        1,739,447 |        11,541 |      273.010 |
| Reserve one digest slot per input line           |         129.378 |        2.884 |        1,739,447 |         5,978 |      252.429 |
| Try counting newlines before splitting, reverted |         133.047 |      152.009 |        1,739,447 |           381 |      234.975 |
| Final build (slices.csv)                         |         133.707 |        9.828 |        1,739,447 |         5,978 |      252.429 |
| Previous hardware binary paired (previous.csv)   |         147.940 |        9.881 |        2,162,686 |        14,913 |      381.825 |

The final and reserve binaries were identical. The paired comparison includes
the observed variation. Median edit time went from 0.243 to 0.219 ms and p99
from 2.513 to 2.237 ms. Sizing and reservation were retained for reduced
allocation traffic. Their latency differences are too small to attribute
confidently. The digest reservation can leave unused capacity in files with
many duplicates. Counting newlines first saved allocation traffic but added
a scan with no measured latency gain.

The allocation probe is separate from timing. It counts requests made to the
Rust system allocator for one post-warmup sweep, including the full new size
of each reallocation. MB means 1,000,000 bytes. These totals measure cumulative
traffic. Peak resident memory in the four-sweep process measurement went from
28,262,400 to 27,148,288 bytes, a much smaller change. The final process took
0.53 s wall, 0.52 s user and 0.01 s system, retiring 7,712,964,881 instructions
in 2,158,949,624 cycles (3.57 IPC).

The two new protocol tests failed against naive line reuse. An appended LF
can combine with a bare CR into CRLF, and an empty unterminated line adds
no bytes. With those boundaries normalized, both tests passed. The separate
edge probe enumerated every input of length 0–5 over A, é, CR and LF, applying
append, insert, replace and delete operations with empty and Unicode payloads.
All 35,487 results matched the prior implementation. Every returned snapshot
also matched an independent parse of its bytes. The corpus oracle is unchanged.

To replay the separate probes, copy the evidence archive's
`allocation_probe.rs` and `check_edges.rs` into `crates/hsm-hashline/examples/`
in a disposable checkout and use the same environment and paths as above.

```bash
bash scripts/build-queue.sh run -- cargo build --release --locked --offline -p hsm-hashline --examples
(cd "$p/frozen" && "$CARGO_TARGET_DIR/release/examples/allocation_probe" 1 < "$p/paths" > /dev/null)
"$CARGO_TARGET_DIR/release/examples/check_edges" | shasum -a 256
# d6c000eea12a12fa5273347e876b2aadac22d6cc4ba9f283441b61ca5b61619b
```

The full-snapshot four-second profile (65 measured sweeps to keep the process active)
captured 3,396 samples under main. Line splitting fell to 13.0%, allocator
and free routines to 22.2%. SHA compression accounted for 19.9%, map key
hashing for 10.1% in SipHash write, and memmove for 9.6%. The editor now
scans the input once per public call, twice per complete edit. Both public
snapshots still own their anchor and content strings. Eliminating splitting
entirely would only yield about 1.15× at this point. A larger gain would
require testing a different snapshot representation or batched operations
while preserving digest, generation and lease checks. This phase kept the original API.

## Publication without a second snapshot

The guarded workspace caller publishes the bytes, serializes the proof for
its receipt and returns that proof. It discarded every new line and anchor.
`apply_edit_for_publish` now returns just those two outputs. Both APIs use the
same validation and edit code, including the output byte and line limits.
`apply_edit` still returns the complete snapshot. The publication guard,
atomic file replacement and database receipt code are unchanged.

| Run in order                            | Median ms | Variance ms² | Edit p50 ms | Edit p99 ms |
| --------------------------------------- | --------: | -----------: | ----------: | ----------: |
| Previous full binary (before-publish)   |   133.817 |        7.351 |       0.220 |       2.257 |
| Publication (publication)               |    87.032 |        0.533 |       0.141 |       1.464 |
| Same binary, full (compat)              |   133.207 |        0.587 |       0.219 |       2.253 |
| Previous full binary (publishbase)      |   134.838 |        1.638 |       0.221 |       2.280 |
| Publication repeat (publication-repeat) |    91.134 |       20.119 |       0.150 |       1.532 |

The same-binary difference is 46.175 ms. The noisier repeat saved 43.704 ms
against the preceding full run. The small change between full builds falls
within the variation across runs. The full output hash matched the original
and the oracle compared both public results for every input. The edge probe
also checked byte and proof equality on 35,487 edits. Protocol tests compare
rejections including stale digests, generation and fence failures. An isolated
build with the output line check removed accepted two lines under a one-line
limit and failed the new regression test as expected.

| Separate probes              |               Full |        Publication |
| ---------------------------- | -----------------: | -----------------: |
| Allocations per sweep        |          1,739,447 |            872,200 |
| Reallocations per sweep      |              5,978 |              5,978 |
| Bytes requested per sweep    |        252,428,605 |        164,479,926 |
| Peak resident bytes          |         27,164,672 |         25,362,432 |
| Wall / user / system seconds | 0.55 / 0.53 / 0.01 | 0.36 / 0.35 / 0.01 |
| Instructions                 |      7,686,309,914 |      4,697,826,879 |
| Cycles                       |      2,170,156,085 |      1,439,767,249 |
| Instructions per cycle       |               3.54 |               3.26 |

Skipping the second anchor table eliminates its line hashing, sorting, string
allocation and destruction. Allocations fell 49.9% and instructions 38.9%.
For the separate probes, follow the earlier example instructions with
`publish_edges.rs` and `publish_alloc.rs`. Run the latter with `1` and
`1 --publish` from the frozen directory. Use `3 --publish` for process
counters and `90 --publish` for the four-second sample.

Of 3,395 samples under main, 59.3% included the initial snapshot. Across
both stages, exclusive samples attributed 24.7% to SHA compression, 18.9%
to allocation and free, 16.3% to splitting and 11.6% to copies. These
categories overlap with the initial snapshot share. Even eliminating the
entire initial snapshot would cap improvement at about 2.46× on this mix.

## Retained edit history

The [Ropey cloning model](https://docs.rs/ropey/latest/ropey/struct.Rope.html#cloning)
inspired an opt-in `SharedSnapshot`. An [Arc](https://doc.rust-lang.org/std/sync/struct.Arc.html)
shares a whole version on clone. New versions share immutable blocks of up to
64 lines at both ends. Every stored line has text, its exact terminator and a
full digest. The new version calculates anchor width from the full set of
digests and assigns line numbers on access. An insertion can shift an entire
suffix without copying its text. A collision can change every anchor without
invalidating cached line digests. No new dependency was added for sharing.

The file digest is always recomputed on current bytes after validating the
generation and fence. Only a matching immutable version supplies parsed lines.
Otherwise the editor parses the current file. All three APIs share the same
authority, anchor, overlap, size and newline checks. The workspace publisher
continues to discard history through the publication-only API.

### Workload and results

On the same M4 and frozen source set, each file gets three rounds of insert,
replace, replace and delete at deterministic positions. Each timer covers
creating the initial version, building 12 requests, producing bytes and proofs,
keeping all 13 snapshots and the latest byte buffer, then dropping the history.
Only one file's history is live at a time. The timed path reads one anchor per
edit. It never serializes a version or clones a snapshot to inflate the baseline.
Each process discards one warmup and measures 12 sweeps. Percentiles below
describe 4,572 **whole file histories** per run. Each sweep makes 4,572 edits.

| Build or mode                                      | Median ms | Variance ms² | History p50 ms | History p99 ms |
| -------------------------------------------------- | --------: | -----------: | -------------: | -------------: |
| Owned before sharing (history-base)                |   900.296 |      699.098 |          1.451 |         15.741 |
| Shared text and digests (history-blocks)           |   503.912 |        8.234 |          0.815 |          8.722 |
| Owned control (history-owned)                      |   882.486 |       31.579 |          1.414 |         15.339 |
| One pre-sized digest sort buffer (history-buffer)  |   488.892 |       12.279 |          0.790 |          8.498 |
| Reuse authenticated parsed lines (history-parsed)  |   400.112 |        2.788 |          0.645 |          6.982 |
| Coalesce small neighboring blocks (history-packed) |   406.497 |        8.494 |          0.652 |          7.101 |
| Final binary, owned (history-owned-final)          |   869.119 |      217.771 |          1.400 |         15.152 |
| Final binary, shared repeat (history-repeat)       |   396.295 |    1,289.416 |          0.659 |          6.929 |

The two shared runs were **2.14–2.19×** faster than the final owned control.
The repeat had 8.63% variation (CV). Both results are shown. The pre-change
baseline used the optimized, uncommitted full API from the publication phase
on top of the SHA above. The final comparison uses a single binary for both
modes. The history speedup does not multiply the earlier single-edit results.

| Four-sweep process measurement |        Final owned |       Final shared |
| ------------------------------ | -----------------: | -----------------: |
| Peak resident bytes            |         46,743,552 |         27,033,600 |
| Wall / user / system seconds   | 3.48 / 3.46 / 0.01 | 1.64 / 1.61 / 0.02 |
| Instructions                   |     51,019,413,696 |     16,380,726,614 |
| Cycles                         |     13,919,221,285 |      6,474,119,071 |
| Instructions per cycle         |               3.67 |               2.53 |

Instructions fell 67.9%. Exclusive allocator samples fell from 21.8% of
3,382 baseline samples to 4.1% of 3,075 final samples. Line splitting fell
from 10.9% to 1.9%. SHA compression took 40.1% of the remaining samples.
Sorting accounted for 22.2% inclusive. Eliminating sorting entirely would
give at most about 1.29× at this profile. The protocol still requires both
file digests and contiguous output. There is no evidence here for another
order of magnitude without changing the workload or contract.

### Memory tradeoff and limits

One-line appends originally created a new tiny block at every step. Each new
version then retained a growing array of block pointers. Folding neighbors
under 32 lines into the changed interval kept that array smaller. A separate
probe measured live requested heap bytes above the initial state after retaining
2,048 appends, including the latest bytes. It fell from **35,236,386 to
3,783,009 bytes** (89.3%). At 32 appends the same change cost memory
(21,078 to 41,635 bytes). The mixed run took 1.6% longer on its first trial.
The repeat was faster, so I retained coalescing for long-history memory use.

This is a flat block list. Line lookup scans blocks. An edit rebuilds the
region between the first and last changed blocks, including intervening
unchanged lines in widely separated edits. Each version owns an array of
block handles, so very long histories still grow. Small files may have no
shareable block. Materializing every version with `to_snapshot()` restores
the full string allocation cost. This benchmark measures an in-memory
history consumer, with no disk writes, database calls or workspace latency.

### Verification and reproduction

Use the build environment, frozen inputs and `p` from the reproduction section
above. The archived `history_original.rs` is the original single-mode driver.

```bash
bash scripts/build-queue.sh run -- cargo build --release --locked --offline -p hsm-hashline --example edit_history
cp "$CARGO_TARGET_DIR/release/examples/edit_history" "$p/history"
(
  cd "$p/frozen"
  "$p/history" oracle < "$p/paths" | shasum -a 256 > "$p/owned.sha"
  "$p/history" oracle --shared < "$p/paths" | shasum -a 256 > "$p/shared.sha"
  cmp "$p/owned.sha" "$p/shared.sha"
  grep -q '^c57efcb0e779a979d1a6d59ebc7fac860256b2b769fbae0aabea3875505dd785 ' "$p/shared.sha"
  "$p/history" 12 < "$p/paths" > "$p/owned.csv"
  "$p/history" 12 --shared < "$p/paths" > "$p/shared.csv"
)
python3 bench/hashline_stats.py --history "$p/owned.csv" "$p/shared.csv"
```

The separate oracle compared all returned bytes, proofs and snapshots per
edit, then printed every proof and all 4,953 retained versions for hashing.
Every measured implementation matched the original history hash. The edge
probe also matched the previous 35,487 cases. The 45 release tests include
five shared-history tests. In an isolated faulty build, disabling reuse and
selected validation checks exposed a weak stale-data test. It now checks
exact expected bytes. All five failed on that build and passed on production.

For counters use `3` with and without `--shared` under `/usr/bin/time -l`.
For sampling use the earlier symbolized build procedure with `edit_history`,
18 sweeps and the same 4-second window. The evidence includes the flamegraphs,
`shared_edges.rs` and the standalone `history_memory.rs` counting allocator.
Both probes can run as release examples in a disposable checkout.

A separate one-edit recheck matched the original golden hash. The first
post-change full run took 137.766 ms (12.43% CV), publication 89.630 ms.
Paired old and new runs measured 135.772 vs 134.363 ms full and 91.528 vs
87.779 ms publication. With up to 23% CV, these support no claim of a new
speedup in either preexisting path.
