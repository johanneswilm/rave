//! Password-derived archive encryption keys — the Phase 1 foundation from
//! [docs/archive-encryption.md](../../docs/archive-encryption.md). Nothing is
//! encrypted with these keys yet: this module only derives, wraps, unwraps
//! and locks them, and keeps them in memory while a user is unlocked. The
//! later phases (sealing stored credentials, the mail store and Rave's own
//! data under subkeys of the unlocked key) build on this.
//!
//! Key hierarchy:
//!
//! ```text
//! password ──Argon2id(salt, params)──▶ KEK (32 bytes, only in memory)
//! random 256-bit data key ──wrapped by KEK (AES-256-GCM, AAD binds the
//!                               user and the purpose)──▶ vault.json
//! data key ──HKDF-SHA256(purpose)──▶ subkeys ("db", "index", "files",
//!                                     "secrets", ...) for the later phases
//! ```
//!
//! A random recovery key (given to the user once, at creation) wraps the same
//! data key, so a forgotten password need not lose the archive. The data key
//! is generated at vault creation and never leaves the process unwrapped.
//! Password changes re-wrap in place: both passwords are at hand then, and
//! the data key itself never changes.
//!
//! The [`Registry`] holds unlocked keys keyed by user hash. Callers unlock at
//! login (after the IMAP password check succeeds) and lock when the last
//! session of the user ends (or at shutdown, [`Registry::lock_all`]). While a
//! user is locked, nothing may read their data — which is exactly the point.
//!
//! Nothing outside this module's tests references it yet: the login,
//! provisioning and password-change wiring is the next phase. Until then,
//! dead-code is expected here.

// Wired into the login and provisioning flow in the next phase; everything
// below is exercised by this module's tests.
#![allow(dead_code)]


use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use base64::Engine;
use dashmap::DashMap;
use rand::RngCore;
use serde::{Deserialize, Serialize};

/// The vault file in the user's data directory.
const VAULT_FILE: &str = "vault.json";
/// Format version of the vault file.
const FORMAT_VERSION: u8 = 1;
/// The wrapped data key: version byte, then nonce, then ciphertext, like
/// `secret_box`'s sealed values.
const WRAP_VERSION: u8 = 1;
/// Argon2id parameters: tuned for the small servers Rave runs on (a wrap or
/// unwrap is one hash, only at sign-in). The values are stored in the vault
/// file, so raising them later only affects new vaults.
const KDF_M_COST_KIB: u32 = 32_768;
const KDF_T_COST: u32 = 3;
const KDF_P_COST: u32 = 1;
/// Length of the derived KEK and of the data key.
const KEY_BYTES: usize = 32;
/// Length of the KDF salt.
const SALT_BYTES: usize = 16;
/// Purpose labels for the later phases' HKDF subkeys. Kept here so the
/// labels have one home.
pub const PURPOSES: [&str; 4] = ["db", "index", "files", "secrets"];

/// Why a vault operation failed.
#[derive(Debug)]
pub enum VaultError {
    /// No vault exists for this user yet.
    NotFound(PathBuf),
    /// The vault file exists but cannot be read or parsed.
    Corrupt(String),
    /// The password (or recovery key) did not open the vault.
    WrongSecret,
    /// The file changed under us or the ciphertext failed its tag.
    Tampered,
    Io(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VaultError::NotFound(path) => write!(f, "no vault at {}", path.display()),
            VaultError::Corrupt(why) => write!(f, "vault file is corrupt: {why}"),
            VaultError::WrongSecret => write!(f, "wrong password or recovery key"),
            VaultError::Tampered => write!(f, "vault file failed its integrity check"),
            VaultError::Io(why) => write!(f, "vault file I/O: {why}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// Argon2id parameters, stored in the vault file so old vaults keep opening
/// if the defaults move.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_cost_kib: u32,
    /// Passes.
    pub t_cost: u32,
    /// Lanes.
    pub p_cost: u32,
}

impl KdfParams {
    fn current() -> Self {
        KdfParams { m_cost_kib: KDF_M_COST_KIB, t_cost: KDF_T_COST, p_cost: KDF_P_COST }
    }

    fn argon2(&self) -> Argon2<'static> {
        Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(KEY_BYTES))
                .expect("vault KDF params are valid"),
        )
    }
}

