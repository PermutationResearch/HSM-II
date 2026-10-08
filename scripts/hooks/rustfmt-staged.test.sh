#!/usr/bin/env bash
# Public hook regression: workspace edition inheritance and manifest scope.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HOOK="${HSM_RUSTFMT_HOOK_UNDER_TEST:-$ROOT/scripts/hooks/rustfmt-staged.sh}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/hsm-rustfmt-edition.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/member/src" "$WORK/explicit/src" "$WORK/workspace" "$WORK/remote/src"
cat > "$WORK/Cargo.toml" <<'TOML'
[workspace]
members = ["member"]
[workspace.package]
edition = "2024"
TOML
cat > "$WORK/member/Cargo.toml" <<'TOML'
[package]
name = "member"
version = "0.1.0"
edition.workspace = true
TOML
cat > "$WORK/member/src/lib.rs" <<'RS'
pub fn combined(value: Option<i32>) -> bool {
    if let Some(number) = value
        && number > 0
    {
        return true;
    }
    false
}
RS
rustfmt --edition 2024 --emit stdout < "$WORK/member/src/lib.rs" > "$WORK/formatted"
mv "$WORK/formatted" "$WORK/member/src/lib.rs"
# A root-relative member and an absolute member both inherit the workspace edition.
(cd "$WORK" && sh "$HOOK" member/src/lib.rs)
sh "$HOOK" "$WORK/member/src/lib.rs"
cat > "$WORK/explicit/Cargo.toml" <<'TOML'
[package]
name = "explicit"
version = "0.1.0"
edition = "2021"
[workspace.package]
edition = "2024"
TOML
cp "$WORK/member/src/lib.rs" "$WORK/explicit/src/lib.rs"
if sh "$HOOK" "$WORK/explicit/src/lib.rs" > "$WORK/refused" 2>&1; then
    echo 'explicit package edition must not inherit unrelated workspace edition' >&2
    exit 1
fi
cat > "$WORK/workspace/Cargo.toml" <<'TOML'
[workspace]
[workspace.package]
edition = "2024"
TOML
cat > "$WORK/remote/Cargo.toml" <<'TOML'
[package]
name = "remote"
version = "0.1.0"
workspace = "../workspace"
edition.workspace = true
TOML
cp "$WORK/member/src/lib.rs" "$WORK/remote/src/lib.rs"
sh "$HOOK" "$WORK/remote/src/lib.rs"
printf '%s\n' 'rustfmt workspace edition regression passed'
