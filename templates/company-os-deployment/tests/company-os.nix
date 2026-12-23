# Boots the Company OS module in a VM with the deployment's own package set
# and checks the whole chain: roles, extensions, migrations, API health and
# the console proxying an authenticated request.
#
#   nix build .#checks.x86_64-linux.vm-company-os -L
#   nix run .#checks.x86_64-linux.vm-company-os.driverInteractive
{ pkgs, self }:
let
  # Test-only credentials. A store path is world-readable; the module warns
  # when a real host points at one.
  testToken = "0000000000000000000000000000000000000000000000000000000000000001";
  credentials = pkgs.writeText "company-os-test.env" ''
    COMPANY_OS_MIGRATION_PASSWORD=1111111111111111111111111111111111111111111111111111111111111111
    COMPANY_OS_RUNTIME_PASSWORD=2222222222222222222222222222222222222222222222222222222222222222
    COMPANY_OS_EXECUTOR_PASSWORD=3333333333333333333333333333333333333333333333333333333333333333
    COMPANY_OS_RECONCILER_PASSWORD=4444444444444444444444444444444444444444444444444444444444444444
    COMPANY_OS_READONLY_PASSWORD=5555555555555555555555555555555555555555555555555555555555555555
    COMPANY_OS_VCS_BROKER_PASSWORD=6666666666666666666666666666666666666666666666666666666666666666
    COMPANY_OS_API_TOKEN=${testToken}
  '';
in
pkgs.testers.runNixOSTest {
  name = "company-os";

  nodes.server = {
    imports = [ self.nixosModules.company-os ];
    environment.systemPackages = [ pkgs.curl ];
    services.company-os = {
      enable = true;
      environmentFile = credentials;
    };
    virtualisation = {
      memorySize = 4096;
      cores = 2;
      diskSize = 4096;
    };
  };

  testScript = ''
    server.wait_for_unit("company-os-bootstrap.service")
    server.succeed(
        "runuser -u postgres -- psql -d hsm_company_os -tAc "
        "\"select count(*) from pg_roles where rolname in ('company_migration_login', "
        "'company_runtime_login', 'company_executor_login', 'company_reconciler_login', "
        "'company_readonly_login', 'hsm_vcs_broker_login')\" | grep -qx 6"
    )
    server.succeed(
        "runuser -u postgres -- psql -d hsm_company_os -tAc "
        "\"select count(*) from pg_extension where extname in ('vector', 'pgcrypto')\" | grep -qx 2"
    )

    server.wait_for_unit("company-os-migrate.service", timeout=600)
    server.wait_for_unit("company-os-api.service")
    server.wait_until_succeeds("curl -fsS http://127.0.0.1:3847/api/company/health", timeout=300)

    with subtest("the API answers the bearer token and refuses requests without it"):
        server.succeed(
            "curl -fsS -H 'Authorization: Bearer ${testToken}' "
            "http://127.0.0.1:3847/api/company/companies"
        )
        status = server.succeed(
            "curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:3847/api/company/companies"
        )
        assert status != "200", "an unauthenticated request was served"

    with subtest("the console serves and reaches the API"):
        server.wait_for_unit("company-console.service")
        server.wait_until_succeeds("curl -fsS -o /dev/null http://127.0.0.1:3050/", timeout=120)
        server.succeed("curl -fsS http://127.0.0.1:3050/api/company/health")
  '';
}
