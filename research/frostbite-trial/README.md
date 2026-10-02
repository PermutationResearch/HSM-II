# Frostbite on-chain inference: local trial (2026-09-30)

This trial tests one claim: a small quantized model can run as a deterministic
RISC-V guest in the shape Frostbite/Cauldron uses on Solana. Everything runs
locally. Nothing touches devnet, and none of Reflow's prebuilt binaries are used.

```bash
./run.sh   # needs python3 and rustup; installs numpy/scikit-learn into .venv
```

## What it does

1. `train.py` trains a 64→32→10 ReLU MLP on scikit-learn's digits dataset (8×8 images).
2. It quantizes the weights to int8 with Q16 scales, in the `mlp_i8_q16_v1` layout that Cauldron's mlp template uses.
3. It emits the expected logits from a pure-integer reference.
4. `guest/` is a `no_std` Rust guest for `riscv64imac-unknown-none-elf`, Frostbite's target. It uses Cauldron's FBM1 control-block ABI and keeps the weights in segment 1 (a separate account on-chain), not in the ELF.
   - Built with `--features syscall`, the matmul goes through `ecall 130` (`MATMUL_I8_I32`).
   - Built without it, the matmul is plain RISC-V code.
5. `emu/` is a small RV64IMC interpreter with Frostbite's memory map. It runs the guest over all 540 test samples, compares every logit with the Python reference, and counts retired instructions.

## Results

| Variant | Guest instructions | Estimated CU per inference | Fits one tx (1.4M CU)? |
|---|---|---|---|
| Accelerator syscall | 579 | 90k–128k | yes |
| Pure software, opt-level=z | 20,048 | ~2.05M | no |
| Pure software, opt-level=3 | 16,878 | ~1.72M | no |

- **Accuracy:** 96.67% on held-out data for float and int8 alike. Int8 and float predictions agree on 100% of test samples.
- **Size:** 2,410 parameters in 2,536 bytes of weights.
- **Determinism:** all 540 samples give logits bit-identical to the Python integer reference, in all three variants.
- **The check can fail:** changing one weight byte breaks 203 samples, and changing one scale by 1/65536 breaks 177.

## How to read the CU numbers

The CU numbers are estimates, not measurements. They come from a linear fit to
Reflow's published devnet CSV (`docs/validation/devnet-cu-metrics-2026-02-10.csv`
in `reflow-research/Cauldron`):

- about 2.8k CU base,
- about 102 CU per guest instruction (from the syscall-free `tree` and `custom` runs),
- about 12–28 CU per accelerated MAC (from `linear`, `softmax` and `mlp`).

As a cross-check, their 64→32→1 `mlp` template reports 441 instructions and 74k CU on devnet. That fits this guest's 579 instructions, which include 10 outputs and an argmax.

The exact semantics of `ecall 130` are not published. `emu/` assumes
`out = (Σ x·w · scale_q16) >> 16`, the same rule as the guest's software path.

## Takeaways

- The mechanism works. Integer-only inference is deterministic and replayable, and it holds up under quantization for a model this small.
- The CU budget is set by the VM's accelerator syscalls, not by the RISC-V code. Interpreted, a tiny 2.4k-parameter MLP costs an estimated 13–23× more than the accelerated path and already exceeds one transaction's 1.4M CU. Anything past a few thousand parameters would have to run on accelerator ops or be sliced across many transactions, as Cauldron does for its CNNs.
- Nothing found backs the "15M-parameter demo" claim.
- Reflow Research's Frostbite is devnet-only (`FRsToriMLgDc1Ud53ngzHUZvCRoazCaGeGUuzkwoha7m`). Its on-chain program source is not public, and its repos declare no license.

## Devnet payload

[`devnet/`](devnet/README.md) exports this model as a Cauldron `mlp` project: manifest, weights and 10 test inputs, plus a step-by-step runbook. Cauldron's own `mlp` guest, built from this manifest and run in `emu/`, matches the Python reference on all 540 samples.

## Not tested

- The real Frostbite VM or devnet program. That would mean running Reflow's unlicensed prebuilt `frostbite-run` and `frostbite-run-onchain` binaries.
- Actual CU consumption.
- The FBH1 input header and CRC path.
- Multi-transaction resume.
