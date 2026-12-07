//! The vault: secrets of the logins (username, password, one-time-code key, session),
//! encrypted in their own database file. The key is kept by the operating system
//! (Windows Credential Manager, macOS Keychain); elsewhere, or when that store fails, in a
//! key file readable by the user only. Nothing in here is ever sent to the AI, a view or
//! the web app: Beseem reads a secret only to log in to the site it belongs to.

use anyhow::{anyhow, bail, Context, Result};
use beseem_core::{domain_matches, SiteLogin, SiteLoginSecrets};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretField {
    Username,
    Password,
    Totp,
    Session,
    /// A service's lasting secret, stored under the connector's id: Google's refresh token,
    /// or a mailbox's settings with its app password.
    OAuth,
}

impl SecretField {
    pub const ALL: [SecretField; 4] = [SecretField::Username, SecretField::Password, SecretField::Totp, SecretField::Session];

    fn as_str(self) -> &'static str {
        match self {
            SecretField::Username => "username",
            SecretField::Password => "password",
            SecretField::Totp => "totp",
            SecretField::Session => "session",
            SecretField::OAuth => "oauth",
        }
    }

    pub fn max_len(self) -> usize {
        match self {
            SecretField::Username | SecretField::Password => 1_000,
            SecretField::Totp => 300,
            SecretField::Session => 1_000_000,
            SecretField::OAuth => 16_000,
        }
    }
}

pub struct Vault {
    conn: Mutex<Connection>,
    cipher: XChaCha20Poly1305,
}

const KEY_FILE: &str = "vault.key";
const KEYRING_SERVICE: &str = "Beseem";

impl Vault {
    pub fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir).with_context(|| format!("creating {}", data_dir.display()))?;
        let conn = Connection::open(data_dir.join("vault.sqlite")).context("opening the vault")?;
        Self::init(&conn)?;
        let has_secrets: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM secrets)", [], |r| r.get(0))?;
        let key = load_or_create_key(data_dir, has_secrets)?;
        Ok(Self { conn: Mutex::new(conn), cipher: XChaCha20Poly1305::new(key.as_slice().into()) })
    }

    /// For tests: nothing written to disk or to the system's key store.
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        let key = random_key();
        Ok(Self { conn: Mutex::new(conn), cipher: XChaCha20Poly1305::new(key.as_slice().into()) })
    }

    fn init(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS secrets (
                login_id TEXT NOT NULL,
                field TEXT NOT NULL,
                nonce BLOB NOT NULL,
                data BLOB NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (login_id, field)
            );",
        )?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The ciphertext is bound to its login and field: rows cannot be swapped.
    fn aad(login_id: &str, field: SecretField) -> Vec<u8> {
        format!("beseem-login:{login_id}:{}", field.as_str()).into_bytes()
    }

    pub fn set(&self, login_id: &str, field: SecretField, value: &str) -> Result<()> {
        if value.len() > field.max_len() {
            bail!("too long");
        }
        let mut nonce = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut nonce);
        let aad = Self::aad(login_id, field);
        let data = self
            .cipher
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: value.as_bytes(), aad: &aad })
            .map_err(|_| anyhow!("encryption failed"))?;
        self.lock().execute(
            "INSERT INTO secrets (login_id, field, nonce, data, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(login_id, field) DO UPDATE SET nonce = excluded.nonce, data = excluded.data, updated_at = excluded.updated_at",
            params![login_id, field.as_str(), nonce.to_vec(), data, crate::util::now_iso()],
        )?;
        Ok(())
    }

    pub fn remove(&self, login_id: &str, field: SecretField) -> Result<()> {
        self.lock().execute("DELETE FROM secrets WHERE login_id = ?1 AND field = ?2", params![login_id, field.as_str()])?;
        Ok(())
    }

    pub fn remove_login(&self, login_id: &str) -> Result<()> {
        self.lock().execute("DELETE FROM secrets WHERE login_id = ?1", [login_id])?;
        Ok(())
    }

    /// Which secrets are stored (and still readable) for a login.
    pub fn secrets(&self, login_id: &str) -> SiteLoginSecrets {
        let has = |field| self.read(login_id, field).ok().flatten().is_some();
        SiteLoginSecrets {
            username: has(SecretField::Username),
            password: has(SecretField::Password),
            totp: has(SecretField::Totp),
            session: has(SecretField::Session),
        }
    }

    fn read(&self, login_id: &str, field: SecretField) -> Result<Option<Zeroizing<String>>> {
        let row: Option<(Vec<u8>, Vec<u8>)> = self
            .lock()
            .query_row("SELECT nonce, data FROM secrets WHERE login_id = ?1 AND field = ?2", params![login_id, field.as_str()], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((nonce, data)) = row else { return Ok(None) };
        if nonce.len() != 24 {
            bail!("damaged secret");
        }
        let aad = Self::aad(login_id, field);
        let plain = Zeroizing::new(
            self.cipher
                .decrypt(XNonce::from_slice(&nonce), Payload { msg: &data, aad: &aad })
                .map_err(|_| anyhow!("this secret cannot be read with the vault's key"))?,
        );
        Ok(Some(Zeroizing::new(String::from_utf8(plain.to_vec()).context("damaged secret")?)))
    }

    /// The secret of a built-in connector, for its calls (never for a page or a script).
    pub fn read_service_token(&self, connector_id: &str) -> Result<Option<Zeroizing<String>>> {
        self.read(connector_id, SecretField::OAuth)
    }

    /// A secret, for Beseem's own login steps on a page of `host`. Refused for any other
    /// site than the login's: a script or a page cannot get it elsewhere.
    pub fn reveal(&self, login: &SiteLogin, field: SecretField, host: &str) -> Result<Option<Zeroizing<String>>> {
        if !domain_matches(&login.domain, host) {
            bail!("the login for {} cannot be used on {host}", login.domain);
        }
        self.read(&login.id, field)
    }
}

