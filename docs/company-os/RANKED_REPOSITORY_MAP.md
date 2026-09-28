# Ranked, token-budgeted repository map

`repository_map::build_repository_map` is the canonical repository-map
contract used by the investigation `repo_map` tool. It accepts a workspace
root, relevance query, hard token budget, and maximum traversal depth.

The result is deterministic: entries are ranked by exact component, basename,
and path matches, then by stable path order. Common generated dependency and
build directories are pruned. The walk never follows symlinks, paths are
workspace-relative, and the compact JSON response is measured with the same
conservative four-bytes-per-token rule used by the context layer. Entries are
admitted only while the complete serialized response remains inside the caller
budget; `truncated` makes omitted tail entries explicit.

The tool arguments are:

- `query` (optional string)
- `token_budget` (integer, minimum 64, default 2048)
- `depth` (integer, default 3)
