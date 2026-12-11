#!/usr/bin/env python3
"""Prepare exact source copies and build the Tern Spotifast queue bridge."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib

SPOTIFAST_REV = "2c0f5459896f3288b30636388bea68b02489a136"
LIBRESPOT_REV = "4118319a671f13cb3d85c7a870048216e75ee86e"
LIBRESPOT_SOURCE = (
    f"git+https://github.com/crmne/librespot?rev={LIBRESPOT_REV}#{LIBRESPOT_REV}"
)


def archive(repo, revision, destination):
    subprocess.run(["git", "-C", str(repo), "cat-file", "-e", revision], check=True)
    data = subprocess.check_output(["git", "-C", str(repo), "archive", revision])
    destination.mkdir()
    with tarfile.open(fileobj=io.BytesIO(data)) as source:
        source.extractall(destination, filter="data")


def apply_patch(source, patch):
    subprocess.run(
        ["patch", "--batch", "--fuzz=0", "-p1", "-i", str(patch)],
        cwd=source,
        check=True,
    )


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def prepare(args):
    bundle = args.bundle_dir.resolve()
    root = args.build_root.resolve()
    wrapper = args.cargo_wrapper.resolve()
    patches = [
        bundle / "spotifast-control.patch",
        bundle / "librespot-live-queue.patch",
    ]
    for path in [wrapper, *patches]:
        if not path.is_file():
            raise SystemExit(f"Missing required file: {path}")
    if root.exists():
        raise SystemExit(f"Refusing existing build root: {root}")
    root.mkdir(parents=True)
    source, librespot = root / "spotifast", root / "librespot"
    archive(args.spotifast_repo.resolve(), SPOTIFAST_REV, source)
    archive(args.librespot_repo.resolve(), LIBRESPOT_REV, librespot)
    upstream_lock = (source / "Cargo.lock").read_text()
    pinned_toolchain = tomllib.loads((source / "rust-toolchain.toml").read_text())[
        "toolchain"
    ]["channel"]
    toolchain = args.toolchain or pinned_toolchain
    (root / "upstream.Cargo.lock").write_text(upstream_lock)
    apply_patch(source, patches[0])
    apply_patch(librespot, patches[1])

    # The source copy can be nested in another Cargo workspace. This is only
    # scratch isolation; it is deliberately absent from the product patch.
    with (source / "Cargo.toml").open("a") as manifest:
        manifest.write("\n# Isolate this disposable source copy.\n[workspace]\n")

    original = tomllib.loads(upstream_lock)
    pinned = {
        entry["name"]
        for entry in original["package"]
        if entry.get("source") == LIBRESPOT_SOURCE
    }
    if not pinned:
        raise SystemExit(
            "The upstream lock contains no packages from the expected librespot pin"
        )
    package_paths = {}
    for manifest in librespot.glob("*/Cargo.toml"):
        name = tomllib.loads(manifest.read_text()).get("package", {}).get("name")
        if name in pinned:
            package_paths[name] = manifest.parent
    if set(package_paths) != pinned:
        raise SystemExit(
            "The pinned librespot copy does not contain every locked package"
        )

    config = root / "librespot-paths.toml"
    config.write_text(
        "[patch.crates-io]\n"
        + "".join(
            f"{name} = {{ path = {json.dumps(str(package_paths[name]))} }}\n"
            for name in sorted(pinned)
        )
    )
    # Cargo config overrides the existing crates.io -> pinned Git patches.
    # Only those package source identities change; every version, checksum,
    # dependency record and unrelated source is preserved verbatim.
    blocks = upstream_lock.split("[[package]]")
    for index, block in enumerate(blocks):
        name = re.search(r'\nname = "([^"]+)"', block)
        if name and name[1] in pinned:
            expected = f'\nsource = "{LIBRESPOT_SOURCE}"'
            if block.count(expected) != 1:
                raise SystemExit(f"Unexpected lock source for {name[1]}")
            blocks[index] = block.replace(expected, "")
    adjusted_lock = "[[package]]".join(blocks)
    (source / "Cargo.lock").write_text(adjusted_lock)
    adjusted = tomllib.loads(adjusted_lock)

    def keep(document):
        return [entry for entry in document["package"] if entry["name"] not in pinned]

    if keep(original) != keep(adjusted):
        raise SystemExit("A non-librespot lock record changed")

    command = [
        "bash",
        str(wrapper),
        "build",
        "--locked",
        "--profile",
        args.profile,
        "--manifest-path",
        str(source / "Cargo.toml"),
        "--config",
        str(config),
        "--bin",
        "spotifast",
    ]
    if args.profile == "test":
        # Match the existing test graph to avoid rebuilding Tokio and every
        # dependent network crate after running the queue regressions.
        command.extend(["--features", "tokio/test-util"])
    if args.offline:
        command.append("--offline")
    environment = {
        "RUSTUP_TOOLCHAIN": toolchain,
        "HSM_CARGO_TARGET_DIR": str(args.target_dir.resolve()),
        "CARGO_BUILD_JOBS": "2",
        "HSM_CARGO_TEST_JOBS": "2",
        "CARGO_INCREMENTAL": "0",
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "CARGO_PROFILE_TEST_DEBUG": "0",
    }
    record = {
        "spotifast_revision": SPOTIFAST_REV,
        "librespot_revision": LIBRESPOT_REV,
        "patch_sha256": {path.name: digest(path) for path in patches},
        "upstream_lock_sha256": digest(root / "upstream.Cargo.lock"),
        "adjusted_lock_sha256": digest(source / "Cargo.lock"),
        "overridden_packages": sorted(pinned),
        "source": str(source),
        "config": str(config),
        "environment": environment,
        "command": command,
        "profile": args.profile,
        "toolchain": toolchain,
        "pinned_toolchain": pinned_toolchain,
        "default_features": True,
    }
    (root / "build-recipe.json").write_text(json.dumps(record, indent=2) + "\n")
    print(json.dumps(record, indent=2), flush=True)
    if not args.prepare_only:
        subprocess.run(command, env={**os.environ, **environment}, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--spotifast-repo", type=Path, required=True)
    parser.add_argument("--librespot-repo", type=Path, required=True)
    parser.add_argument("--build-root", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, required=True)
    parser.add_argument(
        "--bundle-dir", type=Path, default=Path(__file__).resolve().parent
    )
    parser.add_argument(
        "--cargo-wrapper",
        type=Path,
        default=Path(__file__).resolve().parents[2] / "scripts/cargo-reliable.sh",
    )
    parser.add_argument("--profile", choices=["dev", "test", "release"], default="test")
    parser.add_argument(
        "--toolchain",
        help="Explicit compiler override; defaults to the source toolchain pin",
    )
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--prepare-only", action="store_true")
    prepare(parser.parse_args())


if __name__ == "__main__":
    main()
