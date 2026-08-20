#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Install a verified prebuilt hsm_agent release.

Usage:
  install-hsm-agent.sh --version VERSION (--prefix DIR | --bin-dir DIR) [options]

Required:
  --version VERSION   Exact release version, without the leading tag prefix.
  --prefix DIR        Install to DIR/bin/hsm_agent.
  --bin-dir DIR       Install directly to DIR/hsm_agent.

Offline options (must be supplied together):
  --archive PATH      Local versioned platform archive.
  --checksums PATH    Local SHA256SUMS file for that archive.

Safety:
  --force             Replace an existing hsm_agent only after verification.
  -h, --help          Show this help.

The installer downloads only a prebuilt binary archive and its checksum file.
It never installs Rust, a language runtime, package manager, or service.
EOF
}

die() {
  printf 'install-hsm-agent: %s\n' "$*" >&2
  exit 1
}

version=""
prefix=""
bin_dir=""
archive_source=""
checksums_source=""
force=0

while (($#)); do
  case "$1" in
    --version)
      (($# >= 2)) || die "--version requires a value"
      version="$2"
      shift 2
      ;;
    --prefix)
      (($# >= 2)) || die "--prefix requires a value"
      prefix="$2"
      shift 2
      ;;
    --bin-dir)
      (($# >= 2)) || die "--bin-dir requires a value"
      bin_dir="$2"
      shift 2
      ;;
    --archive)
      (($# >= 2)) || die "--archive requires a value"
      archive_source="$2"
      shift 2
      ;;
    --checksums)
      (($# >= 2)) || die "--checksums requires a value"
      checksums_source="$2"
      shift 2
      ;;
    --force)
      force=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1"
      ;;
  esac
done

[[ -n "$version" ]] || die "--version is required; exactly one of --prefix or --bin-dir is also required"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z][0-9A-Za-z.-]*)?$ ]] || \
  die "--version must be a release version such as 0.1.0"

if [[ -n "$prefix" && -n "$bin_dir" ]]; then
  die "choose exactly one of --prefix or --bin-dir"
elif [[ -n "$prefix" ]]; then
  [[ "$prefix" = /* ]] || die "--prefix must be an absolute path"
  bin_dir="${prefix%/}/bin"
elif [[ -n "$bin_dir" ]]; then
  [[ "$bin_dir" = /* ]] || die "--bin-dir must be an absolute path"
  bin_dir="${bin_dir%/}"
else
  die "exactly one of --prefix or --bin-dir is required with --version"
fi

if [[ -n "$archive_source" || -n "$checksums_source" ]]; then
  [[ -n "$archive_source" && -n "$checksums_source" ]] || \
    die "--archive and --checksums must be supplied together"
fi

case "$(uname -s)" in
  Darwin) os="darwin" ;;
  Linux) os="linux" ;;
  *) die "unsupported operating system: $(uname -s)" ;;
esac

case "$(uname -m)" in
  x86_64|amd64) arch="x86_64" ;;
  arm64|aarch64) arch="arm64" ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac

platform="${os}-${arch}"
archive_name="hsm_agent-${version}-${platform}.tar.gz"
release_base="https://github.com/PermutationResearch/HSM-II/releases/download/hsm-agent-v${version}"
archive_source="${archive_source:-${release_base}/${archive_name}}"
checksums_source="${checksums_source:-${release_base}/SHA256SUMS}"
destination="${bin_dir}/hsm_agent"

if [[ -e "$destination" || -L "$destination" ]]; then
  ((force == 1)) || die "refusing to overwrite existing binary: $destination (use --force)"
fi

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/hsm-agent-install.XXXXXX")"
cleanup() {
  local status=$?
  trap - EXIT
  rm -rf -- "$tmp_dir"
  exit "$status"
}
trap cleanup EXIT
archive_file="$tmp_dir/$archive_name"
checksums_file="$tmp_dir/SHA256SUMS"

fetch() {
  local source="$1"
  local output="$2"
  case "$source" in
    https://*)
      command -v curl >/dev/null 2>&1 || die "curl is required for HTTPS downloads"
      curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
        --output "$output" "$source"
      ;;
    file://*)
      cp -- "${source#file://}" "$output"
      ;;
    /*|./*|../*)
      cp -- "$source" "$output"
      ;;
    *)
      die "release inputs must be HTTPS URLs or explicit local paths: $source"
      ;;
  esac
}

fetch "$archive_source" "$archive_file"
fetch "$checksums_source" "$checksums_file"

expected="$(awk -v name="$archive_name" '$2 == name { print $1 }' "$checksums_file")"
[[ -n "$expected" && "$expected" != *$'\n'* ]] || \
  die "checksum manifest must contain exactly one entry for $archive_name"
[[ ${#expected} -eq 64 && ! "$expected" =~ [^0-9a-f] ]] || \
  die "checksum manifest has an invalid SHA-256 for $archive_name"

if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$archive_file" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  actual="$(shasum -a 256 "$archive_file" | awk '{ print $1 }')"
else
  die "sha256sum or shasum is required to verify the release"
fi
[[ "$actual" == "$expected" ]] || die "checksum verification failed for $archive_name"

entries="$(tar -tzf "$archive_file")" || die "could not inspect $archive_name"
[[ "$entries" == "hsm_agent" ]] || die "archive must contain only the hsm_agent binary"

extract_dir="$tmp_dir/extract"
mkdir -p -- "$extract_dir"
tar -xzf "$archive_file" -C "$extract_dir" hsm_agent
payload="$extract_dir/hsm_agent"
[[ -f "$payload" && ! -L "$payload" ]] || die "archive payload is not a regular file"

mkdir -p -- "$bin_dir"
staged_binary="$(mktemp "$bin_dir/.hsm_agent.XXXXXX")"
install -m 0755 "$payload" "$staged_binary"
mv -f -- "$staged_binary" "$destination"

printf 'Installed hsm_agent %s (%s) to %s\n' "$version" "$platform" "$destination"
