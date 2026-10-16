# The machine registry. Each entry needs machines/<name>/configuration.nix
# and, before it can be deployed, secrets/<name>.env.age.
#
#   system        the host's Nix system
#   deployTarget  SSH destination for `nix run .#deploy -- <name>`
#   hostKey       the host's /etc/ssh/ssh_host_ed25519_key.pub; agenix
#                 decrypts with it on the host
#   imageFormat   a key of system.build.images (qemu-efi, raw-efi, amazon,
#                 proxmox, ...) for `nix build .#image-<name>`
{
  example = {
    system = "x86_64-linux";
    deployTarget = "admin@company-os.example.com";
    hostKey = "ssh-ed25519 REPLACE_ME root@example";
    imageFormat = "qemu-efi";
  };
}
