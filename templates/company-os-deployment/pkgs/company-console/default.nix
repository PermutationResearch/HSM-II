# The Company Console (Next.js standalone server) from the pinned upstream.
#
# Upstream's `npm run build` installs integrations/company-os-openui with
# `npm ci` and downloads EffectCraft. Neither can run in the sandbox, so both
# arrive as Nix inputs: node_modules from each package-lock.json, and the
# EffectCraft release under the SHA-256 that upstream's setup script checks.
{
  lib,
  buildNpmPackage,
  importNpmLock,
  fetchurl,
  makeWrapper,
  nodejs_22,
  company-os-src,
}:
let
  upstream = company-os-src.upstream;
  consoleRoot = upstream + "/web/company-console";
  openuiRoot = upstream + "/integrations/company-os-openui";

  openuiModules = importNpmLock.buildNodeModules {
    npmRoot = openuiRoot;
    nodejs = nodejs_22;
  };

  # Version and checksum are pinned in web/company-console/scripts/setup-effectcraft.mjs.
  effectcraft = fetchurl {
    url = "https://github.com/storytold/effectcraft/releases/download/v0.4.0/effectcraft-web-0.4.0.zip";
    sha256 = "68f781094d119ab6428d0d4d50bd8718b8226916c8274345ac268562848ecccf";
  };
in
buildNpmPackage {
  pname = "company-console";
  version = "0-${builtins.substring 0 12 company-os-src.upstreamRev}";

  src = company-os-src;
  sourceRoot = "${company-os-src.name}/web/company-console";

  nodejs = nodejs_22;
  npmDeps = importNpmLock { npmRoot = consoleRoot; };
  npmConfigHook = importNpmLock.npmConfigHook;

  nativeBuildInputs = [ makeWrapper ];

  env.NEXT_TELEMETRY_DISABLED = "1";

  # Only sourceRoot is made writable; the OpenUI build writes next to it.
  postUnpack = ''
    chmod -R u+w "$sourceRoot/../../integrations/company-os-openui"
  '';

  # The same steps as scripts/run-next-with-path.sh build, minus the network.
  buildPhase = ''
    runHook preBuild

    ln -s ${openuiModules}/node_modules ../../integrations/company-os-openui/node_modules
    npm --prefix ../../integrations/company-os-openui run build

    node scripts/setup-effectcraft.mjs ${effectcraft}
    node node_modules/next/dist/bin/next build --webpack
    node scripts/copy-standalone-assets.mjs

    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall

    mkdir -p $out/share
    cp -r .next/standalone $out/share/company-console
    makeWrapper ${lib.getExe nodejs_22} $out/bin/company-console \
      --add-flags $out/share/company-console/server.js \
      --chdir $out/share/company-console

    runHook postInstall
  '';

  meta = {
    description = "Company Console web UI from the pinned upstream commit";
    mainProgram = "company-console";
    platforms = lib.platforms.linux;
  };
}