/// The on-disk vault: the KDF parameters and salt for the password KEK, the
/// data key wrapped by that KEK, and the data key wrapped by the recovery
/// key. No secret usable without a password or the recovery key is stored.
#[derive(Debug, Serialize, Deserialize)]
struct VaultFile {
    version: u8,
    kdf: KdfParams,
    /// Base64 (standard, no padding) KDF salt.
    salt: String,
    /// The wrapped data key: `WRAP_VERSION || nonce(12) || ciphertext`.
    wrapped: String,
    /// The data key wrapped by the recovery key (no KDF: the recovery key is
    /// random 32 bytes, used directly).
    recovery: String,
}

/// 32 bytes of key material, wiped when the last reference drops.
#[derive(Debug)]
struct KeyBytes([u8; KEY_BYTES]);

impl Drop for KeyBytes {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            *byte = 0;
        }
    }
}

/// An unlocked user's data key. Clones share the bytes; wiping happens once,
/// when the last clone drops. Never printed: `Debug` shows no key material.
#[derive(Clone)]
pub struct ArchiveKey(Arc<KeyBytes>);

impl std::fmt::Debug for ArchiveKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchiveKey(<redacted>)")
    }
}

impl ArchiveKey {
    fn generate() -> Self {
        let mut bytes = [0u8; KEY_BYTES];
        rand::rng().fill_bytes(&mut bytes);
        ArchiveKey(Arc::new(KeyBytes(bytes)))
    }

    fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        ArchiveKey(Arc::new(KeyBytes(bytes)))
    }

    fn expose(&self) -> &[u8; KEY_BYTES] {
        &self.0 .0
    }

    /// Derives the subkey `purpose` ("db", "index", "files", "secrets") for
    /// the later phases. Each purpose gets an independent key.
    pub fn derive_subkey(&self, purpose: &str) -> [u8; KEY_BYTES] {
        use hkdf::Hkdf;
        let mut out = [0u8; KEY_BYTES];
        // sha2 0.10 (as in `secret_box`): hkdf 0.12 is built against that
        // digest's traits, and the tree pins both sha2 versions.
        Hkdf::<sha2_10::Sha256>::new(Some(b"rave archive key v1"), self.expose())
            .expand(purpose.as_bytes(), &mut out)
            .expect("32 bytes is a valid HKDF length");
        out
    }

    /// Seals `plain` for `purpose` with this key (AES-256-GCM; the associated
    /// data names the user, the purpose and the item, so a ciphertext copied
    /// elsewhere does not open).
    pub fn seal(&self, purpose: &str, aad: &str, plain: &[u8]) -> Vec<u8> {
        let subkey = self.derive_subkey(purpose);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&subkey));
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let ct = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: aad.as_bytes() })
            .expect("AES-GCM encryption cannot fail");
        let mut out = Vec::with_capacity(1 + 12 + ct.len());
        out.push(WRAP_VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    /// Opens a value sealed with [`ArchiveKey::seal`]. `None` when the tag
    /// fails (wrong key, tampered, or sealed for another user or item).
    pub fn open(&self, purpose: &str, aad: &str, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 13 || data[0] != WRAP_VERSION {
            return None;
        }
        let subkey = self.derive_subkey(purpose);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&subkey));
        let (nonce, ct) = data[1..].split_at(12);
        cipher
            .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: aad.as_bytes() })
            .ok()
    }
}

fn aad_for(user_hash: &str, purpose: &str) -> String {
    format!("rave-vault|{user_hash}|{purpose}")
}

fn wrap(key: &Aes256Gcm, aad: &str, plain: &[u8]) -> String {
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    let ct = key
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: aad.as_bytes() })
        .expect("AES-GCM encryption cannot fail");
    let mut out = Vec::with_capacity(1 + 12 + ct.len());
    out.push(WRAP_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    B64.encode(out)
}

