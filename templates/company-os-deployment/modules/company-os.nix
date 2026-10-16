# Company OS on one NixOS host: Postgres with pgvector, the role bootstrap,
# migrations, the API (hsm_console) and the Company Console.
#
# The same units as upstream's docker-compose.company-os.yml, in order:
#
#   postgresql -> company-os-bootstrap -> company-os-migrate
#              -> company-os-api -> company-console
#
# Migrations run in their own unit, as upstream's Fly release_command does, so
# a failed migration fails `nixos-rebuild switch` instead of a crash loop.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.company-os;
  pgPort = toString config.services.postgresql.settings.port;
  share = "${cfg.package}/share/company-os";
  credential = "company-os.env";
  apiHost = if cfg.listenAddress == "0.0.0.0" then "127.0.0.1" else cfg.listenAddress;

  # Loads the credential file and turns the lane passwords into the five
  # database URLs. Startup refuses a missing lane or two lanes that share
  # credentials (upstream DATABASE_ROLE_AND_TERMINAL_RECEIPTS.md).
  withCredentials = pkgs.writeShellScript "company-os-with-credentials" ''
    set -euo pipefail
    set -a
    . "$CREDENTIALS_DIRECTORY/${credential}"
    set +a
    url() { printf 'postgres://%s:%s@127.0.0.1:${pgPort}/${cfg.database}' "$1" "$2"; }
    export HSM_COMPANY_OS_DATABASE_URL=$(url company_runtime_login "$COMPANY_OS_RUNTIME_PASSWORD")
    export HSM_COMPANY_OS_MIGRATION_DATABASE_URL=$(url company_migration_login "$COMPANY_OS_MIGRATION_PASSWORD")
    export HSM_COMPANY_OS_EXECUTOR_DATABASE_URL=$(url company_executor_login "$COMPANY_OS_EXECUTOR_PASSWORD")
    export HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL=$(url company_reconciler_login "$COMPANY_OS_RECONCILER_PASSWORD")
    export HSM_COMPANY_OS_READ_ONLY_DATABASE_URL=$(url company_readonly_login "$COMPANY_OS_READONLY_PASSWORD")
    export HSM_COMPANY_API_BEARER_TOKEN=$COMPANY_OS_API_TOKEN
    unset COMPANY_OS_MIGRATION_PASSWORD COMPANY_OS_RUNTIME_PASSWORD COMPANY_OS_EXECUTOR_PASSWORD \
      COMPANY_OS_RECONCILER_PASSWORD COMPANY_OS_READONLY_PASSWORD COMPANY_OS_VCS_BROKER_PASSWORD \
      COMPANY_OS_API_TOKEN
    exec "$@"
  '';

  # The console needs the API token and nothing else from the file.
  consoleWithToken = pkgs.writeShellScript "company-console-with-token" ''
    set -euo pipefail
    HSM_COMPANY_API_BEARER_TOKEN=$(. "$CREDENTIALS_DIRECTORY/${credential}" && printf %s "$COMPANY_OS_API_TOKEN")
    export HSM_COMPANY_API_BEARER_TOKEN
    exec "$@"
  '';

  hardening = {
    NoNewPrivileges = true;
    PrivateTmp = true;
    PrivateDevices = true;
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectKernelLogs = true;
    ProtectControlGroups = true;
    ProtectClock = true;
    ProtectHostname = true;
    RestrictAddressFamilies = [
      "AF_UNIX"
      "AF_INET"
      "AF_INET6"
    ];
    RestrictNamespaces = true;
    RestrictRealtime = true;
    RestrictSUIDSGID = true;
    LockPersonality = true;
    SystemCallArchitectures = "native";
    CapabilityBoundingSet = "";
    UMask = "0077";
  };

  apiEnvironment = {
    HOME = "/var/lib/company-os";
    HSM_DATA_DIR = "/var/lib/company-os";
    HSM_LOG_DIR = "/var/log/company-os";
    HSM_COMPANY_OS_AUTO_MIGRATE = "0";
  }
  // cfg.settings;

  apiService = {
    after = [ "company-os-bootstrap.service" ];
    requires = [ "company-os-bootstrap.service" ];
    environment = apiEnvironment;
    serviceConfig = hardening // {
      User = "company-os";
      Group = "company-os";
      StateDirectory = "company-os";
      StateDirectoryMode = "0700";
      LogsDirectory = "company-os";
      WorkingDirectory = share;
      LoadCredential = [ "${credential}:${cfg.environmentFile}" ];
    };
  };
