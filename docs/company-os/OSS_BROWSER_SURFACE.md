# Packaged OSS browser surface

The Company Console has a reproducible non-terminal OSS package independent of
the signed desktop release lane:

```sh
npm --prefix web/company-console run package:oss
npm --prefix web/company-console run verify:oss
```

The build uses Next.js standalone output, copies browser assets and the public
directory, and writes `dist/company-os-console-oss/`. The package contains the
Apache-2.0 license, browser startup instructions, and a deterministic
`manifest.json` with a SHA-256 digest and byte length for every payload file.
The verifier fails on a missing, changed, or truncated payload.

Run the packaged browser surface with Node.js 20 or newer:

```sh
cd web/company-console/dist/company-os-console-oss
HOST=127.0.0.1 PORT=3050 node server.js
```

This artifact is an open browser surface. It does not claim Apple signing,
notarization, or clean-machine evidence for the separate desktop distribution
gate in `docs/company-os/supported-capabilities.json`.
