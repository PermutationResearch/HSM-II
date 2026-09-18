# Install Company OS

For a public release:

```sh
curl -fsSL https://get.companyos.app/install.sh | sh
```

For an organization-managed device:

```sh
curl -fsSL https://get.companyos.app/install.sh | sh -s -- --org acme --token "$TOKEN"
```

The installer verifies a signed bundle, creates private local directories,
installs the user service, and prints a six-line success card. It fails closed
when its pinned signing key, manifest signature, or payload checksums do not
match. It does not overwrite a Git checkout or an existing workspace.

For air-gapped installations, use the release bundle:

```sh
sh install.sh --bundle companyos-bundle-<version>-<os>-<arch>.tar.gz
```

Run `companyos status`, then `companyos doctor`. `companyos doctor --fix`
creates missing private directories and the default local policy; it never
installs an unapproved harness. `companyos adapters list` shows adapters, and
the native connection gallery will use the same registry when that Phase 1
surface ships.

In personal mode telemetry is off. `companyos telemetry explain` states the
visible policy and the categories that are rejected from telemetry.
