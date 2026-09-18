#!/usr/bin/env bash
set -euo pipefail
purge=0
[[ "${1:-}" != "--purge" ]] || purge=1
case "$(uname -s)" in
  Linux) root="${XDG_DATA_HOME:-$HOME/.local/share}/companyos"; config="${XDG_CONFIG_HOME:-$HOME/.config}/companyos"; systemctl --user disable --now companyos-daemon.service 2>/dev/null || true; rm -f "$HOME/.config/systemd/user/companyos-daemon.service" ;;
  Darwin) root="$HOME/Library/Application Support/Company OS"; config="$root/config"; launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.companyos.daemon.plist" 2>/dev/null || true; rm -f "$HOME/Library/LaunchAgents/com.companyos.daemon.plist"; rm -rf -- "$HOME/Applications/Company OS.app" ;;
  *) echo "Use uninstall.ps1 on Windows." >&2; exit 2 ;;
esac
rm -f "$root/bin/companyos" "$root/bin/companyos-daemon"
if [[ "$purge" == 1 ]]; then rm -rf -- "$root" "$config"; echo "Company OS removed, including local sessions."; else echo "Company OS binaries removed; local sessions and policy were kept. Re-run with --purge to delete them."; fi
