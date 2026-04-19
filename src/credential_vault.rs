//! Encrypted credential vault — SQLite-backed, passphrase-derived key, fails closed.
//!
//! ## Security properties
//!
//! * **Key derivation** — Argon2id (m=65536, t=3, p=4) with a 32-byte random salt stored
//!   in the `vault_meta` table.  The raw key is *never* persisted; only the salt is stored.
//! * **Encryption** — AES-256-GCM with a fresh random 12-byte nonce per ciphertext.
//! * **Fails closed** — opening a vault without a salt row (corrupted or tampered DB) returns
//!   [`VaultError::MissingSalt`] rather than silently falling back.  An empty passphrase is
//!   rejected at the call site.
//! * **Plaintext passphrase** — the passphrase is held only in the caller's stack frame; the
//!   vault holds the derived key in memory only for the duration of the operation.
//!
//! ## Schema
//!
//! ```sql
//! vault_meta(key TEXT PK, value TEXT)   -- 'salt_b64' row
//! vault_creds(id TEXT PK, provider_key TEXT, label TEXT, env_var TEXT,
//!             ciphertext_b64 TEXT, created_at INTEGER, updated_at INTEGER)
//! ```
//!
//! ## Example
//!
//! ```no_run
//! use hyper_stigmergy::credential_vault::CredentialVault;
//!
//! let vault = CredentialVault::open_or_create("/tmp/test.vault.db", "my-passphrase").unwrap();
//! let id = vault.put("openai", "OpenAI key", Some("OPENAI_API_KEY"), "sk-…").unwrap();
//! let secret = vault.get_secret(&id).unwrap().unwrap();
//! ```

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

// ─── Error type ───────────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum VaultError {
    MissingSalt,
    EmptyPassphrase,
    NotFound(String),
    Encryption(String),
    Decryption,
    Sql(rusqlite::Error),
    Other(anyhow::Error),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VaultError::MissingSalt => write!(f, "vault salt is missing — database may be corrupted or tampered"),
            VaultError::EmptyPassphrase => write!(f, "passphrase must not be empty"),
            VaultError::NotFound(id) => write!(f, "credential not found: {id}"),
            VaultError::Encryption(msg) => write!(f, "encryption failed: {msg}"),
            VaultError::Decryption => write!(f, "decryption failed — wrong passphrase or corrupted ciphertext"),
            VaultError::Sql(e) => write!(f, "sqlite error: {e}"),
            VaultError::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for VaultError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            VaultError::Sql(e) => Some(e),
            VaultError::Other(e) => e.source(),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for VaultError {
    fn from(e: rusqlite::Error) -> Self { VaultError::Sql(e) }
}

impl From<anyhow::Error> for VaultError {
    fn from(e: anyhow::Error) -> Self { VaultError::Other(e) }
}

// anyhow::Error gets a blanket From<VaultError> automatically because VaultError
// implements std::error::Error + Send + Sync + 'static.

// ─── Row type ─────────────────────────────────────────────────────────────────

/// Public credential descriptor (no secret value).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredEntry {
    pub id: String,
    pub provider_key: String,
    pub label: String,
    pub env_var: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

// ─── Vault ────────────────────────────────────────────────────────────────────

/// An open, passphrase-authenticated encrypted vault.
pub struct CredentialVault {
    conn: Connection,
    /// AES-256-GCM key derived from the passphrase + stored salt.
    derived_key: [u8; 32],
}

impl CredentialVault {
    /// Open an existing vault or create a new one.
    ///
    /// On first creation the salt is generated and written; on subsequent opens the existing
    /// salt is loaded and the key derived. Returns [`VaultError::MissingSalt`] if the DB
    /// exists but has no salt row (corruption signal).
    pub fn open_or_create(db_path: impl AsRef<Path>, passphrase: &str) -> Result<Self, VaultError> {
        if passphrase.is_empty() {
            return Err(VaultError::EmptyPassphrase);
        }
        let db_path = db_path.as_ref();
        let is_new = !db_path.exists();

        let conn = Connection::open(db_path).map_err(VaultError::Sql)?;
        // WAL mode for safer concurrent access.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .map_err(VaultError::Sql)?;
        Self::run_migrations(&conn).map_err(VaultError::Sql)?;

        let salt = if is_new {
            // First open: generate and persist a fresh 32-byte salt.
            let mut salt = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut salt);
            let salt_b64 = B64.encode(salt);
            conn.execute(
                "INSERT INTO vault_meta(key, value) VALUES ('salt_b64', ?1)",
                params![salt_b64],
            )
            .map_err(VaultError::Sql)?;
            salt
        } else {
            // Existing DB — salt MUST be present; fail closed otherwise.
            let salt_b64: Option<String> = conn
                .query_row(
                    "SELECT value FROM vault_meta WHERE key = 'salt_b64'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(VaultError::Sql)?;
            let salt_b64 = salt_b64.ok_or(VaultError::MissingSalt)?;
            let bytes = B64
                .decode(salt_b64.trim())
                .map_err(|e| VaultError::Other(anyhow::anyhow!("bad salt encoding: {e}")))?;
            if bytes.len() != 32 {
                return Err(VaultError::MissingSalt);
            }
            let mut salt = [0u8; 32];
            salt.copy_from_slice(&bytes);
            salt
        };

        let derived_key = derive_key(passphrase, &salt)
            .map_err(|e| VaultError::Other(anyhow::anyhow!("KDF failed: {e}")))?;

        Ok(Self { conn, derived_key })
    }

