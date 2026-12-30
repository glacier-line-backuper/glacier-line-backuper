//! Optional authenticated encryption at rest (`AES-256-GCM` + `PBKDF2-HMAC-SHA256`) for canonical
//! JSONL files, `chat.json`, media attachments, stickers, and avatars.
//!
//! By default a backup directory has no `encryption.json` and stores standard open plaintext JSONL
//! and raw media files. Once the user converts the backup to encrypted mode:
//! - Every canonical file on disk carries the 5-byte `GLBE1` header + 12-byte random nonce +
//!   `AES-256-GCM` ciphertext and 16-byte authentication tag.
//! - The SQLite FTS5 search index runs strictly in memory (`Connection::open_in_memory()`) and any
//!   plaintext `index.db` on disk is removed so zero plaintext chat content touches the disk.
//! - Opening the app starts in `Locked` state until the user unlocks with their password.

use crate::canonical::atomic_write;
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_model::EncryptionStatus;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::pbkdf2::{PBKDF2_HMAC_SHA256, derive};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

pub(crate) const ENCRYPTION_META_FILE: &str = "encryption.json";
const MAGIC: &[u8; 5] = b"GLBE1";
const VERIFIER_PLAINTEXT: &[u8] = b"GLB-VAULT-VERIFIER-V1";
const DEFAULT_PBKDF2_ITERS: u32 = 210_000;
const MAX_PBKDF2_ITERS: u32 = 10_000_000;
const MIN_PASSWORD_CHARS: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct EncryptionMeta {
    pub version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub salt_b64: String,
    pub verifier_b64: String,
    /// Set while files are being converted to (or from) ciphertext. If the app stops half-way,
    /// some files are still plaintext; the next unlock finishes encrypting them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

enum VaultState {
    Plaintext,
    Locked(EncryptionMeta),
    Unlocked {
        meta: EncryptionMeta,
        key: Box<LessSafeKey>,
    },
}

#[derive(Clone)]
pub(crate) struct VaultCipher {
    state: Arc<RwLock<VaultState>>,
}

impl Default for VaultCipher {
    fn default() -> Self {
        Self {
            state: Arc::new(RwLock::new(VaultState::Plaintext)),
        }
    }
}

impl VaultCipher {
    pub(crate) fn open(backup_dir: &Path) -> Result<Self> {
        let meta_path = backup_dir.join(ENCRYPTION_META_FILE);
        if !meta_path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read(&meta_path)
            .with_context(|| format!("無法讀取加密設定檔 {}", meta_path.display()))?;
        let meta: EncryptionMeta =
            serde_json::from_slice(&raw).context("encryption.json 格式無效")?;
        Ok(Self {
            state: Arc::new(RwLock::new(VaultState::Locked(meta))),
        })
    }

    pub(crate) fn status(&self) -> EncryptionStatus {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            VaultState::Plaintext => EncryptionStatus {
                encrypted: false,
                locked: false,
            },
            VaultState::Locked(_) => EncryptionStatus {
                encrypted: true,
                locked: true,
            },
            VaultState::Unlocked { .. } => EncryptionStatus {
                encrypted: true,
                locked: false,
            },
        }
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        self.status().encrypted
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.status().locked
    }

    pub(crate) fn unlock(&self, password: &str) -> Result<()> {
        let meta = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            match &*guard {
                VaultState::Plaintext => return Ok(()),
                VaultState::Unlocked { meta, .. } => meta.clone(),
                VaultState::Locked(meta) => meta.clone(),
            }
        };
        let key = verify_password_against_meta(password, &meta)?;
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = VaultState::Unlocked {
            meta,
            key: Box::new(key),
        };
        Ok(())
    }

    pub(crate) fn verify_password(&self, password: &str) -> Result<()> {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            VaultState::Plaintext => bail!("目前備份資料庫未啟用加密"),
            VaultState::Locked(meta) | VaultState::Unlocked { meta, .. } => {
                let _ = verify_password_against_meta(password, meta)?;
                Ok(())
            }
        }
    }

    pub(crate) fn set_unlocked(&self, meta: EncryptionMeta, key: LessSafeKey) {
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = VaultState::Unlocked {
            meta,
            key: Box::new(key),
        };
    }

    /// Whether a conversion of the files on disk was started and has not finished.
    pub(crate) fn conversion_pending(&self) -> bool {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            VaultState::Plaintext => false,
            VaultState::Locked(meta) | VaultState::Unlocked { meta, .. } => meta.pending,
        }
    }

    /// Record durably in `encryption.json` whether a conversion is in progress.
    pub(crate) fn set_conversion_pending(&self, backup_dir: &Path, pending: bool) -> Result<()> {
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        let meta = match &mut *guard {
            VaultState::Plaintext => bail!("目前備份資料庫未啟用加密"),
            VaultState::Locked(meta) | VaultState::Unlocked { meta, .. } => meta,
        };
        let mut updated = meta.clone();
        updated.pending = pending;
        atomic_write(
            &backup_dir.join(ENCRYPTION_META_FILE),
            serde_json::to_string_pretty(&updated)?.as_bytes(),
        )?;
        *meta = updated;
        Ok(())
    }

    pub(crate) fn set_plaintext(&self) {
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = VaultState::Plaintext;
    }

    pub(crate) fn from_locked_meta(meta: EncryptionMeta) -> Self {
        Self {
            state: Arc::new(RwLock::new(VaultState::Locked(meta))),
        }
    }

    pub(crate) fn clone_state_from(&self, other: &Self) {
        let other_guard = other.state.read().unwrap_or_else(PoisonError::into_inner);
        let next = match &*other_guard {
            VaultState::Plaintext => VaultState::Plaintext,
            VaultState::Locked(m) => VaultState::Locked(m.clone()),
            VaultState::Unlocked { .. } => unreachable!(),
        };
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = next;
    }

    /// How long the content of a file is, encrypted or not.
    pub(crate) fn plain_len(path: &Path) -> u64 {
        use std::io::Read;
        let len = fs::metadata(path).map_or(0, |meta| meta.len());
        let mut head = [0u8; MAGIC.len()];
        let is_encrypted = fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut head))
            .is_ok()
            && head == *MAGIC;
        let added = MAGIC.len() + NONCE_LEN + AES_256_GCM.tag_len();
        if is_encrypted {
            len.saturating_sub(added as u64)
        } else {
            len
        }
    }

    pub(crate) fn read_file(&self, path: &Path) -> Result<Vec<u8>> {
        let raw = fs::read(path).with_context(|| format!("無法讀取 {}", path.display()))?;
        self.decrypt_bytes(&raw)
    }

    pub(crate) fn write_file(&self, path: &Path, plaintext: &[u8]) -> Result<()> {
        let out = self.encrypt_bytes(plaintext)?;
        atomic_write(path, &out)
    }

    pub(crate) fn decrypt_bytes(&self, raw: &[u8]) -> Result<Vec<u8>> {
        if !raw.starts_with(MAGIC) {
            return Ok(raw.to_vec());
        }
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        let key = match &*guard {
            VaultState::Unlocked { key, .. } => key,
            VaultState::Locked(_) | VaultState::Plaintext => {
                bail!("備份資料庫已加密上鎖，請先輸入密碼解鎖")
            }
        };
        decrypt_with_key(key, raw)
    }

    pub(crate) fn encrypt_bytes(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        match &*guard {
            VaultState::Plaintext => Ok(plaintext.to_vec()),
            VaultState::Locked(_) => bail!("備份資料庫已加密上鎖，請先輸入密碼解鎖"),
            VaultState::Unlocked { key, .. } => encrypt_with_key(key, plaintext),
        }
    }
}

