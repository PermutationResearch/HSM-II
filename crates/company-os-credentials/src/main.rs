use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use company_os_credentials::{
    binding_paths_from_environment, resolve_binding, resolve_desktop_agent_binding,
};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(
    name = "company-os-credentials",
    about = "Protected Company OS credential and principal-binding operations"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Resolve the protected principal binding selected by local Company OS state.
    ResolveBinding {
        /// Optional admitted company identifier to match against the binding.
        company_id: Option<Uuid>,
        /// Select the separate task worker belonging to an admitted desktop run.
        #[arg(long, requires = "company_id")]
        desktop_agent_principal: Option<String>,
    },
}

fn main() {
    if let Err(error) = run() {
        eprintln!("company-os-credentials: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let repository_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .context("repository root must exist")?;
    match cli.command {
        Command::ResolveBinding {
            company_id,
            desktop_agent_principal,
        } => {
            let paths = binding_paths_from_environment(&repository_root)?;
            let binding = match desktop_agent_principal {
                Some(principal) => resolve_desktop_agent_binding(
                    &paths,
                    company_id.context("desktop task binding requires a company")?,
                    &principal,
                )?,
                None => resolve_binding(&paths, company_id)?,
            };
            println!("{}", binding.display());
        }
    }
    Ok(())
}
