//! Typed Company OS database backup and restore.
//!
//! The shell implementations owned three things that do not belong in shell:
//! the canonical cluster role graph (duplicated verbatim in both scripts), the
//! safety invariants around the artifact files, and the ordering of the checks
//! that make a restore refuse rather than half-apply. The role graph now lives
//! in `company_os_core::cluster_roles`; this binary owns the process
//! orchestration and the file safety, and the command runner owns timeout,
//! retry, idempotency, approval, and the receipt.
//!
//! `pg_dump` and `psql` are still the implementations. Replacing them was never
//! the point: the point is that their invariants are typed, tested, and stated
//! once.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use company_os_core::cluster_roles::{role_ddl, role_names, verify_cluster_roles};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The shell default. Kept so the compatibility path behaves identically when
/// no lane URL is exported.
const DEFAULT_DATABASE_URL: &str = "postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os";
const DATABASE_URL_ENV: &str = "HSM_COMPANY_OS_DATABASE_URL";

#[derive(Debug, Parser)]
#[command(
    name = "company-os-db",
    about = "Company OS database backup and restore"
)]
struct Cli {
    #[command(subcommand)]
    command: DbCommand,
}

#[derive(Debug, Subcommand)]
enum DbCommand {
    /// Capture the canonical role graph plus a plain SQL data dump.
    Backup(BackupArgs),
    /// Restore a role graph and data dump into an empty database.
    Restore(RestoreArgs),
    /// Print the canonical role artifact. A caller that streams `pg_dump`
    /// elsewhere pairs it with this output under the `<name>.roles.sql` name
    /// that `restore` expects.
    Roles,
}

#[derive(Debug, Args)]
struct BackupArgs {
    /// Destination `.sql` path. The role artifact is written beside it as
    /// `<name>.roles.sql`. Defaults to `backups/hsm_company_os_<timestamp>.sql`.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Positional form of `--output`, kept for the compatibility path.
    positional_output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RestoreArgs {
    /// Dump produced by `backup`; `.sql` or `.sql.gz`.
    #[arg(long)]
    input: PathBuf,
    /// Target database URL. Must be empty of user objects and canonical roles.
    #[arg(long)]
    target: String,
    /// Accepted for compatibility with the shell interface; confirmation is the
    /// caller's responsibility, and the emptiness checks below are the guard.
    #[arg(long, default_value_t = false)]
    yes: bool,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("company-os-db: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build runtime")?;
    match Cli::parse().command {
        DbCommand::Backup(args) => runtime.block_on(backup(args)),
        DbCommand::Restore(args) => runtime.block_on(restore(args)),
        DbCommand::Roles => {
            print!("{}", role_ddl());
            Ok(())
        }
    }
}

async fn connect(url: &str) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await
        .context("connect to the database (URL redacted)")
}

fn require_tool(tool: &str) -> Result<()> {
    let found = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {tool}"))
        .output()
        .with_context(|| format!("probe for {tool}"))?;
    if !found.status.success() {
        bail!("{tool} is required (install PostgreSQL 16 client tools)");
    }
    Ok(())
}

