#!/usr/bin/env bash
set -euo pipefail

tool_root="${RUNNER_TEMP:-/tmp}/hsm-dsl-validators"
bin_dir="$tool_root/bin"
download_dir="$tool_root/downloads"
mkdir -p "$bin_dir" "$download_dir"

fetch_verified() {
  local url="$1" expected="$2" output="$3"
  # Release CDNs fail transiently (HTTP 618 on 2026-12-01); the checksum below
  # still rejects anything but the pinned file.
  curl -fsSL --retry 3 --retry-delay 2 --retry-all-errors "$url" -o "$output"
  printf '%s  %s\n' "$expected" "$output" | sha256sum -c -
}

fetch_verified \
  "https://releases.hashicorp.com/terraform/1.9.8/terraform_1.9.8_linux_amd64.zip" \
  "186e0145f5e5f2eb97cbd785bc78f21bae4ef15119349f6ad4fa535b83b10df8" \
  "$download_dir/terraform.zip"
unzip -q "$download_dir/terraform.zip" -d "$bin_dir"

fetch_verified \
  "https://get.helm.sh/helm-v3.16.4-linux-amd64.tar.gz" \
  "fc307327959aa38ed8f9f7e66d45492bb022a66c3e5da6063958254b9767d179" \
  "$download_dir/helm.tar.gz"
tar -xzf "$download_dir/helm.tar.gz" -C "$download_dir"
mv "$download_dir/linux-amd64/helm" "$bin_dir/helm"

fetch_verified \
  "https://github.com/kubernetes-sigs/kustomize/releases/download/kustomize%2Fv5.5.0/kustomize_v5.5.0_linux_amd64.tar.gz" \
  "6703a3a70a0c47cf0b37694030b54f1175a9dfeb17b3818b623ed58b9dbc2a77" \
  "$download_dir/kustomize.tar.gz"
tar -xzf "$download_dir/kustomize.tar.gz" -C "$bin_dir"

fetch_verified \
  "https://github.com/yannh/kubeconform/releases/download/v0.6.7/kubeconform-linux-amd64.tar.gz" \
  "95f14e87aa28c09d5941f11bd024c1d02fdc0303ccaa23f61cef67bc92619d73" \
  "$download_dir/kubeconform.tar.gz"
tar -xzf "$download_dir/kubeconform.tar.gz" -C "$bin_dir"

fetch_verified \
  "https://github.com/checkmake/checkmake/releases/download/0.2.2/checkmake-0.2.2.linux.amd64" \
  "bedd033b06f2563809855ec2a9950c7a81acea6cd82937fd2f124e2c1c5fc3d5" \
  "$bin_dir/checkmake"
chmod 755 "$bin_dir/checkmake"

python3 -m venv "$tool_root/cmakelang"
"$tool_root/cmakelang/bin/pip" install --disable-pip-version-check --no-input 'cmakelang==0.6.13'
npm install --prefix "$tool_root/graphql" --ignore-scripts 'graphql@16.11.0'
printf '#!/usr/bin/env bash\nset -euo pipefail\nNODE_PATH=%q exec node %q "$@"\n' \
  "$tool_root/graphql/node_modules" "$PWD/scripts/validate-graphql.cjs" \
  > "$bin_dir/hsm-graphql-validate"
chmod 755 "$bin_dir/hsm-graphql-validate"

: "${GITHUB_PATH:?GitHub Actions must provide GITHUB_PATH}"
printf '%s\n' \
  "$bin_dir" \
  "$tool_root/cmakelang/bin" >> "$GITHUB_PATH"