in
{
  options.services.company-os = {
    enable = lib.mkEnableOption "Company OS";

    package = lib.mkPackageOption pkgs "company-os" { };

    consolePackage = lib.mkPackageOption pkgs "company-console" { };

    environmentFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = ''
        Credentials in KEY=value form, readable by root only: the six
        COMPANY_OS_*_PASSWORD lane passwords, COMPANY_OS_API_TOKEN and any
        provider keys such as OPENROUTER_API_KEY. Values must be shell-safe;
        `nix run .#init-secrets` writes hex. Never a path in the Nix store
        outside tests.
      '';
    };

    database = lib.mkOption {
      type = lib.types.str;
      default = "hsm_company_os";
      description = "Postgres database name.";
    };

    listenAddress = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1";
      description = "Address the API and console listen on. Put a TLS proxy in front for remote access.";
    };

    apiPort = lib.mkOption {
      type = lib.types.port;
      default = 3847;
    };

    console = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Run the Company Console next to the API.";
      };
      port = lib.mkOption {
        type = lib.types.port;
        default = 3050;
      };
    };

    settings = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      description = ''
        Non-secret environment for hsm_console. Defaults follow upstream's
        docker-compose.company-os.yml. Secrets belong in environmentFile.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.environmentFile != null;
        message = "services.company-os.environmentFile is not set. Run: nix run .#init-secrets -- <machine>";
      }
    ];

    warnings = lib.optional (
      cfg.environmentFile != null && lib.hasPrefix builtins.storeDir (toString cfg.environmentFile)
    ) "services.company-os.environmentFile is in the world-readable Nix store; use an agenix secret outside tests.";

    services.company-os.settings = lib.mapAttrs (_: lib.mkDefault) {
      RUST_LOG = "info";
      APP_ENV = "production";
      COMPANY_OS_PROFILE = "companion";
      HSM_COMPANY_OS_COMPANION = "1";
      HSM_OPTIONAL_BACKGROUND_WORKERS = "0";
      HSM_MEMORY_EMBED_ENABLED = "0";
      HSM_COMPANY_OS_ALLOW_DEGRADED = "1";
      HSM_COMPANY_LLM_MAX_CONCURRENT = "4";
      HSM_TELEMETRY = "0";
      # Model-authored shell needs a Docker execution boundary and fails
      # closed without one. Enable virtualisation.docker and grant the
      # company-os user access only if you want that tool.
      HSM_DOCKER_BASH = "1";
      HSM_DOCKER_BASH_NETWORK = "none";
      HSM_CHAT_SAFETY_FAIL_CLOSED = "1";
      HSM_STRICT_SECURITY_MODE = "1";
      HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD = "25";
      HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD = "250";
      HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS = "200";
      HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN = "200000";
      HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD = "0.002";
      HSM_OTEL_LEDGER_PROJECTION = "0";
    };

    users.users.company-os = {
      isSystemUser = true;
      group = "company-os";
    };
    users.groups.company-os = { };

    services.postgresql = {
      enable = true;
      # pgvector, as upstream's compose file: the memory substrate migration
      # declares vector(768) columns.
      package = pkgs.postgresql_16;
      extensions = ps: [ ps.pgvector ];
      ensureDatabases = [ cfg.database ];
    };

    # Cluster roles, then the extensions the non-superuser migration owner
    # cannot create. Idempotent; runs before every start.
    systemd.services.company-os-bootstrap = {
      description = "Company OS database roles and extensions";
      after = [
        "postgresql.service"
        "postgresql-setup.service"
      ];
      requires = [
        "postgresql.service"
        "postgresql-setup.service"
      ];
      path = [
        config.services.postgresql.package
        pkgs.bash
        pkgs.coreutils
      ];
      environment = {
        POSTGRES_USER = "postgres";
        POSTGRES_DB = cfg.database;
      };
      script = ''
        set -a
        . "$CREDENTIALS_DIRECTORY/${credential}"
        set +a
        bash ${share}/infrastructure/docker/postgres-init/10-company-os-roles.sh
        psql -v ON_ERROR_STOP=1 --dbname ${cfg.database} \
          -c 'CREATE EXTENSION IF NOT EXISTS vector' \
          -c 'CREATE EXTENSION IF NOT EXISTS pgcrypto'
      '';
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        User = "postgres";
        LoadCredential = [ "${credential}:${cfg.environmentFile}" ];
      };
    };

    systemd.services.company-os-migrate = lib.recursiveUpdate apiService {
      description = "Company OS migrations";
      wantedBy = [ "multi-user.target" ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${withCredentials} ${lib.getExe cfg.package} --migrate-only";
      };
    };

    systemd.services.company-os-api = lib.recursiveUpdate apiService {
      description = "Company OS API (hsm_console)";
      wantedBy = [ "multi-user.target" ];
      after = [ "company-os-migrate.service" ];
      requires = [ "company-os-migrate.service" ];
      serviceConfig = {
        ExecStart = "${withCredentials} ${lib.getExe cfg.package} --host ${cfg.listenAddress} --port ${toString cfg.apiPort}";
        Restart = "on-failure";
        RestartSec = 5;
      };
    };

    systemd.services.company-console = lib.mkIf cfg.console.enable {
      description = "Company Console";
      wantedBy = [ "multi-user.target" ];
      after = [ "company-os-api.service" ];
      wants = [ "company-os-api.service" ];
      environment = {
        NODE_ENV = "production";
        NEXT_TELEMETRY_DISABLED = "1";
        HOSTNAME = cfg.listenAddress;
        PORT = toString cfg.console.port;
        HSM_CONSOLE_URL = "http://${apiHost}:${toString cfg.apiPort}";
      };
      serviceConfig = hardening // {
        DynamicUser = true;
        ExecStart = "${consoleWithToken} ${lib.getExe cfg.consolePackage}";
        LoadCredential = [ "${credential}:${cfg.environmentFile}" ];
        Restart = "on-failure";
        RestartSec = 5;
      };
    };
  };
}
