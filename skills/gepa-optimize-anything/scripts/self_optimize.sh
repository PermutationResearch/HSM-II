#!/usr/bin/env bash
# self_optimize.sh — bootstrap: skill optimizes itself
#
# Usage:
#   bash skills/gepa-optimize-anything/scripts/self_optimize.sh
#   bash skills/gepa-optimize-anything/scripts/self_optimize.sh --max-iter 5 --persist both
#
# What this does:
#   1. Reads the current SKILL.md
#   2. Runs the GEPA local optimization loop (domain:skill rubric)
#   3. Writes the winning variant to receipts/ and proposes it to _proposals/
#   4. Prints a diff of what changed
#
# Requirements: Python 3.9+, Ollama running (or GEPA_API_KEY set for remote)

set -euo pipefail
REPO_ROOT="$(git -C "$(dirname "$0")" rev-parse --show-toplevel 2>/dev/null || echo "$(dirname "$0")/../../..")"
SKILL_DIR="$REPO_ROOT/skills/gepa-optimize-anything"
SCRIPTS_DIR="$SKILL_DIR/scripts"

MAX_ITER="${MAX_ITER:-5}"
POPULATION="${POPULATION:-4}"
PERSIST="${PERSIST:-both}"
MODEL="${GEPA_OPTIMIZE_MODEL:-qwen2.5:7b}"

# Parse flags
while [[ $# -gt 0 ]]; do
    case "$1" in
        --max-iter) MAX_ITER="$2"; shift 2 ;;
        --population) POPULATION="$2"; shift 2 ;;
        --persist) PERSIST="$2"; shift 2 ;;
        --model) MODEL="$2"; shift 2 ;;
        *) echo "Unknown flag: $1"; exit 1 ;;
    esac
done

SESSION_ID="self_$(date -u +%Y%m%dT%H%M%SZ)"
OUT_DIR="$SKILL_DIR/receipts/$SESSION_ID"
mkdir -p "$OUT_DIR"

echo "═══════════════════════════════════════════════════════"
echo "  GEPA Self-Optimization Bootstrap"
echo "  Session: $SESSION_ID"
echo "  Max iterations: $MAX_ITER | Population: $POPULATION"
echo "  Model: $MODEL | Persist: $PERSIST"
echo "═══════════════════════════════════════════════════════"
echo ""

# Run optimization
python3 "$SCRIPTS_DIR/run_local.py" \
    "skill:gepa-optimize-anything" \
    --objective "Improve trigger coverage so models reliably select this skill. Clarify phase descriptions so agents execute them precisely. Tighten the input/output contract. Use the domain:skill rubric." \
    --max-iter "$MAX_ITER" \
    --population "$POPULATION" \
    --mode "single_task" \
    --model "$MODEL" \
    --eval-mode "domain:skill" \
    --session-id "$SESSION_ID" \
    --out-dir "$OUT_DIR"

echo ""
echo "═══════════════════════════════════════════════════════"
echo "  Optimization complete. Results in: receipts/$SESSION_ID/"
echo "═══════════════════════════════════════════════════════"
echo ""

# Diff the winner vs current SKILL.md
CURRENT="$SKILL_DIR/SKILL.md"
WINNER="$OUT_DIR/best_artifact.txt"

if [[ -f "$WINNER" ]]; then
    echo "── Diff (current SKILL.md → optimized winner) ──"
    diff --color=always -u "$CURRENT" "$WINNER" || true
    echo ""

    # Persist the proposal
    if [[ "$PERSIST" == "skill" || "$PERSIST" == "both" ]]; then
        PROPOSALS_DIR="$SKILL_DIR/_proposals"
        mkdir -p "$PROPOSALS_DIR"
        PROPOSAL_PATH="$PROPOSALS_DIR/$(date -u +%Y%m%dT%H%M%SZ)-gepa-self-optimized.SKILL.md"
        cp "$WINNER" "$PROPOSAL_PATH"
        echo "✅ Skill proposal written: $(basename "$PROPOSAL_PATH")"
        echo ""
        echo "Review and promote it with:"
        echo "  cp \"$PROPOSAL_PATH\" \"$CURRENT\""
        echo "  # Then run the integration tests to verify"
    fi
fi

echo ""
echo "Run the integration tests to verify the winner:"
echo "  python3 $SKILL_DIR/tests/integration_test.py"
