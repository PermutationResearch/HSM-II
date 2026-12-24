# Blood tools

Our local coding stack, written in [Blood](https://github.com/anomalyco/blood) 0.0.19.

| Program                            | What it does                                                          | Instead of                   |
| ---------------------------------- | --------------------------------------------------------------------- | ---------------------------- |
| [code-index](code-index/README.md) | finds code by meaning, words or exact text                            | the Rust `code-index`        |
| [flywheel](flywheel/README.md)     | issues, ranking, evidence gates                                       | `br`, `bv`                   |
| [checkout](checkout/README.md)     | private copies of a folder, diff, merge back                          | `ovnfs`                      |
| [agent](agent/README.md)           | a coding agent confined to a checkout (installed as `code-agent`)     | `omp`, `oc persist`          |
| [desk](desk/README.md)             | the Company OS cockpit                                                | the Tern plugin's panels     |
| [term](term/README.md)             | a terminal with that cockpit in it                                    | Tern, in part                |
| [keep](keep/README.md)             | keeps the terminal's programs running with no window (part of `term`) | Tern's kept sessions         |
| [microvm](microvm/README.md)       | one command in a throwaway Linux machine                              | `vmon vmm`                   |
| [issues](issues/README.md)         | watches GitHub repositories: sorts, mends, reviews; a person posts    | `roboomp`                    |
| [e2b](e2b/README.md)               | commands in Linux sandboxes at E2B                                    | `scripts/e2b/sandbox.py run` |

    bash tools/install.sh               # build and install into ~/.local/bin
    bash tools/install.sh --old-names   # also answer to `br` and `bv`
    bash tools/install.sh --undo        # put the originals back

A task from start to end:

    flywheel create "Fix the date parser" --type bug
    code-agent run --check "npm test" "Fix the date parser"
    checkout diff NAME -p
    checkout apply NAME
    flywheel close ID --reason "..."

The other folders here are unrelated.