/// Refuse a path that exists or is a symlink. `symlink_metadata` does not
/// follow the link, so a dangling symlink is still caught.
fn refuse_existing_or_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!(
            "refusing to overwrite existing or symlink backup target: {}",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

fn roles_path_for(backup: &Path) -> PathBuf {
    let text = backup.to_string_lossy();
    let stem = text.strip_suffix(".sql").unwrap_or(&text);
    PathBuf::from(format!("{stem}.roles.sql"))
}

async fn backup(args: BackupArgs) -> Result<()> {
    let url = std::env::var(DATABASE_URL_ENV).unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_owned());
    require_tool("psql")?;
    require_tool("pg_dump")?;

    let backup_file = args.output.or(args.positional_output).unwrap_or_else(|| {
        PathBuf::from("backups").join(format!(
            "hsm_company_os_{}.sql",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        ))
    });
    let roles_file = roles_path_for(&backup_file);
    let directory = backup_file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&directory)
        .with_context(|| format!("create backup directory {}", directory.display()))?;
    if fs::symlink_metadata(&directory)
        .with_context(|| format!("inspect {}", directory.display()))?
        .file_type()
        .is_symlink()
    {
        bail!(
            "backup directory must not be a symlink: {}",
            directory.display()
        );
    }
    refuse_existing_or_symlink(&backup_file)?;
    refuse_existing_or_symlink(&roles_file)?;

    // Verify before capturing: a drifted cluster must not become a portable
    // artifact that would recreate the drift on restore.
    let pool = connect(&url).await?;
    verify_cluster_roles(&pool).await?;
    pool.close().await;

    eprintln!("Backing up Company OS database (source URL redacted)");
    let data_temp = directory.join(format!(".company-os-data.{}", std::process::id()));
    let roles_temp = directory.join(format!(".company-os-roles.{}", std::process::id()));
    let result = capture(&url, &data_temp, &roles_temp).await;
    if result.is_err() {
        let _ = fs::remove_file(&data_temp);
        let _ = fs::remove_file(&roles_temp);
    }
    result?;

    // Publish only after both artifacts are complete, so a failed run never
    // leaves a half-written backup that looks restorable.
    fs::rename(&roles_temp, &roles_file)
        .with_context(|| format!("publish {}", roles_file.display()))?;
    fs::rename(&data_temp, &backup_file)
        .with_context(|| format!("publish {}", backup_file.display()))?;
    println!(
        "Backup complete: {} and {}",
        roles_file.display(),
        backup_file.display()
    );
    Ok(())
}

async fn capture(url: &str, data_temp: &Path, roles_temp: &Path) -> Result<()> {
    write_private(roles_temp, role_ddl().as_bytes())?;
    // pg_dump truncates an existing --file rather than recreating it, so
    // creating it owner-only first is what keeps the dump owner-only. Letting
    // pg_dump create it would apply the process umask and publish every
    // company's data world-readable.
    write_private(data_temp, b"")?;
    let dump = Command::new("pg_dump")
        .arg("--dbname")
        .arg(url)
        .arg("--file")
        .arg(data_temp)
        .output()
        .context("spawn pg_dump")?;
    if !dump.status.success() {
        bail!(
            "pg_dump failed: {}",
            String::from_utf8_lossy(&dump.stderr).trim()
        );
    }
    // A dump with no GRANT statements has lost the ACL graph the role artifact
    // exists to pair with, and would restore a cluster with no privileges.
    let captured =
        fs::read_to_string(data_temp).with_context(|| format!("read {}", data_temp.display()))?;
    if !captured.lines().any(|line| line.starts_with("GRANT ")) {
        bail!("data dump contains no GRANT statements");
    }
    Ok(())
}

