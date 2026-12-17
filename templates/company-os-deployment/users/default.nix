# People who can log in to this deployment's machines.
#
#   deploy = true   wheel, passwordless sudo, Nix trusted user; can run
#                   `nix run .#deploy`. Their keys also decrypt secrets/.
#
# Replace the placeholder with your own public key (`cat ~/.ssh/id_ed25519.pub`).
# Evaluation refuses a machine while any placeholder remains.
{
  admin = {
    description = "Deployment administrator";
    deploy = true;
    sshKeys = [
      "ssh-ed25519 REPLACE_ME admin@workstation"
    ];
  };
}