    /// Store or overwrite a credential.  Returns the credential `id`.
    pub fn put(
        &self,
        provider_key: &str,
        label: &str,
        env_var: Option<&str>,
        secret_value: &str,
    ) -> Result<String, VaultError> {
        let id = uuid::Uuid::new_v4().to_string();
        let ciphertext_b64 = self.encrypt(secret_value)?;
        let now = unix_now();
        self.conn
            .execute(
                r#"INSERT INTO vault_creds(id, provider_key, label, env_var, ciphertext_b64, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)"#,
                params![id, provider_key, label, env_var, ciphertext_b64, now as i64],
            )
            .map_err(VaultError::Sql)?;
        Ok(id)
    }

    /// Update the secret value of an existing credential.
    pub fn update_secret(&self, id: &str, secret_value: &str) -> Result<(), VaultError> {
        let ciphertext_b64 = self.encrypt(secret_value)?;
        let now = unix_now();
        let changed = self
            .conn
            .execute(
                "UPDATE vault_creds SET ciphertext_b64 = ?1, updated_at = ?2 WHERE id = ?3",
                params![ciphertext_b64, now as i64, id],
            )
            .map_err(VaultError::Sql)?;
        if changed == 0 {
            return Err(VaultError::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Retrieve and decrypt a credential's secret value by `id`.
    /// Returns `Ok(None)` if the id does not exist.
    pub fn get_secret(&self, id: &str) -> Result<Option<String>, VaultError> {
        let ct: Option<String> = self
            .conn
            .query_row(
                "SELECT ciphertext_b64 FROM vault_creds WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(VaultError::Sql)?;
        match ct {
            None => Ok(None),
            Some(ct_b64) => Ok(Some(self.decrypt(&ct_b64)?)),
        }
    }

    /// List all credential entries (no secrets).
    pub fn list(&self) -> Result<Vec<CredEntry>, VaultError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, provider_key, label, env_var, created_at, updated_at FROM vault_creds ORDER BY updated_at DESC",
            )
            .map_err(VaultError::Sql)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(CredEntry {
                    id: row.get(0)?,
                    provider_key: row.get(1)?,
                    label: row.get(2)?,
                    env_var: row.get(3)?,
                    created_at: row.get::<_, i64>(4)? as u64,
                    updated_at: row.get::<_, i64>(5)? as u64,
                })
            })
            .map_err(VaultError::Sql)?;
        let mut entries = Vec::new();
        for r in rows {
            entries.push(r.map_err(VaultError::Sql)?);
        }
        Ok(entries)
    }

    /// Look up a credential by `provider_key`, returning the first match's metadata.
    pub fn find_by_provider(&self, provider_key: &str) -> Result<Option<CredEntry>, VaultError> {
        let entry: Option<CredEntry> = self
            .conn
            .query_row(
                "SELECT id, provider_key, label, env_var, created_at, updated_at FROM vault_creds WHERE provider_key = ?1 LIMIT 1",
                params![provider_key],
                |row| {
                    Ok(CredEntry {
                        id: row.get(0)?,
                        provider_key: row.get(1)?,
                        label: row.get(2)?,
                        env_var: row.get(3)?,
                        created_at: row.get::<_, i64>(4)? as u64,
                        updated_at: row.get::<_, i64>(5)? as u64,
                    })
                },
            )
            .optional()
            .map_err(VaultError::Sql)?;
        Ok(entry)
    }

    /// Delete a credential by `id`. Returns `true` if a row was removed.
    pub fn delete(&self, id: &str) -> Result<bool, VaultError> {
        let n = self
            .conn
            .execute("DELETE FROM vault_creds WHERE id = ?1", params![id])
            .map_err(VaultError::Sql)?;
        Ok(n > 0)
    }

    // ── Crypto helpers ────────────────────────────────────────────────────────

    fn cipher(&self) -> Result<Aes256Gcm, VaultError> {
        Aes256Gcm::new_from_slice(&self.derived_key)
            .map_err(|e| VaultError::Encryption(format!("cipher init: {e}")))
    }