fn unwrap(key: &Aes256Gcm, aad: &str, wrapped: &str) -> Result<Vec<u8>, VaultError> {
    let data = B64.decode(wrapped).map_err(|_| VaultError::Corrupt("wrapped key is not base64".into()))?;
    if data.len() < 13 || data[0] != WRAP_VERSION {
        return Err(VaultError::Corrupt("wrapped key has an unknown format".into()));
    }
    let (nonce, ct) = data[1..].split_at(12);
    key.decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: aad.as_bytes() })
        .map_err(|_| VaultError::WrongSecret)
}

fn kek_from_password(password: &str, params: &KdfParams, salt: &[u8]) -> Aes256Gcm {
    let mut kek = [0u8; KEY_BYTES];
    params
        .argon2()
        .hash_password_into(password.as_bytes(), salt, &mut kek)
        .expect("Argon2id hashing into a 32-byte key cannot fail");
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&kek))
}

fn kek_from_recovery(recovery_key: &str) -> Result<Aes256Gcm, VaultError> {
    let bytes = decode_recovery_key(recovery_key)?;
    Ok(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&bytes)))
}

/// Generates a recovery key: 32 random bytes, hex-encoded. Give it to the
/// user once, at vault creation; it is never stored in the clear.
pub fn generate_recovery_key() -> String {
    let mut bytes = [0u8; KEY_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_recovery_key(recovery_key: &str) -> Result<[u8; KEY_BYTES], VaultError> {
    let trimmed = recovery_key.trim();
    if trimmed.len() != KEY_BYTES * 2 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(VaultError::Corrupt("recovery key must be 64 hex characters".into()));
    }
    let mut out = [0u8; KEY_BYTES];
    for (i, chunk) in trimmed.as_bytes().chunks(2).enumerate() {
        let hi = (chunk[0] as char).to_digit(16).ok_or(VaultError::Corrupt("bad hex".into()))? as u8;
        let lo = (chunk[1] as char).to_digit(16).ok_or(VaultError::Corrupt("bad hex".into()))? as u8;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

/// The path of the user's vault file.
pub fn vault_path(data_dir: &Path, user_hash: &str) -> PathBuf {
    data_dir.join(user_hash).join(VAULT_FILE)
}

/// Whether a vault exists for this user.
pub fn is_present(data_dir: &Path, user_hash: &str) -> bool {
    vault_path(data_dir, user_hash).is_file()
}

/// Removes the vault file (user deletion). The encrypted data is deleted
/// with the user's directory; no key is needed to delete ciphertext.
pub fn remove(data_dir: &Path, user_hash: &str) -> std::io::Result<()> {
    let path = vault_path(data_dir, user_hash);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn read_vault_file(path: &Path) -> Result<VaultFile, VaultError> {
    let raw = std::fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound(path.to_path_buf()),
        _ => VaultError::Io(e.to_string()),
    })?;
    serde_json::from_slice(&raw).map_err(|e| VaultError::Corrupt(e.to_string()))
}

fn write_vault_file(path: &Path, file: &VaultFile) -> Result<(), VaultError> {
    let json = serde_json::to_vec_pretty(file).map_err(|e| VaultError::Io(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| VaultError::Io(e.to_string()))?;
    }
    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|e| VaultError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| VaultError::Io(e.to_string()))?;
    }
    file.write_all(&json).map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(())
}

