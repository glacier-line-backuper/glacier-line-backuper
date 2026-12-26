//! Multi-account registry and runtime switcher.
//!
//! Each LINE account owns an isolated backup folder, SQLite FTS5 index, and Chrome collector
//! profile (`session_cookies.json`, `chat_snapshots.json`, `collector_config.json`), while sharing
//! a single downloaded Chrome for Testing + unpacked LINE extension `runtime/` directory.

use anyhow::{Context, Result, bail};
use chrono::Utc;
use glb_collector_chrome::CollectorManager;
use glb_model::{AccountProfile, CollectorPhase, Edition};
use glb_store::{BackupStore, atomic_write, sanitize_path_segment};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use tracing::{info, warn};

const REGISTRY_FILE: &str = "accounts.json";
const MCP_SETTINGS_FILE: &str = "mcp_settings.json";
pub const DEFAULT_ACCOUNT_ID: &str = "default";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedMcpSettings {
    enabled: bool,
}

/// Check whether local MCP access has been enabled under `data_root` (or via `GLB_MCP_ENABLED=1`).
pub fn is_mcp_enabled_in_dir(data_root: &Path) -> bool {
    if std::env::var("GLB_MCP_ENABLED")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
    {
        return true;
    }
    fs::read(data_root.join(MCP_SETTINGS_FILE))
        .ok()
        .and_then(|raw| serde_json::from_slice::<PersistedMcpSettings>(&raw).ok())
        .is_some_and(|s| s.enabled)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAccountEntry {
    id: String,
    label: String,
    backup_dir: PathBuf,
    index_path: PathBuf,
    collector_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRegistry {
    active_id: String,
    accounts: Vec<PersistedAccountEntry>,
}

#[derive(Clone)]
struct LoadedAccount {
    store: Arc<BackupStore>,
    collector: Arc<CollectorManager>,
}

struct Inner {
    registry: PersistedRegistry,
    loaded: HashMap<String, LoadedAccount>,
    mcp_enabled: bool,
}

pub struct AccountManager {
    /// `None` for ephemeral single-account test instances.
    data_root: Option<PathBuf>,
    shared_runtime_dir: Option<PathBuf>,
    edition: Edition,
    inner: RwLock<Inner>,
}

impl AccountManager {
    /// Wrap an already-open `(store, collector)` pair without persistence (used by unit tests or
    /// callers that do not pass an explicit `AccountManager`).
    pub fn single(store: Arc<BackupStore>, collector: Arc<CollectorManager>) -> Arc<Self> {
        let backup_dir = store.backup_dir();
        let edition = store.edition();
        let entry = PersistedAccountEntry {
            id: DEFAULT_ACCOUNT_ID.to_string(),
            label: "預設帳號".to_string(),
            backup_dir,
            index_path: PathBuf::from("index.db"),
            collector_dir: PathBuf::from("collector"),
        };
        let mut loaded = HashMap::new();
        loaded.insert(
            DEFAULT_ACCOUNT_ID.to_string(),
            LoadedAccount { store, collector },
        );
        Arc::new(Self {
            data_root: None,
            shared_runtime_dir: None,
            edition,
            inner: RwLock::new(Inner {
                registry: PersistedRegistry {
                    active_id: DEFAULT_ACCOUNT_ID.to_string(),
                    accounts: vec![entry],
                },
                loaded,
                mcp_enabled: false,
            }),
        })
    }

    /// Create or load the persisted multi-account registry under `data_root`, seeding the
    /// `"default"` account from `(default_store, default_collector)` and activating whichever
    /// account was active last session.
    pub fn new(
        data_root: PathBuf,
        default_store: Arc<BackupStore>,
        default_collector: Arc<CollectorManager>,
        default_collector_dir: PathBuf,
    ) -> Result<Arc<Self>> {
        fs::create_dir_all(&data_root)?;
        let edition = default_store.edition();
        let default_backup_dir = default_store.backup_dir();
        let default_index_path = data_root.join("index.db");
        let shared_runtime_dir = default_collector_dir.join("runtime");

        let registry_path = data_root.join(REGISTRY_FILE);
        let mut registry = if let Ok(raw) = fs::read(&registry_path)
            && let Ok(parsed) = serde_json::from_slice::<PersistedRegistry>(&raw)
        {
            parsed
        } else {
            PersistedRegistry {
                active_id: DEFAULT_ACCOUNT_ID.to_string(),
                accounts: Vec::new(),
            }
        };

        if let Some(def) = registry
            .accounts
            .iter_mut()
            .find(|a| a.id == DEFAULT_ACCOUNT_ID)
        {
            def.backup_dir = default_backup_dir;
            def.index_path = default_index_path;
            def.collector_dir = default_collector_dir;
        } else {
            registry.accounts.insert(
                0,
                PersistedAccountEntry {
                    id: DEFAULT_ACCOUNT_ID.to_string(),
                    label: "主要 LINE 帳號".to_string(),
                    backup_dir: default_backup_dir,
                    index_path: default_index_path,
                    collector_dir: default_collector_dir,
                },
            );
        }

        let mut loaded = HashMap::new();
        loaded.insert(
            DEFAULT_ACCOUNT_ID.to_string(),
            LoadedAccount {
                store: default_store,
                collector: default_collector,
            },
        );

        // If a secondary account was active before quit, try opening it right away; fall back to
        // `"default"` if its folder was moved/unmounted.
        if registry.active_id != DEFAULT_ACCOUNT_ID {
            if let Some(entry) = registry
                .accounts
                .iter()
                .find(|a| a.id == registry.active_id)
                .cloned()
            {
                match open_entry(&entry, edition, Some(shared_runtime_dir.clone())) {
                    Ok(acct) => {
                        loaded.insert(entry.id, acct);
                    }
                    Err(err) => {
                        warn!(
                            "Failed to reopen active account {}, falling back to default: {err:#}",
                            entry.id
                        );
                        registry.active_id = DEFAULT_ACCOUNT_ID.to_string();
                    }
                }
            } else {
                registry.active_id = DEFAULT_ACCOUNT_ID.to_string();
            }
        }

        let mcp_enabled = is_mcp_enabled_in_dir(&data_root);
        let mgr = Arc::new(Self {
            data_root: Some(data_root),
            shared_runtime_dir: Some(shared_runtime_dir),
            edition,
            inner: RwLock::new(Inner {
                registry,
                loaded,
                mcp_enabled,
            }),
        });
        mgr.persist_registry();
        Ok(mgr)
    }

    pub fn active_store(&self) -> Arc<BackupStore> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .loaded
            .get(&guard.registry.active_id)
            .or_else(|| guard.loaded.get(DEFAULT_ACCOUNT_ID))
            .expect("at least default account is always loaded")
            .store
            .clone()
    }

    pub fn active_collector(&self) -> Arc<CollectorManager> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .loaded
            .get(&guard.registry.active_id)
            .or_else(|| guard.loaded.get(DEFAULT_ACCOUNT_ID))
            .expect("at least default account is always loaded")
            .collector
            .clone()
    }

    pub fn active_account_id(&self) -> String {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .active_id
            .clone()
    }

    pub fn mcp_enabled(&self) -> bool {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .mcp_enabled
    }

    pub fn set_mcp_enabled(&self, enabled: bool) {
        self.inner
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .mcp_enabled = enabled;
        if let Some(ref data_root) = self.data_root
            && let Ok(raw) = serde_json::to_vec_pretty(&PersistedMcpSettings { enabled })
        {
            let _ = atomic_write(&data_root.join(MCP_SETTINGS_FILE), &raw);
        }
    }

    pub fn list_profiles(&self) -> Vec<AccountProfile> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        let active_id = &guard.registry.active_id;
        guard
            .registry
            .accounts
            .iter()
            .map(|entry| {
                let account_name = guard
                    .loaded
                    .get(&entry.id)
                    .and_then(|l| l.collector.status().account_name)
                    .or_else(|| read_persisted_account_name(&entry.collector_dir));
                let backup_dir = guard
                    .loaded
                    .get(&entry.id)
                    .map_or_else(|| entry.backup_dir.clone(), |l| l.store.backup_dir());
                AccountProfile {
                    id: entry.id.clone(),
                    label: entry.label.clone(),
                    account_name,
                    backup_dir: backup_dir.display().to_string(),
                    active: &entry.id == active_id,
                }
            })
            .collect()
    }

    pub fn update_active_backup_dir(&self, new_dir: &Path) {
        {
            let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
            let active_id = guard.registry.active_id.clone();
            if let Some(entry) = guard
                .registry
                .accounts
                .iter_mut()
                .find(|a| a.id == active_id)
            {
                entry.backup_dir = new_dir.to_path_buf();
            }
        }
        self.persist_registry();
    }

    /// Create a new isolated LINE account profile and immediately switch to it.
    pub async fn create_and_switch(&self, label: &str) -> Result<Vec<AccountProfile>> {
        let Some(ref data_root) = self.data_root else {
            bail!("目前執行環境未設定多帳號資料目錄");
        };
        let clean_label = label.trim();
        let label = if clean_label.is_empty() {
            format!("LINE 帳號 {}", self.list_profiles().len() + 1)
        } else {
            clean_label.to_string()
        };

        let id = format!("acct_{}", Utc::now().timestamp_millis());
        let safe_id = sanitize_path_segment(&id);
        let default_backup_root = {
            let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(active) = guard.loaded.get(&guard.registry.active_id)
                && active.collector.status().phase == CollectorPhase::Syncing
            {
                bail!("目前帳號正在執行備份中，請待備份完成後再新增／切換帳號");
            }
            guard
                .registry
                .accounts
                .iter()
                .find(|a| a.id == DEFAULT_ACCOUNT_ID)
                .map(|a| a.backup_dir.clone())
                .unwrap_or_else(|| data_root.join("backups"))
        };

        let acct_data_dir = data_root.join("accounts").join(&safe_id);
        let entry = PersistedAccountEntry {
            id: id.clone(),
            label,
            backup_dir: default_backup_root.join("accounts").join(&safe_id),
            index_path: acct_data_dir.join("index.db"),
            collector_dir: acct_data_dir.join("collector"),
        };

        let runtime = self.shared_runtime_dir.clone();
        let edition = self.edition;
        let entry_for_open = entry.clone();
        let loaded_acct =
            tokio::task::spawn_blocking(move || open_entry(&entry_for_open, edition, runtime))
                .await
                .context("開啟新帳號資料庫失敗")??;

        let prev_collector = self.active_collector();
        prev_collector.shutdown_preserve_session().await;

        {
            let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
            guard.registry.accounts.push(entry);
            guard.loaded.insert(id.clone(), loaded_acct);
            guard.registry.active_id = id.clone();
        }
        self.persist_registry();
        info!("Created and switched to LINE account profile {id}");
        Ok(self.list_profiles())
    }

    /// Switch the active LINE account profile, cleanly parking/saving the previous browser session.
    pub async fn switch_to(&self, account_id: &str) -> Result<Vec<AccountProfile>> {
        let wanted = account_id.trim();
        if wanted.is_empty() {
            bail!("缺少帳號識別碼");
        }
        let (already_active, entry, already_loaded, prev_collector) = {
            let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
            if guard.registry.active_id == wanted {
                return Ok(self.list_profiles());
            }
            if let Some(active) = guard.loaded.get(&guard.registry.active_id)
                && active.collector.status().phase == CollectorPhase::Syncing
            {
                bail!("目前帳號正在執行備份中，請待備份完成後再切換帳號");
            }
            let entry = guard
                .registry
                .accounts
                .iter()
                .find(|a| a.id == wanted)
                .cloned()
                .with_context(|| format!("找不到帳號設定 {wanted}"))?;
            let already_loaded = guard.loaded.contains_key(wanted);
            let prev = guard
                .loaded
                .get(&guard.registry.active_id)
                .map(|l| l.collector.clone());
            (false, entry, already_loaded, prev)
        };
        let _ = already_active;

        let newly_opened = if already_loaded {
            None
        } else {
            let runtime = self.shared_runtime_dir.clone();
            let edition = self.edition;
            let entry_for_open = entry.clone();
            Some(
                tokio::task::spawn_blocking(move || open_entry(&entry_for_open, edition, runtime))
                    .await
                    .context("開啟帳號資料庫失敗")??,
            )
        };

        if let Some(prev) = prev_collector {
            prev.shutdown_preserve_session().await;
        }

        {
            let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
            if let Some(opened) = newly_opened {
                guard.loaded.insert(entry.id.clone(), opened);
            }
            guard.registry.active_id = entry.id.clone();
        }
        self.persist_registry();
        info!("Switched active LINE account profile to {}", entry.id);
        Ok(self.list_profiles())
    }

    /// Remove a secondary account profile from the switcher (does NOT delete its backup files on
    /// disk so user backups are never lost accidentally).
    pub async fn remove_account(&self, account_id: &str) -> Result<Vec<AccountProfile>> {
        let wanted = account_id.trim();
        if wanted == DEFAULT_ACCOUNT_ID {
            bail!("預設主帳號無法移除");
        }
        let target_loaded = {
            let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.registry.accounts.iter().any(|a| a.id == wanted) {
                bail!("找不到帳號設定 {wanted}");
            }
            if let Some(l) = guard.loaded.get(wanted)
                && l.collector.status().phase == CollectorPhase::Syncing
            {
                bail!("該帳號正在執行備份中，請待備份完成後再移除");
            }
            guard.loaded.get(wanted).cloned()
        };
        if let Some(l) = target_loaded {
            l.collector.shutdown_preserve_session().await;
        }
        {
            let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
            guard.registry.accounts.retain(|a| a.id != wanted);
            guard.loaded.remove(wanted);
            if guard.registry.active_id == wanted {
                guard.registry.active_id = DEFAULT_ACCOUNT_ID.to_string();
            }
        }
        self.persist_registry();
        Ok(self.list_profiles())
    }

    /// Save cookies and close headless Chrome across all loaded accounts on application exit.
    pub async fn shutdown_all(&self) {
        let collectors: Vec<Arc<CollectorManager>> = {
            let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
            guard
                .loaded
                .values()
                .map(|l| Arc::clone(&l.collector))
                .collect()
        };
        for c in collectors {
            c.shutdown_preserve_session().await;
        }
    }

    fn persist_registry(&self) {
        let Some(ref data_root) = self.data_root else {
            return;
        };
        let snapshot = self
            .inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .registry
            .clone();
        if let Ok(json) = serde_json::to_vec_pretty(&snapshot)
            && let Err(err) = atomic_write(&data_root.join(REGISTRY_FILE), &json)
        {
            warn!("Failed to persist accounts.json: {err:#}");
        }
    }
}

fn open_entry(
    entry: &PersistedAccountEntry,
    edition: Edition,
    shared_runtime_dir: Option<PathBuf>,
) -> Result<LoadedAccount> {
    if let Some(parent) = entry.index_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let store = Arc::new(BackupStore::open(
        entry.backup_dir.clone(),
        entry.index_path.clone(),
        edition,
    )?);
    let collector = CollectorManager::new_with_runtime(
        entry.collector_dir.clone(),
        shared_runtime_dir,
        Arc::clone(&store),
    );
    Ok(LoadedAccount { store, collector })
}

#[derive(Deserialize)]
struct PersistedCollectorAccountState {
    account_name: Option<String>,
}

fn read_persisted_account_name(collector_dir: &Path) -> Option<String> {
    let raw = fs::read(collector_dir.join("collector_state.json")).ok()?;
    let parsed: PersistedCollectorAccountState = serde_json::from_slice(&raw).ok()?;
    parsed.account_name.filter(|s| !s.trim().is_empty())
}
