# The migration release manifest that hsm_console embeds at compile time.
#
# Without it, a release binary looks for its source checkout at runtime to
# prove each pending migration is published, finds none, and refuses to
# migrate. Upstream's image build writes the manifest after fetching
# origin/main (infrastructure/docker/verify-migration-release.sh). The Nix
# sandbox cannot reach the private repository, so here the locked commit
# stands in for published_main, and `nix run .#deploy` runs that upstream
# verifier over the network before it switches a host.
#
# Format and checksums match the upstream script exactly: sqlx checksums are
# SHA-384 of each migration file.
{
  runCommand,
  upstream,
  rev,
}:
runCommand "company-os-migration-manifest-${builtins.substring 0 12 rev}" { } ''
  {
    printf 'hsm.company_os.migration_release.v1\nrelease_commit\t%s\npublished_main\t%s\n' ${rev} ${rev}
    for migration in ${upstream}/migrations/*.sql; do
      if [ ! -f "$migration" ] || [ -L "$migration" ]; then
        echo "migration must be a regular file: $migration" >&2
        exit 1
      fi
      file=$(basename "$migration")
      version=''${file%%__*}
      case "$version" in
        *[!0-9]* | "") echo "invalid migration version: $file" >&2; exit 1 ;;
      esac
      checksum=$(sha384sum "$migration")
      printf 'migration\t%s\t%s\t%s\n' "$version" "$file" "''${checksum%% *}"
    done
  } > $out
''
