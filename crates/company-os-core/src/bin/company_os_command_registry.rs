use std::env;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use company_os_core::command_registry::CommandRegistry;
use serde_json::json;

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "validate".to_owned());
    if command != "validate" {
        bail!("unsupported registry command {command:?}; expected `validate`");
    }

    let root = repository_root();
    let registry_path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("config/company-os-command-registry.v1.json"));
    if args.next().is_some() {
        bail!("usage: company-os registry validate [registry-path]");
    }

    let registry = CommandRegistry::load(&registry_path)?;
    let report = registry.validate(&root);
    let ok = report.is_ok();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema": "hsm.company_os.command_registry.validation.v1",
            "ok": ok,
            "registry": display_path(&registry_path, &root),
            "registered_commands": registry.commands.len(),
            "errors": report.errors,
        }))?
    );

    if !ok {
        bail!("command registry validation failed");
    }
    Ok(())
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root must exist")
}

fn display_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}