/// Creates the vault for `user_hash`: generates the data key, wraps it with
/// a KEK from `password` and with `recovery_key`, and writes `vault.json`.
/// Returns the unlocked data key (ready to register) and the recovery key as
/// the user should keep it.
pub fn create(
    data_dir: &Path,
    user_hash: &str,
    password: &str,
    recovery_key: &str,
) -> Result<ArchiveKey, VaultError> {
    let path = vault_path(data_dir, user_hash);
    if path.is_file() {
        return Err(VaultError::Corrupt(format!("a vault already exists at {}", path.display())));
    }
    // Also validates the recovery key's format before anything is written.
    decode_recovery_key(recovery_key)?;
    let kdf = KdfParams::current();
    let mut salt = [0u8; SALT_BYTES];
    rand::rng().fill_bytes(&mut salt);
    let kek = kek_from_password(password, &kdf, &salt);
    let data_key = ArchiveKey::generate();
    let vault = VaultFile {
        version: FORMAT_VERSION,
        kdf,
        salt: B64.encode(salt),
        wrapped: wrap(&kek, &aad_for(user_hash, "data-key"), data_key.expose()),
        recovery: wrap(&kek_from_recovery(recovery_key)?, &aad_for(user_hash, "recovery"), data_key.expose()),
    };
    write_vault_file(&path, &vault)?;
    Ok(data_key)
}

/// Unlocks the vault with the login password: verifies the password by
/// unwrapping the data key (a wrong password fails its GCM tag) and returns
/// the data key.
pub fn unlock(data_dir: &Path, user_hash: &str, password: &str) -> Result<ArchiveKey, VaultError> {
    let vault = read_vault_file(&vault_path(data_dir, user_hash))?;
    let salt = B64.decode(vault.salt.as_bytes()).map_err(|_| VaultError::Corrupt("bad salt".into()))?;
    let kek = kek_from_password(password, &vault.kdf, &salt);
    let plain = unwrap(&kek, &aad_for(user_hash, "data-key"), &vault.wrapped)?;
    let mut bytes = [0u8; KEY_BYTES];
    bytes.copy_from_slice(&plain);
    Ok(ArchiveKey::from_bytes(bytes))
}

/// Unlocks the vault with the recovery key.
pub fn unlock_with_recovery(
    data_dir: &Path,
    user_hash: &str,
    recovery_key: &str,
) -> Result<ArchiveKey, VaultError> {
    let vault = read_vault_file(&vault_path(data_dir, user_hash))?;
    let kek = kek_from_recovery(recovery_key)?;
    let plain = unwrap(&kek, &aad_for(user_hash, "recovery"), &vault.recovery)?;
    let mut bytes = [0u8; KEY_BYTES];
    bytes.copy_from_slice(&plain);
    Ok(ArchiveKey::from_bytes(bytes))
}

/// Re-wraps the data key under a new password (Rave has both passwords
/// during a change). The recovery wrapper is untouched, and the data key
/// itself never changes, so nothing needs re-encrypting.
pub fn change_password(
    data_dir: &Path,
    user_hash: &str,
    old_password: &str,
    new_password: &str,
) -> Result<(), VaultError> {
    let path = vault_path(data_dir, user_hash);
    let mut vault = read_vault_file(&path)?;
    let salt = B64.decode(vault.salt.as_bytes()).map_err(|_| VaultError::Corrupt("bad salt".into()))?;
    let old_kek = kek_from_password(old_password, &vault.kdf, &salt);
    let plain = unwrap(&old_kek, &aad_for(user_hash, "data-key"), &vault.wrapped)?;
    let mut new_salt = [0u8; SALT_BYTES];
    rand::rng().fill_bytes(&mut new_salt);
    let kdf = KdfParams::current();
    let new_kek = kek_from_password(new_password, &kdf, &new_salt);
    vault.kdf = kdf;
    vault.salt = B64.encode(new_salt);
    vault.wrapped = wrap(&new_kek, &aad_for(user_hash, "data-key"), &plain);
    write_vault_file(&path, &vault)
}

/// Keys of unlocked users, keyed by user hash.
#[derive(Clone, Default)]
pub struct Registry {
    keys: Arc<DashMap<String, Arc<ArchiveKey>>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an unlocked key for `user_hash`.
    pub fn unlock_user(&self, user_hash: &str, key: ArchiveKey) {
        self.keys.insert(user_hash.to_string(), Arc::new(key));
    }