/// What an encrypted archive carries in the open so that the password alone opens it, on any
/// computer: how the password becomes a key, and the archive's own key wrapped with that key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArchiveKeyHeader {
    pub format: String,
    pub vault: EncryptionMeta,
    pub wrapped_key_b64: String,
}

const ARCHIVE_KEY_FORMAT: &str = "glb-archive-key-v1";

fn aead_key(raw: &[u8]) -> Result<LessSafeKey> {
    let unbound = UnboundKey::new(&AES_256_GCM, raw)
        .map_err(|_| anyhow::anyhow!("AES-256-GCM key init failed"))?;
    Ok(LessSafeKey::new(unbound))
}

impl VaultCipher {
    /// A fresh key for one archive, or `None` when the backup is not encrypted.
    pub(crate) fn new_archive_key(&self) -> Result<Option<(ArchiveKeyHeader, LessSafeKey)>> {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        let (meta, vault_key) = match &*guard {
            VaultState::Plaintext => return Ok(None),
            VaultState::Locked(_) => bail!("備份資料庫已加密上鎖，請先輸入密碼解鎖"),
            VaultState::Unlocked { meta, key } => (meta, key),
        };
        let mut raw = [0u8; 32];
        SystemRandom::new()
            .fill(&mut raw)
            .map_err(|_| anyhow::anyhow!("無法產生封存金鑰"))?;
        let mut vault = meta.clone();
        vault.pending = false;
        let header = ArchiveKeyHeader {
            format: ARCHIVE_KEY_FORMAT.to_string(),
            vault,
            wrapped_key_b64: BASE64.encode(encrypt_with_key(vault_key, &raw)?),
        };
        Ok(Some((header, aead_key(&raw)?)))
    }

