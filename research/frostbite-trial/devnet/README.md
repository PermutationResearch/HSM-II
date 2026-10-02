# Digits MLP on Frostbite devnet: runbook

**Status:** prepared and checked locally. Not yet run on devnet.

`out/` holds a Cauldron project payload for the stock `mlp` template:

- a 64→32→10 network,
- int8 weights with Q16 scales,
- 10 test inputs, one per digit, with their expected outputs.

Run `export.py` again after retraining.

| File | Purpose |
|---|---|
| `out/frostbite-model.toml` | Manifest based on Cauldron's `mlp` template. `output_shape = [10]`; scales and hash already filled in. |
| `out/weights.json` | Float weights (`w1`, `b1`, `w2`, `b2`) for `cauldron convert`. |
| `out/weights.bin` | The bytes `cauldron convert` should produce (2,536 bytes). Its hash is in `out/summary.json`. |
| `out/inputs/000..009.json` | Payloads for `cauldron input-write --data`: `{"input": [64 × i32]}`, with pixel values ×4096. |
| `out/expected.json` | Expected Q16 logits and class for each payload. |
| `out/sim/` | The full 540-sample test set in the binary format the local emulator reads. |

## What was checked locally

`check-cauldron-guest.sh <Cauldron clone>` builds Cauldron's own `guest_mlp` source with this manifest's config. It runs the guest in `../emu`, with the weights placed after a 12-byte header in the same spot `upload` puts the RVCD v1 header.

Results:

- 540/540 outputs are bit-identical to the Python reference.
- Accuracy is 96.67%, the same as the float model.
- 529 guest instructions and 2 accelerator calls per inference.
- CU is estimated at about 85k–123k per inference, well under the 1.4M CU per-transaction limit. This is extrapolated from Reflow's devnet CSV, not measured.

## What can still differ on devnet

- **`ecall 130` semantics are an assumption.** The emulator computes `(Σ x·w · scale) >> 16` with an i32 accumulator and an i64 scale step (floor). Reflow's syscall code is not public. If it rounds instead of flooring, logits may differ by a few units, but the argmax should not change.
- **Overflow headroom.** Accumulators stay far inside i32 (peak 84.8M, against a limit of 2,147M; see `summary.json`). This holds even if the syscall accumulates in 32 bits.
- **The RVCD header content** is not modelled. The guest only skips past it.
- **`input-write` may add an FBH1 header.** The guest accepts input with or without it, but that path was not exercised here.

## Before you run it

- **Cauldron is unlicensed.** Installing it runs Reflow's Python and their prebuilt, closed-source `frostbite-run-onchain` binary. That is your call to make; I have not run either.
- **You need a devnet keypair and devnet SOL.**
  - Rent is refunded when the accounts are closed.
  - The 256 KiB RAM segment needs about 1.83 devnet SOL.
  - The weights account needs about 0.02 SOL.
  - The VM account's size is not documented.
  - Budget about 2–3 devnet SOL from the faucet.
- **Devnet transactions are public.** Your payer address becomes visible on-chain.

## Steps

```bash
# 0. Prerequisites (once)
solana config set --url https://api.devnet.solana.com
solana-keygen new                      # skip if ~/.config/solana/id.json exists
solana airdrop 2                       # or https://faucet.solana.com
git clone https://github.com/reflow-research/Cauldron && (cd Cauldron && ./scripts/install-global.sh)

# 1. Create the project and drop in this model
cauldron init digits --template mlp
cp research/frostbite-trial/devnet/out/{frostbite-model.toml,weights.json} digits/
cp -R research/frostbite-trial/devnet/out/inputs digits/
cd digits
cauldron validate frostbite-model.toml

# 2. Convert, then confirm Cauldron quantized exactly as export.py did
cauldron convert --manifest frostbite-model.toml --input weights.json --pack
shasum -a 256 weights.bin   # should equal weights_sha256 in out/summary.json
grep scale_q16 frostbite-model.toml   # should equal w1/w2_scale_q16 in out/summary.json

# 3. Build the guest and create the accounts
cauldron build-guest --manifest frostbite-model.toml
cauldron accounts init --manifest frostbite-model.toml --ram-count 1 \
  --rpc-url https://api.devnet.solana.com --payer ~/.config/solana/id.json
cauldron accounts create --accounts frostbite-accounts.toml

# 4. Upload the weights and load the program
cauldron upload --file weights.bin --accounts frostbite-accounts.toml
cauldron program load --accounts frostbite-accounts.toml \
  guest/target/riscv64imac-unknown-none-elf/release/frostbite-guest

# 5. Run each input, then compare with expected.json
for f in inputs/*.json; do
  cauldron input-write --manifest frostbite-model.toml --accounts frostbite-accounts.toml --data "$f"
  cauldron invoke --accounts frostbite-accounts.toml --mode fresh --fast \
    --instructions 50000 --max-tx 10 --sig-out .cauldron-last-exec.sig
  cauldron output --manifest frostbite-model.toml --accounts frostbite-accounts.toml \
    --commitment finalized --after-signature-file .cauldron-last-exec.sig
done

# 6. Cleanup: reclaim the rent
cauldron accounts close-segment --accounts frostbite-accounts.toml --kind ram --slot 2
cauldron accounts close-segment --accounts frostbite-accounts.toml --kind weights --slot 1
cauldron accounts close-vm --accounts frostbite-accounts.toml
```

These commands follow Cauldron's `docs/RUNNING_EXAMPLES.md` (repo state as of 2026-02-18). If the flags have changed since, `cauldron <cmd> --help` is authoritative.

## Reading the result

- The output is 10 i32 logits in Q16. The argmax is the predicted digit.
- For each input, the argmax should equal `class` in `expected.json`. Payload `NNN` is digit `N`.
- If the logits match `logits_q16` exactly, that confirms the floor-and-i32 reading of `ecall 130`. A difference of a few units points to rounding.
- The `invoke` transaction signature shows the real CU cost. Compare it against the estimated 85k–123k.
