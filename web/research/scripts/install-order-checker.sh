#!/usr/bin/env bash
# Installs the experiment order checker and the owner's public key where agents cannot change them (owner,
# 2026-11-22). The owner runs it, with sudo; an agent never does:
#
#   sudo bash web/research/scripts/install-order-checker.sh <commit> <key.pub>
#
# <commit> is the reviewed commit to install: its web/research folder is copied, since the checker imports modules
# from across it, and nothing else. <key.pub> is the public half of the signing key, a hardware key
# (sk-ssh-ed25519@openssh.com) or a Secure Enclave key (sk-ecdsa-sha2-nistp256@openssh.com). A key kept in a file is
# refused: any program running as the owner can sign with it, agents included.
#
# It writes, owned by root and read-only to everyone else:
#   <prefix>/releases/<commit>/web/research/   the checker and what it imports
#   <prefix>/current -> releases/<commit>
#   <prefix>/allowed_signers                   owner namespaces="hsm-research-adopt" <the key>
#   <prefix>/check-order                       runs current's checker with an empty environment and --require-pinned
#
# The prefix is /usr/local/share/hsm-research-order, which series/check-order.mjs reads by default. --prefix <dir>
# installs elsewhere; run without root, the files stay the user's, and the checker reports them NOT PINNED.
# --node <path> names the node the wrapper runs (default /usr/local/bin/node); it must be root-owned to count as
# pinned. Nothing installed is overwritten: a different key, or a release already present, is refused and has to be
# removed by hand.
set -euo pipefail

DEFAULT_PREFIX=/usr/local/share/hsm-research-order
PREFIX=$DEFAULT_PREFIX NODE=/usr/local/bin/node
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) PREFIX="${2:?--prefix needs a folder}"; shift 2 ;;
    --node) NODE="${2:?--node needs a path}"; shift 2 ;;
    *) args+=("$1"); shift ;;
  esac
done
if [ ${#args[@]} -ne 2 ]; then
  echo "usage: sudo bash $0 <commit> <key.pub> [--prefix <dir>] [--node <path>]" >&2
  exit 2
fi
COMMIT="${args[0]}" KEY="${args[1]}"
fail() { echo "install-order-checker: $*" >&2; exit 1; }

ROOT=0
[ "$(id -u)" = 0 ] && ROOT=1
[ "$PREFIX" = "$DEFAULT_PREFIX" ] && [ $ROOT = 0 ] && fail "run it with sudo: the checker and key at $PREFIX must be root-owned"

REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
# Under sudo the checkout belongs to another user, which git refuses without this.
git_() { git -C "$REPO" -c safe.directory='*' "$@"; }
SHA="$(git_ rev-parse --verify --quiet "$COMMIT^{commit}")" || fail "no commit $COMMIT in $REPO"

[ -f "$KEY" ] || fail "no public key file $KEY"
[ "$(grep -c . "$KEY")" = 1 ] || fail "$KEY should hold one public key on one line"
read -r TYPE B64 _ < "$KEY"
case "$TYPE" in
  sk-ssh-ed25519@openssh.com | sk-ecdsa-sha2-nistp256@openssh.com) ;;
  *) fail "$KEY is a $TYPE key, kept in a file: any program running as you could sign with it. Use a hardware key (ssh-keygen -t ed25519-sk) or a Secure Enclave key" ;;
esac
FINGERPRINT="$(/usr/bin/ssh-keygen -l -f "$KEY")" || fail "$KEY is not a public key ssh-keygen can read"
[ -x "$NODE" ] || fail "no node at $NODE; pass --node <path>"

LINE="owner namespaces=\"hsm-research-adopt\" $TYPE $B64"
mkdir -p "$PREFIX/releases"
PREFIX="$(cd "$PREFIX" && pwd -P)"
if [ -e "$PREFIX/allowed_signers" ] && [ "$(cat "$PREFIX/allowed_signers")" != "$LINE" ]; then
  fail "$PREFIX/allowed_signers pins another key. Adoptions signed by it stop verifying if it is replaced; remove it by hand first if that is what you want"
fi
RELEASE="$PREFIX/releases/$SHA"
[ -e "$RELEASE" ] && fail "$RELEASE is already installed; remove it by hand to install it again"

STAGE="$(mktemp -d "$PREFIX/releases/.new.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
git_ archive "$SHA" web/research | tar -x -C "$STAGE"
[ -f "$STAGE/web/research/series/check-order.mjs" ] || fail "commit $SHA has no web/research/series/check-order.mjs"
printf '%s\n' "$LINE" > "$STAGE/allowed_signers"
cat > "$STAGE/check-order" <<WRAPPER
#!/bin/sh
# The installed experiment order checker, from $SHA. An empty environment, so no NODE_OPTIONS or PATH of the
# caller's reaches it. Usage: $PREFIX/check-order <series.sqlite>
exec /usr/bin/env -i PATH=/usr/bin:/bin "$NODE" "$PREFIX/current/web/research/series/check-order.mjs" --allowed-signers "$PREFIX/allowed_signers" --require-pinned "\$@"
WRAPPER
find "$STAGE" -type d -exec chmod 755 {} +
find "$STAGE" -type f -exec chmod 644 {} +
chmod 755 "$STAGE/check-order"
if [ $ROOT = 1 ]; then chown -R 0:0 "$PREFIX" && chmod 755 "$PREFIX" "$PREFIX/releases"; fi

mv "$STAGE/allowed_signers" "$PREFIX/allowed_signers"
mv "$STAGE/check-order" "$PREFIX/check-order"
mv "$STAGE" "$RELEASE"
trap - EXIT
ln -sfn "releases/$SHA" "$PREFIX/current"

echo "installed $SHA at $RELEASE"
echo "checker sha256 $(shasum -a 256 "$RELEASE/web/research/series/check-order.mjs" | cut -d' ' -f1)"
echo "allowed_signers sha256 $(shasum -a 256 "$PREFIX/allowed_signers" | cut -d' ' -f1)"
echo "key $FINGERPRINT"
[ $ROOT = 1 ] || echo "not root: these files are yours, so the checker will report them NOT PINNED"
echo "check a research home with: $PREFIX/check-order <home>/series.sqlite"
