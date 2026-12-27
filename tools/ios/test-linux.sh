#!/usr/bin/env bash
# Debian 12 x86_64. Fetch only public, pinned inputs before bringing in any app sources.
set -euo pipefail
cd "$(dirname "$0")"
root=${SWIFT_TOOLS:-$HOME/keep-swift}
mkdir -p "$root"
root=$(cd "$root" && pwd)
if [[ ${1:-} == --prepare ]]; then
    cd "$root"
    release=swift-6.0.3-RELEASE-debian12.tar.gz
    base=https://download.swift.org/swift-6.0.3-release/debian12/swift-6.0.3-RELEASE
    if [[ -n ${SWIFT_RELEASE_KEYS:-} ]]; then
        cp "$SWIFT_RELEASE_KEYS" keys.asc
    else
        curl -fLsS --retry 3 -o keys.asc https://www.swift.org/keys/all-keys.asc
    fi
    curl -fLsS --retry 3 -o swift.sig "$base/$release.sig"
    curl -fLsS --retry 3 -o crypto.tar.gz https://codeload.github.com/apple/swift-crypto/tar.gz/refs/tags/3.3.0
    sha256sum -c <<'CHECKSUMS'
f141e89f93e371cdcd33551b66aa26081f68f6d3602e1cc3d58608c767b02de2  swift.sig
0c81a5397e9ae88684adfc99eb50dbf4734e0dbb1f17cb62a1da434cf5f282b2  crypto.tar.gz
CHECKSUMS
    curl -fLsS --retry 3 -o "$release" "$base/$release"
    mkdir -p swift-crypto toolchain
    # Apple's bundle changes when keys are renewed. Trust only Swift 6.x's
    # release signer and require the full fingerprint from the valid signature.
    signer=52BB7E3DE28A71BE22EC05FFEF80A866B47A981F
    keyhome=$(mktemp -d)
    trap 'rm -rf "$keyhome"' EXIT
    gpg --homedir "$keyhome" --batch --no-autostart --import keys.asc
    gpg --homedir "$keyhome" --batch --no-autostart --status-fd 1 --verify swift.sig "$release" > signature.status
    grep -Fq "[GNUPG:] VALIDSIG $signer " signature.status
    tar -xzf "$release" --strip-components=1 -C toolchain
    tar -xzf crypto.tar.gz --strip-components=1 -C swift-crypto
    rm "$release" crypto.tar.gz
    exit 0
fi

export PATH="$root/toolchain/usr/bin:$PATH"
project=$PWD/build/portable
mkdir -p "$project/Sources/Fixture"
ln -sfn "$root/swift-crypto" "$project/swift-crypto"
cat > "$project/Package.swift" <<'SWIFT'
// swift-tools-version: 6.0
import PackageDescription
let package = Package(
  name: "KeepFixture",
  dependencies: [.package(path: "swift-crypto")],
  targets: [
    .executableTarget(name: "Fixture", dependencies: [
      .product(name: "Crypto", package: "swift-crypto")
    ])
  ])
SWIFT
cat Sources/Keep.swift Sources/Screen.swift Tests/Fixture.swift > "$project/Sources/Fixture/main.swift"
swift build --package-path "$project" --jobs "${SWIFT_JOBS:-2}" --product Fixture
export KEEP_FIXTURE="$project/.build/debug/Fixture"
bash test.sh
