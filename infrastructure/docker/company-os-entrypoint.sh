#!/bin/sh
set -eu

# Release provenance is embedded in hsm_console by the verified image build.
# Startup never manufactures unpublished-migration authorization.
exec "$@"
