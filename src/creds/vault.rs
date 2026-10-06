//! Encrypted credential vault.
//!
//! SQLite-backed storage.  Master key is derived at runtime from a passphrase
//! using Argon2id.  The salt is stored in the DB; if it is missing the vault
//! **fails closed** — no partial-open, no fallback.
//!
//! Encryption: AES-256-GCM with a fresh random 12-byte nonce per write.
//!
//! ## Environment
//! | Var | Default | Notes |
//! |---|---|---|
//! | `HSM_VAULT_PATH` | `~/.hsm/vault/credentials.db` | DB file location |
//! | `HSM_VAULT_PASS` | *(stdin prompt)* | Passphrase — prefer env in CI |

use std::path::{Path, PathBuf};

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::{
    aead::{Aead, KeyInit, OsRng as AesOsRng},
    Aes256Gcm, Key, Nonce,
};
use anyhow::{anyhow, bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Metadata row returned by [`Vault::list`] — secret value is never included.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredMeta {
    pub id: String,
    pub name: String,
    pub tags: Vec<String>,
    pub agent_scope: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// A single entry for bulk import.
#[derive(Debug, Clone)]
pub struct ImportEntry {
    /// Human-readable name (unique key in the vault).
    pub name: String,
    /// Plaintext secret value.
    pub secret: String,
    pub tags: Vec<String>,
    pub agent_scope: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub struct ImportStats {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
}

// ---------------------------------------------------------------------------
// Vault
// ---------------------------------------------------------------------------

pub struct Vault {
    conn: Connection,
    key: [u8; 32],
}

impl Vault {
    // -----------------------------------------------------------------------
    // Construction
    // -----------------------------------------------------------------------

    /// Default DB path: `$HSM_VAULT_PATH` or `~/.hsm/vault/credentials.db`.
    pub fn default_path() -> PathBuf {
        if let Ok(p) = std::env::var("HSM_VAULT_PATH") {
            return PathBuf::from(p);
        }
        dirs_home()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".hsm")
            .join("vault")
            .join("credentials.db")
    }

    /// Open an existing vault.  Fails closed if the salt row is missing.
    pub fn open(path: &Path, passphrase: &str) -> Result<Self> {
        let conn = open_conn(path)?;
        ensure_schema(&conn)?;
        let salt = load_salt(&conn)?;
        let key = derive_key(passphrase.as_bytes(), &salt)?;
        Ok(Self { conn, key })
    }

    /// Create a new vault at `path`.  Fails if one already exists.
    pub fn init(path: &Path, passphrase: &str) -> Result<Self> {
        if path.exists() {
            bail!("vault already exists at {}", path.display());
        }
        if let Some(parent) = path.parent() {
            let parent_existed = parent.exists();
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create vault directory {}", parent.display()))?;
            if !parent_existed {
                set_private_dir_permissions(parent)?;
            }
        }
        let conn = open_conn(path)?;
        ensure_schema(&conn)?;
        set_private_file_permissions(path)?;

        // Generate and persist a fresh salt.
        let mut salt = [0u8; 16];
        AesOsRng.fill_bytes(&mut salt);
        conn.execute(
            "INSERT INTO vault_meta (key, value) VALUES ('salt', ?1)",
            params![B64.encode(salt)],
        )?;
        conn.execute(
            "INSERT INTO vault_meta (key, value) VALUES ('version', '1')",
            params![],
        )?;

        let key = derive_key(passphrase.as_bytes(), &salt)?;
        Ok(Self { conn, key })
    }

    // -----------------------------------------------------------------------
    // CRUD
    // -----------------------------------------------------------------------

    /// Add a new credential.  Returns the generated UUID.
    pub fn add(
        &self,
        name: &str,
        secret: &str,
        tags: &[&str],
        agent_scope: Option<&str>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let (ciphertext, nonce) = self.encrypt(secret)?;
        let now = Utc::now().to_rfc3339();
        let tags_json = serde_json::to_string(tags)?;
        self.conn
            .execute(
                "INSERT INTO credentials
             (id, name, ciphertext, nonce, tags, agent_scope, created_at, updated_at, expires_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    id,
                    name,
                    ciphertext,
                    nonce,
                    tags_json,
                    agent_scope,
                    now,
                    now,
                    expires_at.map(|t| t.to_rfc3339()),
                ],
            )
            .with_context(|| format!("insert credential '{name}'"))?;
        Ok(id)
    }

    /// Decrypt and return the secret for `name`.
    pub fn get(&self, name: &str) -> Result<String> {
        let (ct, nonce): (String, String) = self
            .conn
            .query_row(
                "SELECT ciphertext, nonce FROM credentials WHERE name = ?1",
                params![name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("credential '{name}' not found"))?;
        self.decrypt(&ct, &nonce)
    }

    /// Return metadata for all credentials (no secret values).
    pub fn list(&self) -> Result<Vec<CredMeta>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, tags, agent_scope, created_at, updated_at, expires_at
             FROM credentials ORDER BY name",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut out = Vec::new();
        for (id, name, tags_json, agent_scope, created_at, updated_at, expires_at) in rows {
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            out.push(CredMeta {
                id,
                name,
                tags,
                agent_scope,
                created_at: parse_dt(&created_at)?,
                updated_at: parse_dt(&updated_at)?,
                expires_at: expires_at.as_deref().map(parse_dt).transpose()?,
            });
        }
        Ok(out)
    }

    /// Remove a credential by name.
    pub fn remove(&self, name: &str) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM credentials WHERE name = ?1", params![name])?;
        if n == 0 {
            bail!("credential '{name}' not found");
        }
        Ok(())
    }

    /// Bulk import credentials.
    ///
    /// - `is_backup`: for a name that already exists, regenerates the ID
    ///   (to avoid colliding with the backup source's ID) but leaves the
    ///   existing entry's `created_at` untouched; only a newly inserted
    ///   entry gets `created_at` set to now.
    /// - `redact_source`: not acted on here — this function only stores the
    ///   credentials. The caller is solely responsible for redacting the
    ///   source file after this returns; no record of that intent is kept
    ///   in `ImportStats`.
    pub fn import(
        &self,
        entries: Vec<ImportEntry>,
        is_backup: bool,
        redact_source: bool,
    ) -> Result<ImportStats> {
        let _ = redact_source; // caller acts on this; not tracked here
        let mut stats = ImportStats::default();
        let now = Utc::now().to_rfc3339();

        for entry in entries {
            let (ciphertext, nonce) = self.encrypt(&entry.secret)?;
            let tags_json = serde_json::to_string(&entry.tags)?;
            let expires = entry.expires_at.map(|t| t.to_rfc3339());

            // Check if name already exists.
            let existing: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM credentials WHERE name = ?1",
                    params![entry.name],
                    |r| r.get(0),
                )
                .ok();

            if let Some(existing_id) = existing {
                let id = if is_backup {
                    Uuid::new_v4().to_string()
                } else {
                    existing_id
                };
                self.conn.execute(
                    "UPDATE credentials
                     SET id=?1, ciphertext=?2, nonce=?3, tags=?4, agent_scope=?5,
                         updated_at=?6, expires_at=?7
                     WHERE name=?8",
                    params![
                        id,
                        ciphertext,
                        nonce,
                        tags_json,
                        entry.agent_scope,
                        now,
                        expires,
                        entry.name,
                    ],
                )?;
                stats.updated += 1;
            } else {
                let id = Uuid::new_v4().to_string();
                let created = now.clone();
                self.conn.execute(
                    "INSERT INTO credentials
                     (id, name, ciphertext, nonce, tags, agent_scope, created_at, updated_at, expires_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        id,
                        entry.name,
                        ciphertext,
                        nonce,
                        tags_json,
                        entry.agent_scope,
                        created,
                        now,
                        expires,
                    ],
                )?;
                stats.inserted += 1;
            }
        }
        Ok(stats)
    }

    // -----------------------------------------------------------------------
    // Internal helpers exposed to sibling modules
    // -----------------------------------------------------------------------

    /// Decrypt a (ciphertext, nonce) pair.  Used by the broker.
    pub fn decrypt_raw(&self, ciphertext: &str, nonce: &str) -> Result<String> {
        self.decrypt(ciphertext, nonce)
    }

    /// Fetch raw (ciphertext, nonce) for `name` — used by the broker without
    /// going through a second decrypt round-trip.
    pub fn get_raw(&self, name: &str) -> Result<(String, String)> {
        self.conn
            .query_row(
                "SELECT ciphertext, nonce FROM credentials WHERE name = ?1",
                params![name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .with_context(|| format!("credential '{name}' not found"))
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    // -----------------------------------------------------------------------
    // Crypto helpers
    // -----------------------------------------------------------------------

    fn encrypt(&self, plaintext: &str) -> Result<(String, String)> {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let mut nonce_bytes = [0u8; 12];
        AesOsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow!("encryption failed: {e}"))?;
        Ok((B64.encode(ct), B64.encode(nonce_bytes)))
    }

    fn decrypt(&self, ciphertext: &str, nonce_b64: &str) -> Result<String> {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let ct = B64.decode(ciphertext).context("ciphertext base64 decode")?;
        let nonce_bytes = B64.decode(nonce_b64).context("nonce base64 decode")?;
        if nonce_bytes.len() != 12 {
            bail!("invalid nonce length");
        }
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plain = cipher
            .decrypt(nonce, ct.as_ref())
            .map_err(|_| anyhow!("decryption failed — wrong passphrase or corrupted data"))?;
        String::from_utf8(plain).context("decrypt: non-UTF-8 plaintext")
    }
}

// ---------------------------------------------------------------------------
// Schema & helpers
// ---------------------------------------------------------------------------

fn open_conn(path: &Path) -> Result<Connection> {
    Connection::open(path).with_context(|| format!("open vault DB at {}", path.display()))
}

#[cfg(unix)]
fn set_private_dir_permissions(path: &Path) -> Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).with_context(|| {
        format!(
            "set private vault directory permissions on {}",
            path.display()
        )
    })
}