    /// The user's key while they are unlocked.
    pub fn key_for(&self, user_hash: &str) -> Option<Arc<ArchiveKey>> {
        self.keys.get(user_hash).map(|k| Arc::clone(k.value()))
    }

    /// Whether the user is unlocked.
    pub fn is_unlocked(&self, user_hash: &str) -> bool {
        self.keys.contains_key(user_hash)
    }

    /// Locks one user; true when they were unlocked.
    pub fn lock_user(&self, user_hash: &str) -> bool {
        self.keys.remove(user_hash).is_some()
    }

    /// Locks everyone (server shutdown); returns how many were unlocked.
    pub fn lock_all(&self) -> usize {
        let mut dropped = 0;
        self.keys.retain(|_, _| {
            dropped += 1;
            false
        });
        dropped
    }

    /// How many users are unlocked.
    pub fn unlocked_count(&self) -> usize {
        self.keys.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn create_unlock_roundtrip() {
        let dir = dir();
        let recovery = generate_recovery_key();
        let key = create(dir.path(), "hash1", "correct horse battery", &recovery).unwrap();
        assert!(is_present(dir.path(), "hash1"));
        let unlocked = unlock(dir.path(), "hash1", "correct horse battery").unwrap();
        assert_eq!(key.expose(), unlocked.expose(), "the same data key comes back");
        let via_recovery = unlock_with_recovery(dir.path(), "hash1", &recovery).unwrap();
        assert_eq!(key.expose(), via_recovery.expose());
        assert!(!is_present(dir.path(), "hash2"));
    }

    #[test]
    fn wrong_password_is_refused() {
        let dir = dir();
        create(dir.path(), "hash1", "right", &generate_recovery_key()).unwrap();
        let err = unlock(dir.path(), "hash1", "wrong").unwrap_err();
        assert!(matches!(err, VaultError::WrongSecret), "got {err:?}");
    }

    #[test]
    fn wrong_recovery_key_is_refused() {
        let dir = dir();
        create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        let err = unlock_with_recovery(dir.path(), "hash1", &generate_recovery_key()).unwrap_err();
        assert!(matches!(err, VaultError::WrongSecret), "got {err:?}");
    }

    #[test]
    fn tampered_vault_is_corrupt() {
        let dir = dir();
        create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        let path = vault_path(dir.path(), "hash1");
        let mut raw = std::fs::read(&path).unwrap();
        // Flip a byte inside the wrapped key.
        let pos = raw.len() - 5;
        raw[pos] ^= 0xff;
        std::fs::write(&path, raw).unwrap();
        let err = unlock(dir.path(), "hash1", "pw").unwrap_err();
        assert!(matches!(err, VaultError::WrongSecret | VaultError::Corrupt(_)), "got {err:?}");
    }

    #[test]
    fn vaults_are_per_user() {
        let dir = dir();
        create(dir.path(), "hash1", "pw1", &generate_recovery_key()).unwrap();
        create(dir.path(), "hash2", "pw2", &generate_recovery_key()).unwrap();
        assert!(unlock(dir.path(), "hash1", "pw2").is_err());
        assert!(unlock(dir.path(), "hash2", "pw1").is_err());
        assert!(unlock(dir.path(), "hash1", "pw1").is_ok());
    }

    #[test]
    fn change_password_swaps_the_wrapper() {
        let dir = dir();
        let recovery = generate_recovery_key();
        create(dir.path(), "hash1", "old", &recovery).unwrap();
        change_password(dir.path(), "hash1", "old", "new").unwrap();
        assert!(unlock(dir.path(), "hash1", "old").is_err(), "the old password stops working");
        let key = unlock(dir.path(), "hash1", "new").unwrap();
        let via_recovery = unlock_with_recovery(dir.path(), "hash1", &recovery).unwrap();
        assert_eq!(key.expose(), via_recovery.expose(), "the data key itself never changes");
    }

    #[test]
    fn change_password_requires_the_old_one() {
        let dir = dir();
        create(dir.path(), "hash1", "old", &generate_recovery_key()).unwrap();
        let err = change_password(dir.path(), "hash1", "not-the-old", "new").unwrap_err();
        assert!(matches!(err, VaultError::WrongSecret), "got {err:?}");
    }

    #[test]
    fn creating_twice_is_refused() {
        let dir = dir();
        create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        assert!(create(dir.path(), "hash1", "other", &generate_recovery_key()).is_err());
    }

    #[test]
    fn subkeys_differ_by_purpose_and_are_stable() {
        let dir = dir();
        let key = create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        let db_a = key.derive_subkey("db");
        let files = key.derive_subkey("files");
        assert_ne!(db_a, files, "purposes get independent keys");
        let again = unlock(dir.path(), "hash1", "pw").unwrap();
        assert_eq!(key.derive_subkey("db"), again.derive_subkey("db"), "subkeys are stable");
        assert_eq!(key.derive_subkey("db"), key.derive_subkey("db"));
        for purpose in PURPOSES {
            assert_ne!(key.derive_subkey(purpose), key.derive_subkey("other"));
        }
    }

    #[test]
    fn seal_open_roundtrip_and_binding() {
        let dir = dir();
        let key = create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        let sealed = key.seal("secrets", "hash1|account|7", b"app-password");
        assert!(!sealed.windows(12).any(|w| w == b"app-password"));
        assert_eq!(key.open("secrets", "hash1|account|7", &sealed).unwrap(), b"app-password");
        assert!(key.open("secrets", "hash1|account|8", &sealed).is_none(), "another row");
        assert!(key.open("files", "hash1|account|7", &sealed).is_none(), "another purpose");
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(key.open("secrets", "hash1|account|7", &tampered).is_none());
    }

    #[test]
    fn registry_locks_and_unlocks() {
        let registry = Registry::new();
        let dir = dir();
        let key = create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        assert!(!registry.is_unlocked("hash1"));
        assert!(registry.key_for("hash1").is_none());
        registry.unlock_user("hash1", key);
        assert!(registry.is_unlocked("hash1"));
        let held = registry.key_for("hash1").unwrap();
        assert_eq!(held.derive_subkey("db"), held.derive_subkey("db"));
        assert_eq!(registry.unlocked_count(), 1);
        assert!(registry.lock_user("hash1"));
        assert!(!registry.is_unlocked("hash1"));
        assert!(!registry.lock_user("hash1"), "locking twice says so");
        registry.unlock_user("hash1", unlock(dir.path(), "hash1", "pw").unwrap());
        registry.unlock_user("hash2", create(dir.path(), "hash2", "pw", &generate_recovery_key()).unwrap());
        assert_eq!(registry.lock_all(), 2);
        assert_eq!(registry.unlocked_count(), 0);
    }

    #[test]
    fn remove_deletes_the_file() {
        let dir = dir();
        create(dir.path(), "hash1", "pw", &generate_recovery_key()).unwrap();
        assert!(is_present(dir.path(), "hash1"));
        remove(dir.path(), "hash1").unwrap();
        assert!(!is_present(dir.path(), "hash1"));
        assert!(remove(dir.path(), "hash1").is_ok(), "removing twice is fine");
    }

    #[test]
    fn recovery_key_format_is_checked() {
        let dir = dir();
        assert!(create(dir.path(), "hash1", "pw", "not-hex").is_err());
        assert!(create(dir.path(), "hash1", "pw", "aabb").is_err(), "too short");
        let recovery = generate_recovery_key();
        assert_eq!(recovery.len(), KEY_BYTES * 2);
        create(dir.path(), "hash1", "pw", &recovery).unwrap();
        // The recovery key itself is never stored: only its wrapper of the
        // data key is in the file.
        let raw = std::fs::read(vault_path(dir.path(), "hash1")).unwrap();
        let recovery_bytes = decode_recovery_key(&recovery).unwrap();
        assert!(
            !raw.windows(KEY_BYTES).any(|w| w == recovery_bytes),
            "the raw recovery key must not appear in the vault file"
        );
    }
}
