# This fork's package overrides. Applied last, so anything here wins over
# nixpkgs and over the Company OS overlay, everywhere at once.
#
# Examples:
#
#   # Build Company OS without the OpenTelemetry exporter.
#   company-os = prev.company-os.overrideAttrs (old: {
#     buildFeatures = [ "full" ];
#   });
#
#   # Patch a nixpkgs dependency for every package that uses it.
#   openssl = prev.openssl.overrideAttrs (old: {
#     patches = (old.patches or [ ]) ++ [ ../patches/openssl/0001-example.patch ];
#   });
final: prev: { }