#[cfg(not(unix))]
fn set_private_dir_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("set private vault DB permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA foreign_keys=ON;

         CREATE TABLE IF NOT EXISTS vault_meta (
             key   TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );

         CREATE TABLE IF NOT EXISTS credentials (
             id          TEXT PRIMARY KEY,
             name        TEXT UNIQUE NOT NULL,
             ciphertext  TEXT NOT NULL,
             nonce       TEXT NOT NULL,
             tags        TEXT NOT NULL DEFAULT '[]',
             agent_scope TEXT,
             created_at  TEXT NOT NULL,
             updated_at  TEXT NOT NULL,
             expires_at  TEXT
         );

         CREATE TABLE IF NOT EXISTS broker_sessions (
             id          TEXT PRIMARY KEY,
             agent_id    TEXT NOT NULL,
             cred_names  TEXT NOT NULL,
             expires_at  TEXT NOT NULL,
             created_at  TEXT NOT NULL,
             revoked     INTEGER NOT NULL DEFAULT 0
         );

         CREATE TABLE IF NOT EXISTS scan_log (
             id           TEXT PRIMARY KEY,
             path         TEXT NOT NULL,
             finding_type TEXT NOT NULL,
             pattern_name TEXT,
             severity     TEXT NOT NULL,
             snippet      TEXT NOT NULL DEFAULT '',
             scanned_at   TEXT NOT NULL,
             resolved     INTEGER NOT NULL DEFAULT 0
         );",
    )
    .context("ensure vault schema")
}

