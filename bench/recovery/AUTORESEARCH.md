# GEPA and autoresearch for function recovery

This HSM-II evaluation lane asks whether a short instruction learned on one
model transfers to new arithmetic functions and to a second model. It uses
[GEPA](https://github.com/gepa-ai/gepa) for reflective prompt proposals, then
an [autoresearch-style](https://github.com/karpathy/autoresearch) experiment
loop for additional changes. It does not train weights or activate production
prompts. The only mutable search parameter is an instruction appended to
the fixed model input. Generated text is recorded as experiment data.

## Run the experiment

Use Python 3.12, Clang, objdump and a local Zword CLI. The tested build host
is macOS arm64. The scorer and replay are standard-library Python. GEPA is
needed only for search. Run these commands in `bench/recovery`. The two
example models must already be available to a local Ollama server. Use
`--port` on search and test for a non-default local port.

```sh
uv venv --python 3.12 /tmp/hsm-recovery-env
uv pip install --python /tmp/hsm-recovery-env/bin/python -r requirements-gepa.txt
py=/tmp/hsm-recovery-env/bin/python
run=../../runs/recovery-gepa/run-01
"$py" autoresearch.py prepare "$run" --zword zword
"$py" autoresearch.py search "$run" --model qwen2.5-coder:7b --rounds 2
"$py" autoresearch.py test "$run" --model qwen2.5-coder:7b
"$py" autoresearch.py test "$run" --model qwen3:8b
"$py" research_report.py "$run"
"$py" -B -m unittest discover -v
```

Use a new directory for a new experiment. An interrupted phase can be
rerun with the same arguments. Inference calls are keyed by the full request,
case, condition and model identity. The replay command below checks for
missing cells, changed evidence, altered requests and grade disagreements.

```sh
python3 research_report.py /path/to/trial
```

### Read the results

- `report.html` shows exact recovery, partial agreement and the cases gained
  or lost when a single factor changes. A model selector, prompt rows and
  individual cases expose the submitted rule and first failing input.
- `scores.csv` and `summary.json` contain condition totals and paired deltas.
  Identical selected prompts reuse identical calls. The number of unique
  calls is recorded per model.
- `protocol.json`, `gepa.json`, `decisions.json` and `frozen.json` record the
  search model, model digest, optimizer, prompts, validation decisions and
  final test arms. The record for each model is bound to the frozen file.
- `cases/` contains the original instructions, Zword outputs and native
  answer vectors. `calls/` contains requests and responses. Keep them
  private during evaluation. The solver gets a single question and no
  ability to read files, run code, see reference answers or request hints.

## Design and interpretation

1. **Prepare.** Compile four training, three validation and ten held-out
   families. Check independently expressed rules against the native program
   on all 4,096 inputs. Check for duplicate family labels, answer vectors and
   binaries. Record the hashes and tool versions. Each test case is an
   original family. The difficulty mix includes short programs so that the
   comparison can detect partial progress. This is a different test set from
   the earlier 16-case challenge.
2. **Search.** The official GEPA optimizer samples four training examples
   per reflection step with a Pareto frontier over instances. An example
   is a function paired with an evidence condition. The coding model also
   proposes short instructions using the observed errors. GEPA can admit a
   training tie for validation. Up to two proposals are tried by default.
   The validation score averages six rows, covering each family with and
   without pseudocode.
3. **Keep or discard.** Starting at GEPA's selected prompt, propose one
   change per iteration from validation feedback. Keep a new prompt only
   for a strict improvement. The default budget is two more proposals.
   Malformed or oversized proposals consume a round. Both methods use
   the same fixed generation settings and interpreter. They do not edit
   the grader. This is a sequential comparison. The incremental difference
   measures the extra rounds and search strategy together.
4. **Freeze and test.** Write the selected prompts before opening the test
   split for inference. The test command never selects a winner. If both
   methods kept the seed, also measure the first distinct rejected GEPA
   proposal as an explicitly exploratory arm. The same prompt is used
   across evidence modes and models. Within a model, alternate the order
   of prompts and evidence. Paired calls differ only in the presence of
   Zword's inferred pseudocode. The comparison is static and single-shot.
5. **Score.** An exact recovery matches every output. The search score is
   `0.90 × exact + 0.09 × matching fraction + 0.01 × runnable`, so one extra
   exact recovery outweighs all partial points across six validation rows.
   Invalid and truncated submissions score zero. Prediction and byte
   citation accuracy are reported separately. A valid citation matches
   the specified instruction bytes and file offset, without judging
   explanatory relevance.

The budget is measured in proposal rounds and generated tokens per call.
It does not equalize elapsed time or input length. A single deterministic
seed per case gives a descriptive paired comparison. Once results are
inspected, use fresh families to evaluate any further tuning. The manifest
and replay checks are reproducibility aids, not adversarial isolation.

### Input-name sensitivity

The original grader requires a Python function body with the argument `x`.
Some inferred C uses the parameter name `x0`. The report also replays saved
rules containing `x0` with a single prepended assignment `x0 = x`, using the
same bounded interpreter and input set. This diagnostic was introduced after
observing 7B outputs, before scoring the second model. It does not generate
new answers or affect search, frozen prompts, or strict scores. See
`cases.csv` for the two match counts for every submission.
