#!/usr/bin/env python3
"""Run the production OAuth pure contracts without linking the monolithic runtime.

Uses an isolated temporary manifest and cached Cargo dependencies. The source is
included directly (session_core is extracted verbatim); no implementation copy
is maintained. Optional --catalog tests a saved pre-change catalog for red proof.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--catalog", type=Path)
args = parser.parse_args()
catalog = args.catalog or root / "src/company_os/account_connectors/catalog.rs"
oauth = root / "src/company_os/connector_oauth.rs"
providers = root / "src/company_os/connector_oauth/providers.rs"
source = oauth.read_text()
session = source.split("mod session_core {", 1)[1].split("\nuse super::account_connectors::", 1)[0].rstrip()
assert session.endswith("}")
client = source.split("// No Debug: this value", 1)[1].split("struct Setup", 1)[0]
client = "// No Debug: this value" + client
pending = "struct PendingGrant" + source.split("struct PendingGrant", 1)[1].split("#[derive(Deserialize)]", 1)[0]
valid_config = "fn valid_config_value" + source.split("fn valid_config_value", 1)[1].split("\n}\n", 1)[0] + "\n}"
openapi = (root / "src/company_os/openapi_connector.rs").read_text()
request_contract = "#[derive(Debug)]\nstruct NativeOAuthAccountSelection" + openapi.split("#[derive(Debug)]\nstruct NativeOAuthAccountSelection", 1)[1].split("// No Debug/Serialize:", 1)[0]
percent_encode = "fn percent_encode" + openapi.split("fn percent_encode", 1)[1].split("\nfn sanitize_tool_key", 1)[0]
with tempfile.TemporaryDirectory(prefix="company-os-oauth-contract-") as temp:
    workspace = Path(temp)
    (workspace / "Cargo.toml").write_text('''[package]
name = "company-os-oauth-contract-check"
version = "0.0.0"
edition = "2021"
[workspace]
[lib]
path = "lib.rs"
[dependencies]
serde_json = "1"
serde = { version = "1", features = ["derive"] }
url = "2"
axum = "0.7"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
uuid = { version = "1", features = ["v4"] }
''')
    (workspace / "lib.rs").write_text(f'''#![allow(dead_code)]
mod company_os {{
    #[path = "{catalog.resolve()}"] pub mod account_connectors;
    mod connector_oauth {{
        use std::sync::{{Arc, Mutex}};
        use std::time::{{Duration, Instant}};
        use serde::{{Deserialize, Serialize}};
        use serde_json::Value;
        use axum::{{extract::{{Extension, Path, RawQuery}}, http::StatusCode, response::{{Html, IntoResponse, Response}}}};
        type PendingSessions = Arc<Mutex<session_core::Sessions<PendingGrant, Value>>>;
        {client}
        {pending}
        {valid_config}
        mod session_core {{ {session}
        #[path = "{providers}"] mod providers;
        #[path = "{oauth.parent / 'connector_oauth/server_callback.rs'}"] mod server_callback;
    }}
    mod openapi_contract {{
        use serde_json::{{json,Value}};
        use uuid::Uuid;
        {request_contract}
        {percent_encode}
    }}
}}
''')
    env = os.environ.copy()
    env.update(RUSTC_WRAPPER="", CARGO_BUILD_RUSTC_WRAPPER="", CARGO_INCREMENTAL="0",
               CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0",
               CARGO_TARGET_DIR=str(root / "target/oauth-contract-check"))
    raise SystemExit(subprocess.run(["cargo", "test", "--offline", "--manifest-path", str(workspace / "Cargo.toml")], env=env).returncode)