fn random_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    rand::thread_rng().fill_bytes(key.as_mut());
    key
}

fn decode_key(text: &str) -> Result<Zeroizing<[u8; 32]>> {
    use base64::Engine;
    let bytes = Zeroizing::new(base64::engine::general_purpose::STANDARD.decode(text.trim()).context("damaged vault key")?);
    let mut key = Zeroizing::new([0u8; 32]);
    if bytes.len() != 32 {
        bail!("damaged vault key");
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn encode_key(key: &[u8; 32]) -> Zeroizing<String> {
    use base64::Engine;
    Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(key))
}

/// One key per data folder (several Beseem folders can live on one PC).
fn keyring_user(data_dir: &Path) -> String {
    use sha2::Digest;
    let path = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let digest = sha2::Sha256::digest(path.to_string_lossy().as_bytes());
    let short: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("vault-key-{short}")
}

#[cfg(any(windows, target_os = "macos"))]
fn keyring_get(data_dir: &Path) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_user(data_dir))?;
    match entry.get_password() {
        Ok(text) => Ok(Some(decode_key(&Zeroizing::new(text))?)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn keyring_set(data_dir: &Path, key: &[u8; 32]) -> Result<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, &keyring_user(data_dir))?;
    entry.set_password(&encode_key(key))?;
    // Only trusted once read back.
    match keyring_get(data_dir)? {
        Some(stored) if stored.as_slice() == key.as_slice() => Ok(()),
        _ => bail!("the system's key store did not keep the key"),
    }
}

// Elsewhere the system's store may not survive a reboot: the key file is used instead.
#[cfg(not(any(windows, target_os = "macos")))]
fn keyring_get(_data_dir: &Path) -> Result<Option<Zeroizing<[u8; 32]>>> {
    Ok(None)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn keyring_set(_data_dir: &Path, _key: &[u8; 32]) -> Result<()> {
    bail!("no system key store")
}

fn write_key_file(path: &Path, key: &[u8; 32]) -> Result<()> {
    std::fs::write(path, encode_key(key).as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn load_or_create_key(data_dir: &Path, has_secrets: bool) -> Result<Zeroizing<[u8; 32]>> {
    let file = data_dir.join(KEY_FILE);
    if file.exists() {
        return decode_key(&Zeroizing::new(std::fs::read_to_string(&file)?));
    }
    match keyring_get(data_dir) {
        Ok(Some(key)) => return Ok(key),
        Ok(None) => {}
        // The key may be there: never replace it while secrets depend on it.
        Err(error) if has_secrets => return Err(error.context("the system's key store cannot be read")),
        Err(error) => tracing::warn!(%error, "system key store unavailable"),
    }
    if has_secrets {
        bail!("the vault's key is missing: its secrets cannot be read");
    }
    let key = random_key();
    if let Err(error) = keyring_set(data_dir, &key) {
        tracing::info!(%error, "vault key kept in a key file");
        write_key_file(&file, &key)?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beseem_core::SiteLoginStatus;

    fn login(domain: &str) -> SiteLogin {
        SiteLogin {
            id: "l1".into(),
            label: "Portail".into(),
            domain: domain.into(),
            workspace_ids: vec![],
            status: SiteLoginStatus::Ready,
            reason: String::new(),
            secrets: SiteLoginSecrets::default(),
            requested_by_view: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn secrets_are_encrypted_and_bound_to_their_site() {
        let vault = Vault::in_memory().unwrap();
        vault.set("l1", SecretField::Password, "hunter2").unwrap();
        let raw: Vec<u8> = vault.lock().query_row("SELECT data FROM secrets", [], |r| r.get(0)).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"hunter2"), "stored encrypted");
        assert!(vault.secrets("l1").password && !vault.secrets("l1").username);
        let site = login("exemple.fr");
        assert_eq!(vault.reveal(&site, SecretField::Password, "login.exemple.fr").unwrap().as_deref().map(|s| s.as_str()), Some("hunter2"));
        assert!(vault.reveal(&site, SecretField::Password, "exemple.fr.evil.com").is_err());
        vault.remove_login("l1").unwrap();
        assert!(!vault.secrets("l1").password);
    }

    #[test]
    fn rows_cannot_be_moved_to_another_login() {
        let vault = Vault::in_memory().unwrap();
        vault.set("l1", SecretField::Password, "secret").unwrap();
        vault.lock().execute("UPDATE secrets SET login_id = 'l2'", []).unwrap();
        assert!(vault.read("l2", SecretField::Password).is_err());
        assert!(!vault.secrets("l2").password);
    }

    #[test]
    fn the_key_file_is_reused_and_never_replaced_while_secrets_need_it() {
        let dir = tempfile::tempdir().unwrap();
        // A key file wins over the system store (it means the store failed before).
        let key = random_key();
        write_key_file(&dir.path().join(KEY_FILE), &key).unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.set("l1", SecretField::Password, "secret").unwrap();
        drop(vault);
        let vault = Vault::open(dir.path()).unwrap();
        assert!(vault.secrets("l1").password);
        drop(vault);
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        // No key for existing secrets: refuse, rather than lock them away for good.
        if keyring_get(dir.path()).ok().flatten().is_none() {
            assert!(Vault::open(dir.path()).is_err());
        }
    }
}
