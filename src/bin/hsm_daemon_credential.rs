//! `hsm_daemon_credential` — provision daemon service identities.
//!
//! Bead `hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.5`.
//!
//! ```text
//! USAGE:
//!   hsm_daemon_credential mint   <company-uuid> <device-id> <agent-ref> [--rotate] [--expires-days N]
//!   hsm_daemon_credential revoke <company-uuid> <device-id> <agent-ref>
//!   hsm_daemon_credential list   <company-uuid>
//! ```
//!
//! # Why a CLI and not an admin endpoint
//!
//! Daemon authentication was moved off the shared Company API bearer onto
//! per-identity credentials. That closed the forgery hole and opened an
//! operational one: with nothing able to mint a credential, every daemon
//! mutation fails closed forever. This is the provisioning half.
//!
//! It is deliberately not an HTTP route. Minting a service identity is an
//! operator act whose authority is shell plus database access — the same bar
//! that already provisions a company. An admin endpoint would need its own
//! authority answered, which is exactly the regress this bead ends.
//!
//! # This connects like every other Company OS binary
//!
//! `connect_optional` applies pending ledger migrations unless
//! `HSM_COMPANY_OS_AUTO_MIGRATE=0`, so even the read-only `list` can migrate as
//! a side effect. That is the repo-wide convention rather than something this
//! tool chose, and diverging would make it the anomaly — but it is surprising
//! enough to say out loud. Export `HSM_COMPANY_OS_AUTO_MIGRATE=0` when you want
//! to inspect a ledger without touching its schema.
//!
//! # Handling the secret
//!
//! Only the SHA-256 digest is stored, so the plaintext is printed once and is
//! then unrecoverable — losing it means rotating. It goes to STDOUT alone so it
//! can be piped to a secret store without the surrounding prose; everything
//! else goes to STDERR.

use anyhow::{anyhow, Context, Result};
use hyper_stigmergy::company_os::daemon_auth::{
    list_daemon_credentials, mint_daemon_credential, revoke_daemon_credential,
};
use uuid::Uuid;

const USAGE: &str = "\
hsm_daemon_credential — provision daemon service identities

USAGE:
  hsm_daemon_credential mint   <company-uuid> <device-id> <agent-ref> [--rotate] [--expires-days N]
  hsm_daemon_credential revoke <company-uuid> <device-id> <agent-ref>
  hsm_daemon_credential list   <company-uuid>

NOTES:
  mint prints the token to stdout exactly once; only its digest is stored.
  --rotate is required to replace a credential that is still active, because
  doing so stops the running daemon's current token immediately.
";

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        eprint!("{USAGE}");
        std::process::exit(2);
    };

    // Usage is answered before any connection: `--help` must not fail because
    // the database is unreachable or unconfigured, which is exactly what
    // happens if this sits after `connect_optional`.
    if matches!(command, "-h" | "--help" | "help") {
        print!("{USAGE}");
        return Ok(());
    }

    let pool = company_os_core::database::connect_optional()
        .await?
        .ok_or_else(|| anyhow!("HSM_COMPANY_OS_DATABASE_URL is required (see .env.example)"))?;

    let result = match command {
        "mint" => mint(&pool, &args).await,
        "revoke" => revoke(&pool, &args).await,
        "list" => list(&pool, &args).await,
        other => Err(anyhow!("unknown command {other:?}\n\n{USAGE}")),
    };

    pool.close().await;
    result
}

fn company_arg(args: &[String], index: usize, what: &str) -> Result<Uuid> {
    let raw = args
        .get(index)
        .ok_or_else(|| anyhow!("missing {what}\n\n{USAGE}"))?;
    Uuid::parse_str(raw).with_context(|| format!("{what} must be a UUID, got {raw:?}"))
}

fn text_arg<'a>(args: &'a [String], index: usize, what: &str) -> Result<&'a str> {
    let raw = args
        .get(index)
        .map(String::as_str)
        .ok_or_else(|| anyhow!("missing {what}\n\n{USAGE}"))?;
    if raw.trim().is_empty() {
        return Err(anyhow!("{what} must not be blank"));
    }
    Ok(raw)
}

async fn mint(pool: &sqlx::PgPool, args: &[String]) -> Result<()> {
    let company_id = company_arg(args, 1, "<company-uuid>")?;
    let device_id = text_arg(args, 2, "<device-id>")?;
    let agent_ref = text_arg(args, 3, "<agent-ref>")?;
    let rotate = args.iter().any(|arg| arg == "--rotate");

    let expires_at = match args.iter().position(|arg| arg == "--expires-days") {
        None => None,
        Some(flag) => {
            let days: i64 = args
                .get(flag + 1)
                .ok_or_else(|| anyhow!("--expires-days needs a number of days"))?
                .parse()
                .context("--expires-days must be a whole number of days")?;
            if days <= 0 {
                return Err(anyhow!("--expires-days must be positive"));
            }
            let delta = chrono::Duration::try_days(days)
                .ok_or_else(|| anyhow!("--expires-days is too large"))?;
            let at = chrono::Utc::now()
                .checked_add_signed(delta)
                .ok_or_else(|| anyhow!("--expires-days is too large"))?;
            Some(at)
        }
    };

    let minted = mint_daemon_credential(pool, company_id, device_id, agent_ref, expires_at, rotate)
        .await
        .map_err(|error| anyhow!("{error}"))?;

    eprintln!(
        "{} credential {} for {device_id}/{agent_ref}",
        if minted.rotated { "Rotated" } else { "Minted" },
        minted.credential_id
    );
    if let Some(at) = expires_at {
        eprintln!("Expires: {at}");
    }
    if minted.rotated {
        eprintln!("The previous token stopped working immediately.");
    }
    eprintln!("Token is shown once and is not recoverable — store it now:");
    // Stdout carries the secret and nothing else, so `... | secret-store add`
    // works without stripping prose.
    println!("{}", minted.token);
    Ok(())
}

async fn revoke(pool: &sqlx::PgPool, args: &[String]) -> Result<()> {
    let company_id = company_arg(args, 1, "<company-uuid>")?;
    let device_id = text_arg(args, 2, "<device-id>")?;
    let agent_ref = text_arg(args, 3, "<agent-ref>")?;
    let id = revoke_daemon_credential(pool, company_id, device_id, agent_ref)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    eprintln!("Revoked credential {id} for {device_id}/{agent_ref}");
    Ok(())
}

async fn list(pool: &sqlx::PgPool, args: &[String]) -> Result<()> {
    let company_id = company_arg(args, 1, "<company-uuid>")?;
    let rows = list_daemon_credentials(pool, company_id)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    if rows.is_empty() {
        eprintln!("No daemon credentials for {company_id}");
        return Ok(());
    }
    println!(
        "{:<28} {:<28} {:<9} {:<26} LAST USED",
        "DEVICE", "AGENT", "STATUS", "EXPIRES"
    );
    for row in rows {
        println!(
            "{:<28} {:<28} {:<9} {:<26} {}",
            row.device_id,
            row.agent_ref,
            row.status,
            row.expires_at
                .map_or_else(|| "-".to_owned(), |at| at.to_rfc3339()),
            row.last_used_at
                .map_or_else(|| "never".to_owned(), |at| at.to_rfc3339()),
        );
    }
    Ok(())
}