async fn restore(args: RestoreArgs) -> Result<()> {
    let _ = args.yes;
    if !args.input.is_file() {
        bail!("--input must name an existing dump");
    }
    let input = args.input.to_string_lossy().to_string();
    let compressed = if input.ends_with(".sql.gz") {
        true
    } else if input.ends_with(".sql") {
        false
    } else {
        bail!("--input must end in .sql or .sql.gz");
    };
    let stem = input
        .strip_suffix(".sql.gz")
        .or_else(|| input.strip_suffix(".sql"))
        .expect("suffix checked above");
    let roles_file = PathBuf::from(format!("{stem}.roles.sql"));
    if !roles_file.is_file() {
        bail!("role dump missing: {}", roles_file.display());
    }
    require_tool("psql")?;
    if compressed {
        require_tool("gzip")?;
        let integrity = Command::new("gzip")
            .arg("-t")
            .arg(&args.input)
            .output()
            .context("spawn gzip -t")?;
        if !integrity.status.success() {
            bail!("compressed database dump failed integrity validation");
        }
    }

    let pool = connect(&args.target).await?;
    // An empty public schema is allowed. Any user relation/routine/type/schema
    // or non-default extension means this is not a fresh restore target.
    let existing: i64 = sqlx::query_scalar(
        r#"SELECT (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
                    WHERE n.nspname NOT IN ('pg_catalog','information_schema')
                      AND n.nspname !~ '^pg_(toast|temp)')
                + (SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace
                    WHERE n.nspname NOT IN ('pg_catalog','information_schema')
                      AND n.nspname !~ '^pg_(toast|temp)')
                + (SELECT count(*) FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace
                    WHERE n.nspname NOT IN ('pg_catalog','information_schema')
                      AND n.nspname !~ '^pg_(toast|temp)' AND t.typtype IN ('d','e','r'))
                + (SELECT count(*) FROM pg_namespace
                    WHERE nspname NOT IN ('public','pg_catalog','information_schema')
                      AND nspname !~ '^pg_(toast|temp)')
                + (SELECT count(*) FROM pg_extension WHERE extname <> 'plpgsql')"#,
    )
    .fetch_one(&pool)
    .await
    .context("inspect restore target")?;
    if existing != 0 {
        bail!(
            "refusing nonempty target ({existing} user objects/extensions); restore into a fresh database"
        );
    }
    let conflicts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_roles WHERE rolname = ANY($1)")
            .bind(role_names())
            .fetch_one(&pool)
            .await
            .context("inspect canonical roles on the restore target")?;
    if conflicts != 0 {
        bail!("refusing conflicting preexisting roles ({conflicts} canonical names already exist)");
    }

    eprintln!("Restoring Company OS backup (target URL redacted)");
    run_psql_file(&args.target, &roles_file)?;
    // Verify what was actually created rather than trusting the artifact.
    verify_cluster_roles(&pool).await?;

    if compressed {
        let status = Command::new("sh")
            .arg("-c")
            .arg("gzip -dc \"$1\" | psql \"$2\" -v ON_ERROR_STOP=1 >/dev/null")
            .arg("sh")
            .arg(&args.input)
            .arg(&args.target)
            .status()
            .context("spawn gzip | psql")?;
        if !status.success() {
            bail!("restoring the compressed dump failed");
        }
    } else {
        run_psql_file(&args.target, &args.input)?;
    }

    let tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables WHERE table_schema='public'",
    )
    .fetch_one(&pool)
    .await
    .context("count restored tables")?;
    if tables == 0 {
        bail!("restore produced no public tables");
    }
    pool.close().await;
    println!("Restore complete: {tables} tables; canonical roles and membership options verified");
    Ok(())
}

fn run_psql_file(target: &str, file: &Path) -> Result<()> {
    let status = Command::new("psql")
        .arg(target)
        .arg("-v")
        .arg("ON_ERROR_STOP=1")
        .arg("-f")
        .arg(file)
        .stdout(std::process::Stdio::null())
        .status()
        .with_context(|| format!("spawn psql for {}", file.display()))?;
    if !status.success() {
        bail!("psql failed applying {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_path_is_derived_from_the_dump_name() {
        assert_eq!(
            roles_path_for(Path::new("backups/hsm_company_os_1.sql")),
            PathBuf::from("backups/hsm_company_os_1.roles.sql")
        );
        // A name without the suffix still gets a distinct roles artifact rather
        // than colliding with the dump itself.
        assert_eq!(
            roles_path_for(Path::new("dump")),
            PathBuf::from("dump.roles.sql")
        );
    }

    #[test]
    fn existing_files_and_symlinks_are_refused() {
        let dir = std::env::temp_dir().join(format!("hsm-db-cli-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let absent = dir.join("absent.sql");
        assert!(refuse_existing_or_symlink(&absent).is_ok());

        let present = dir.join("present.sql");
        fs::write(&present, b"x").expect("write");
        assert!(refuse_existing_or_symlink(&present).is_err());

        // A dangling symlink must be refused too: following it would write
        // through to wherever it points.
        let link = dir.join("dangling.sql");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.join("nowhere.sql"), &link).expect("symlink");
        assert!(refuse_existing_or_symlink(&link).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pre_created_dump_file_keeps_owner_only_mode_when_truncated() {
        // Guards the reason `capture` pre-creates the data file: pg_dump
        // truncates rather than recreates, so the mode set here is the mode the
        // published dump keeps. Simulated with a truncating write.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hsm-db-cli-t-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("data.sql");
        write_private(&path, b"").expect("pre-create");
        fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)
            .expect("truncating open")
            .write_all(b"GRANT SELECT ON x TO y;\n")
            .expect("write");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a truncating writer must not widen the mode");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_writes_refuse_to_clobber_and_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hsm-db-cli-w-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("artifact");
        write_private(&path, b"contents").expect("first write");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "artifacts must not be group or world readable");
        assert!(
            write_private(&path, b"again").is_err(),
            "create_new must refuse"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