/// Load the Argon2 salt from `vault_meta`.  Missing salt → fail closed.
fn load_salt(conn: &Connection) -> Result<[u8; 16]> {
    let b64: String = conn
        .query_row("SELECT value FROM vault_meta WHERE key = 'salt'", [], |r| {
            r.get(0)
        })
        .map_err(|_| {
            anyhow!(
                "vault salt is missing — the vault is corrupt or was never initialised. \
                 Run `hsm_creds vault init` to create a new vault."
            )
        })?;
    let bytes = B64.decode(&b64).context("decode vault salt")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("vault salt has wrong length — expected 16 bytes"))
}

fn derive_key(passphrase: &[u8], salt: &[u8; 16]) -> Result<[u8; 32]> {
    let params =
        Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow!("argon2 params: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(passphrase, salt, &mut key)
        .map_err(|e| anyhow!("key derivation failed: {e}"))?;
    Ok(key)
}

fn parse_dt(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .with_context(|| format!("parse datetime '{s}'"))
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var("HOME").ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_creates_private_vault_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault").join("credentials.db");

        let _vault = Vault::init(&path, "correct horse battery staple").unwrap();

        #[cfg(unix)]
        {
            let db_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(db_mode, 0o600);
            assert_eq!(dir_mode, 0o700);
        }
    }
}
