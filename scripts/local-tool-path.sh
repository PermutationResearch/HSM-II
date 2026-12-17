#!/bin/sh
# Source this file, then request the tools the caller needs. Discover existing
# user installations only; keep every already-resolved executable first.
hsm_local_tool_path() {
  [ -n "${HOME:-}" ] || return 0
  for hsm_required_tool do
    if command -v "$hsm_required_tool" >/dev/null 2>&1; then
      continue
    fi
    for hsm_candidate_path in "$HOME/.local/bin" "$HOME/.bun/bin"; do
      if [ -f "$hsm_candidate_path/$hsm_required_tool" ] &&
        [ -x "$hsm_candidate_path/$hsm_required_tool" ]; then
        case ":${PATH:-}:" in
          *":$hsm_candidate_path:"*) ;;
          *) PATH="${PATH:+$PATH:}$hsm_candidate_path"; export PATH ;;
        esac
        break
      fi
    done
  done
  unset hsm_required_tool hsm_candidate_path
  return 0
}
