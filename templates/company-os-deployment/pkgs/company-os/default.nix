# hsm_console, the Company OS API server, plus the runtime tree it reads
# (config, skills, templates, migrations, the role bootstrap script).
#
# Mirrors the rust-builder and runtime stages of upstream's
# infrastructure/docker/Dockerfile.
{
  lib,
  rustPlatform,
  pkg-config,
  cmake,
  perl,
  openssl,
  company-os-src,
  company-os-migration-manifest,
}:
let
  upstream = company-os-src.upstream;
  cargoVersion = (lib.importTOML (upstream + "/Cargo.toml")).package.version;
in
rustPlatform.buildRustPackage {
  pname = "company-os";
  version = "${cargoVersion}-${builtins.substring 0 12 company-os-src.upstreamRev}";

  src = company-os-src;

  # Read from the unpatched input so evaluation needs no build; the source
  # derivation fails if a patch changed Cargo.lock.
  cargoLock.lockFile = upstream + "/Cargo.lock";

  cargoBuildFlags = [
    "--bin"
    "hsm_console"
  ];
  buildFeatures = [
    "full"
    "otlp-telemetry"
  ];

  nativeBuildInputs = [
    pkg-config
    cmake
    perl
  ];
  buildInputs = [ openssl ];

  env.HSM_VERIFIED_MIGRATION_MANIFEST = "${company-os-migration-manifest}";

  # The suite needs Postgres and network fixtures; the VM test in
  # tests/company-os.nix exercises the built binary instead.
  doCheck = false;

  postInstall = ''
    share=$out/share/company-os
    mkdir -p "$share"
    cp -r config schemas skills templates company-files agent_tools migrations "$share"/
    install -Dm0555 infrastructure/docker/postgres-init/10-company-os-roles.sh \
      "$share"/infrastructure/docker/postgres-init/10-company-os-roles.sh
  '';

  meta = {
    description = "Company OS API server (hsm_console) from the pinned upstream commit";
    mainProgram = "hsm_console";
    platforms = lib.platforms.linux;
  };
}
