# Login accounts from users/default.nix. Deploy users may switch the system:
# they are trusted by Nix, so `nix run .#deploy` can copy closures, and they
# may sudo without a password, so `nixos-rebuild --sudo` can activate them.
{ lib, ... }:
let
  people = import ../users;
  deployers = lib.attrNames (lib.filterAttrs (_: person: person.deploy or false) people);
  placeholder = key: lib.hasInfix "REPLACE_ME" key;
in
{
  users.mutableUsers = false;

  users.users = lib.mapAttrs (_: person: {
    isNormalUser = true;
    description = person.description or "";
    extraGroups = lib.optional (person.deploy or false) "wheel";
    openssh.authorizedKeys.keys = person.sshKeys;
  }) people;

  nix.settings.trusted-users = deployers;

  security.sudo.wheelNeedsPassword = false;

  assertions = lib.mapAttrsToList (name: person: {
    assertion = person.sshKeys != [ ] && !lib.any placeholder person.sshKeys;
    message = "users/default.nix: ${name} still has a placeholder SSH key; deploying it would lock you out.";
  }) people;
}
