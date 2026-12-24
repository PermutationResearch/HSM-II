# Factorial recovery experiment

This is a local HSM-II evaluation lane. It tests whether selecting a workflow on one model helps that model and a second model on different native functions. A workflow can change the solve instruction, retry evidence, verification trigger and repair instruction. The search cannot edit the grader, run model-written code or change a production prompt.

## Reproduce

Use Python 3.12, local Ollama, ARM64 macOS with Clang and objdump, and the Zword CLI. Run in `bench/recovery` with the two model tags already present. Use a new directory for a fresh trial. Supply `--port` to search and test when the loopback Ollama port differs from 11434.

```sh
uv venv --python 3.12 /tmp/hsm-factor-env
py=/tmp/hsm-factor-env/bin/python
uv pip install --python "$py" -r requirements-gepa.txt
trial=../../runs/recovery-factors/run-01
"$py" factor_bench.py prepare "$trial" --zword zword
"$py" factor_bench.py search "$trial" --model qwen2.5-coder:7b
"$py" factor_bench.py test "$trial" --model qwen2.5-coder:7b
"$py" factor_bench.py test "$trial" --model qwen3:8b
"$py" factor_bench.py report "$trial"
"$py" -B -m unittest discover -v
```

Reporting only needs Python and recorded data. Use the same Python version to reproduce interpreter error strings. For an interrupted inference phase, repeat the same command. Model identity, task and the complete request determine reuse. Benchmark source and configuration hashes are checked when starting a test or replay. A selected trial cannot be searched again. Rebuilding the same suite tests reproducibility. Once results have been seen, write new function families for another independent study.

## What each comparison means

Six training and six validation functions inform search. The 50 test functions cover scaling, fields, decisions, paired fields and compositions. All have full reference vectors over integers 0 through 4095. Preparation checks C against independently expressed Python, verifies Zword's binary ID, and rejects repeated titles, instruction bytes or output vectors. Distinct tasks can share arithmetic primitives. The split measures transfer to new functions within this domain.

The solver only sees assembly mnemonics and operands, optional pseudocode and the output contract. It returns a single JSON rule with an 80-token generation limit at temperature zero and seed 42. The benchmark omits prediction and citation fields from the earlier suite. Different output budgets, prompts and task populations make direct comparisons to the ten-case experiment inappropriate.

| Switch        | Off                                | On                                                                      |
| ------------- | ---------------------------------- | ----------------------------------------------------------------------- |
| Zword         | Assembly only                      | Same assembly plus inferred C on the initial call                       |
| Normalization | Interpreter initially binds only x | Bind x0 to x at entry when the submitted rule mentions x0               |
| Repair        | One attempt                        | At most one retry after an execution failure or selected constant check |
| GEPA          | Initial policy                     | Selected policy after four GEPA proposals                               |
| Autoresearch  | Keep incoming policy               | Four candidate changes starting at the incoming policy                  |

All 32 combinations are evaluated per model and task. Normalization is an execution adapter, so both sides start from exactly the same answer. It only binds x0. Other names such as w0 must be assigned by the submitted rule. Repair receives the earlier answer and its interpreter diagnostic. The optional constant check uses evaluated outputs alone. The grader withholds expected values, mismatch counts and exact-recovery status until the attempt is final. A failed revision preserves a runnable first submission. A runnable revision replaces it even if the original was more accurate. Rules run in the bounded integer interpreter.

The four search bits are ordered as follows. Zero selects the default.

1. Direct translation or instructions to inline an expression and preserve the input.
2. Retain available evidence or drop pseudocode on retry. Assembly-only runs never obtain Zword.
3. Retry only invalid rules or also flag constant outputs.
4. Generic rewrite request or targeted advice on input names, return statements and Python syntax.

The official GEPA optimizer uses the same local 7B model for reflection, constrained to propose an untried policy code. It uses training feedback and instance-level Pareto selection with validation ranking. Autoresearch implements a deterministic local search, trying unvisited policies in increasing switch distance from the incumbent. Ties prefer changes to solve instructions, repair instructions, retry evidence and verification, in that order. Only a strictly higher validation score can replace the incumbent. The development score averages 0.99 × exact + 0.009 × fraction of correct outputs + 0.001 × runnable over all eight evidence, normalization and repair settings for each of six tasks. One additional exact recovery outweighs all partial credit.

## Controls and statistics

- The baseline blind control retries the same triggered cases, shows the previous answer and withholds the specific diagnostic. Comparing this with normal baseline repair separates the message from the extra attempt. Prompt lengths can differ.
- An eight-proposal autoresearch control matches the proposal budget of GEPA followed by autoresearch. It does not equalize tokens, elapsed time or the optimizers' access to training versus validation feedback.
- The controls add 12 conditions. A complete model record has 2,200 scored rows. Duplicate policies and identical prompts share the same inference. The model-level call count is the number of distinct requests used for testing. Per-condition tokens include all requests the condition would consume by itself.
- Each main effect averages paired changes across all 16 settings of the other four switches. For example the GEPA effect averages GEPA versus baseline and combined versus autoresearch. Read the separate conditional contrasts before choosing a policy. Controls never enter the main effects. The search comparison describes the selected policies from this run. Equal policies do not establish equivalence between algorithms.
- The primary outcome is an exact rule on every input. A gain changes failure to success on the same task. Losses go the other way. Uncertainty intervals use 2,000 seeded bootstrap draws of entire tasks within each of the five groups. The intervals describe this sample under resampling. They do not cover model randomness, search variance or unobserved task domains.

## Evidence

The separate `register-diagnostic.csv` replays baseline and autoresearch first attempts under four input environments. The default binds x only. The other environments add x0, w0 or both. The extra w0 test was introduced after looking at 7B test failures. It cannot influence the primary comparisons, search, or repair triggers.

The interactive `report.html` and `summary.json` show model-specific results. `scores.csv` reports every condition, `effects.csv` reports contrasts, and `cases.csv` includes task names, mismatch triples (input, actual, expected), errors, retry triggers and call IDs. Look up a request or raw answer under `calls/<id>.json`. The test replayer reconstructs the requests and reruns the interpreter from those answers, rejecting incomplete or changed scored rows. The case manifest, protocol, GEPA results, decision histories and freeze are in the trial directory. Hash checks support reproducibility in a trusted local experiment.
