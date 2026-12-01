# One Company OS host. Copy this directory to add a machine, then register it
# in machines/default.nix.
{ ... }:
{
  imports = [ ./hardware.nix ];

  # Credentials come from secrets/example.env.age (lib/default.nix wires it).
  services.company-os.enable = true;

  # The API and console listen on 127.0.0.1. Reach the console with
  #   ssh -L 3050:127.0.0.1:3050 admin@company-os.example.com
  # or publish it behind TLS. Accepting the ACME terms is your decision:
  #
  # security.acme = { acceptTerms = true; defaults.email = "ops@example.com"; };
  # services.nginx = {
  #   enable = true;
  #   recommendedProxySettings = true;
  #   recommendedTlsSettings = true;
  #   virtualHosts."company-os.example.com" = {
  #     forceSSL = true;
  #     enableACME = true;
  #     locations."/".proxyPass = "http://127.0.0.1:3050";
  #   };
  # };
  # networking.firewall.allowedTCPPorts = [ 80 443 ];

  system.stateVersion = "26.05";
}