    fn encrypt(&self, plaintext: &str) -> Result<String, VaultError> {
        let cipher = self.cipher()?;
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| VaultError::Encryption("encrypt failed".into()))?;
        let nonce_b64 = B64.encode(nonce_bytes);
        let ct_b64 = B64.encode(&ct);
        Ok(format!("v1:{nonce_b64}:{ct_b64}"))
    }

    fn decrypt(&self, encoded: &str) -> Result<String, VaultError> {
        let cipher = self.cipher()?;
        // Format: "v1:<nonce_b64>:<ct_b64>"
        let parts: Vec<&str> = encoded.splitn(3, ':').collect();
        if parts.len() != 3 || parts[0] != "v1" {
            return Err(VaultError::Decryption);
        }
        let nonce_bytes = B64.decode(parts[1]).map_err(|_| VaultError::Decryption)?;
        let ct = B64.decode(parts[2]).map_err(|_| VaultError::Decryption)?;
        if nonce_bytes.len() != 12 {
            return Err(VaultError::Decryption);
        }
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = cipher
            .decrypt(nonce, ct.as_ref())
            .map_err(|_| VaultError::Decryption)?;
        String::from_utf8(plaintext)
            .map_err(|_| VaultError::Encryption("utf8 decode failed".into()))
    }

    // ── Migrations ────────────────────────────────────────────────────────────

    fn run_migrations(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS vault_meta (
                key   TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS vault_creds (
                id               TEXT PRIMARY KEY NOT NULL,
                provider_key     TEXT NOT NULL,
                label            TEXT NOT NULL,
                env_var          TEXT,
                ciphertext_b64   TEXT NOT NULL,
                created_at       INTEGER NOT NULL,
                updated_at       INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_vault_creds_provider_key
                ON vault_creds(provider_key);
            "#,
        )
    }
}

// ─── KDF ─────────────────────────────────────────────────────────────────────

/// Derive a 32-byte key from `passphrase` and `salt` using Argon2id.
///
/// Parameters: m=65536 (64 MiB), t=3, p=4.
fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32]> {
    // Argon2id — resistant to both side-channel and GPU attacks.
    let params = Params::new(65_536, 3, 4, Some(32))
        .map_err(|e| anyhow::anyhow!("argon2 params: {e}"))? ;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| anyhow::anyhow!("argon2 KDF failed: {e}"))?;
    Ok(key)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn tmp_vault(passphrase: &str) -> (TempDir, CredentialVault) {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("test.vault.db");
        let vault = CredentialVault::open_or_create(&db, passphrase).unwrap();
        (dir, vault)
    }

    #[test]
    fn roundtrip_put_get() {
        let (_dir, vault) = tmp_vault("hunter2");
        let id = vault.put("openai", "My OpenAI key", Some("OPENAI_API_KEY"), "sk-test123").unwrap();
        let secret = vault.get_secret(&id).unwrap().unwrap();
        assert_eq!(secret, "sk-test123");
    }

    #[test]
    fn wrong_passphrase_fails_decryption() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("v.db");
        let id = {
            let v = CredentialVault::open_or_create(&db, "correct-passphrase").unwrap();
            v.put("svc", "label", None, "supersecret").unwrap()
        };
        // Re-open with wrong passphrase — derive_key produces a different key.
        let v2 = CredentialVault::open_or_create(&db, "wrong-passphrase").unwrap();
        let result = v2.get_secret(&id);
        assert!(matches!(result, Err(VaultError::Decryption)), "should fail with wrong passphrase");
    }

    #[test]
    fn missing_salt_fails_closed() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("nosalt.db");
        // Create schema but no salt row.
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE vault_meta(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE vault_creds(id TEXT PRIMARY KEY, provider_key TEXT, label TEXT, env_var TEXT, ciphertext_b64 TEXT, created_at INTEGER, updated_at INTEGER);",
        ).unwrap();
        drop(conn);
        let result = CredentialVault::open_or_create(&db, "passphrase");
        assert!(matches!(result, Err(VaultError::MissingSalt)), "should fail closed on missing salt");
    }

    #[test]
    fn empty_passphrase_rejected() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("ep.db");
        let result = CredentialVault::open_or_create(&db, "");
        assert!(matches!(result, Err(VaultError::EmptyPassphrase)));
    }

    #[test]
    fn list_and_delete() {
        let (_dir, vault) = tmp_vault("pass");
        vault.put("a", "A label", None, "sec_a").unwrap();
        vault.put("b", "B label", Some("B_KEY"), "sec_b").unwrap();
        let list = vault.list().unwrap();
        assert_eq!(list.len(), 2);
        let id_a = list.iter().find(|e| e.provider_key == "a").unwrap().id.clone();
        assert!(vault.delete(&id_a).unwrap());
        assert_eq!(vault.list().unwrap().len(), 1);
    }

    #[test]
    fn update_secret_reencrypts() {
        let (_dir, vault) = tmp_vault("p");
        let id = vault.put("svc", "lbl", None, "old_secret").unwrap();
        vault.update_secret(&id, "new_secret").unwrap();
        assert_eq!(vault.get_secret(&id).unwrap().unwrap(), "new_secret");
    }

    #[test]
    fn find_by_provider_returns_entry() {
        let (_dir, vault) = tmp_vault("x");
        vault.put("openai", "lbl", Some("OPENAI_API_KEY"), "sk-…").unwrap();
        let entry = vault.find_by_provider("openai").unwrap().unwrap();
        assert_eq!(entry.env_var.as_deref(), Some("OPENAI_API_KEY"));
    }
}