    /// The key of an archive: with the key of this backup if that is the one it was made with,
    /// otherwise with the password the backup had when the archive was made.
    pub(crate) fn open_archive_key(
        &self,
        header: &ArchiveKeyHeader,
        password: Option<&str>,
    ) -> Result<LessSafeKey> {
        if header.format != ARCHIVE_KEY_FORMAT {
            bail!("不支援這個封存檔的加密格式");
        }
        let wrapped = BASE64
            .decode(header.wrapped_key_b64.trim())
            .context("封存檔的金鑰欄位損毀")?;
        if !wrapped.starts_with(MAGIC) {
            bail!("封存檔的金鑰欄位損毀");
        }
        {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if let VaultState::Unlocked { key, .. } = &*guard
                && let Ok(raw) = decrypt_with_key(key, &wrapped)
            {
                return aead_key(&raw);
            }
        }
        let Some(password) = password.filter(|p| !p.trim().is_empty()) else {
            bail!("這個封存檔已加密，請輸入封存當時的備份密碼");
        };
        let key = verify_password_against_meta(password, &header.vault)?;
        aead_key(&decrypt_with_key(&key, &wrapped)?)
    }
}

/// Decrypt something that must be ciphertext: unlike `decrypt_with_key`, plaintext is refused.
pub(crate) fn decrypt_strict(key: &LessSafeKey, raw: &[u8]) -> Result<Vec<u8>> {
    if !raw.starts_with(MAGIC) {
        bail!("加密封存檔中有未加密的內容");
    }
    decrypt_with_key(key, raw)
}

pub(crate) fn build_new_vault_key(password: &str) -> Result<(EncryptionMeta, LessSafeKey)> {
    let trimmed = password.trim();
    if trimmed.chars().count() < MIN_PASSWORD_CHARS {
        bail!("加密密碼長度至少需 {MIN_PASSWORD_CHARS} 個字元");
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt)
        .map_err(|_| anyhow::anyhow!("無法產生加密鹽值"))?;
    let key = derive_aead_key(trimmed, &salt, DEFAULT_PBKDF2_ITERS)?;
    let verifier = encrypt_with_key(&key, VERIFIER_PLAINTEXT)?;
    let meta = EncryptionMeta {
        version: 1,
        kdf: "pbkdf2-hmac-sha256".to_string(),
        iterations: DEFAULT_PBKDF2_ITERS,
        salt_b64: BASE64.encode(salt),
        verifier_b64: BASE64.encode(verifier),
        pending: false,
    };
    Ok((meta, key))
}

fn verify_password_against_meta(password: &str, meta: &EncryptionMeta) -> Result<LessSafeKey> {
    let salt = BASE64
        .decode(meta.salt_b64.trim())
        .context("加密鹽值損毀")?;
    let verifier = BASE64
        .decode(meta.verifier_b64.trim())
        .context("加密驗證欄位損毀")?;
    // A tampered `encryption.json` must not be able to demand an hours-long key derivation.
    if meta.iterations > MAX_PBKDF2_ITERS {
        bail!("encryption.json 的金鑰衍生次數超出允許範圍");
    }
    let key = derive_aead_key(password.trim(), &salt, meta.iterations.max(10_000))?;
    let opened = decrypt_with_key(&key, &verifier).map_err(|_| anyhow::anyhow!("密碼錯誤"))?;
    if opened != VERIFIER_PLAINTEXT {
        bail!("密碼錯誤");
    }
    Ok(key)
}

fn derive_aead_key(password: &str, salt: &[u8], iterations: u32) -> Result<LessSafeKey> {
    let iters = NonZeroU32::new(iterations).context("Invalid PBKDF2 iteration count")?;
    let mut raw_key = [0u8; 32];
    derive(
        PBKDF2_HMAC_SHA256,
        iters,
        salt,
        password.as_bytes(),
        &mut raw_key,
    );
    let unbound = UnboundKey::new(&AES_256_GCM, &raw_key)
        .map_err(|_| anyhow::anyhow!("AES-256-GCM key init failed"))?;
    Ok(LessSafeKey::new(unbound))
}

pub(crate) fn encrypt_with_key(key: &LessSafeKey, plaintext: &[u8]) -> Result<Vec<u8>> {
    if plaintext.starts_with(MAGIC) {
        return Ok(plaintext.to_vec());
    }
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| anyhow::anyhow!("無法產生加密隨機 Nonce"))?;

    let mut body = Vec::with_capacity(plaintext.len() + AES_256_GCM.tag_len());
    body.extend_from_slice(plaintext);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::empty(),
        &mut body,
    )
    .map_err(|_| anyhow::anyhow!("AES-256-GCM 加密失敗"))?;

    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&body);
    Ok(out)
}

pub(crate) fn decrypt_with_key(key: &LessSafeKey, raw: &[u8]) -> Result<Vec<u8>> {
    if !raw.starts_with(MAGIC) {
        return Ok(raw.to_vec());
    }
    if raw.len() < MAGIC.len() + NONCE_LEN + AES_256_GCM.tag_len() {
        bail!("加密檔案長度不足或已損毀");
    }
    let nonce_bytes: [u8; NONCE_LEN] = raw[MAGIC.len()..MAGIC.len() + NONCE_LEN]
        .try_into()
        .unwrap();
    let mut body = raw[MAGIC.len() + NONCE_LEN..].to_vec();
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut body,
        )
        .map_err(|_| anyhow::anyhow!("解密失敗（密碼不符或檔案遭竄改）"))?;
    Ok(plain.to_vec())
}
