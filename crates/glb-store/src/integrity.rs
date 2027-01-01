//! Verification of all canonical files and media checksums (supporting encrypted vaults and
//! shared cross-chat `stickers/` pool).

use crate::canonical::{MessageLog, read_chat_info, read_note};
use crate::crypto::VaultCipher;
use crate::keepsakes::{KEEPSAKES_FILE, files_of};
use crate::{BackupStore, chat_dirs, to_hex};
use anyhow::Result;
use glb_model::{IntegrityReport, Keepsakes};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

impl BackupStore {
    pub fn verify_backup_integrity(&self) -> Result<IntegrityReport> {
        self.ensure_unlocked()?;
        let backup_dir = self.backup_dir();
        let mut report = IntegrityReport {
            chats_checked: 0,
            messages_checked: 0,
            media_files_verified: 0,
            media_without_checksum: 0,
            media_missing: Vec::new(),
            media_hash_mismatch: Vec::new(),
            malformed_lines: Vec::new(),
            healthy: false,
        };
        for dir in chat_dirs(&backup_dir)? {
            verify_chat(&backup_dir, &dir, &self.cipher, &mut report)?;
        }
        report.healthy = report.media_missing.is_empty()
            && report.media_hash_mismatch.is_empty()
            && report.malformed_lines.is_empty();
        Ok(report)
    }
}

fn verify_chat(
    backup_dir: &Path,
    dir: &Path,
    cipher: &VaultCipher,
    report: &mut IntegrityReport,
) -> Result<()> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if read_chat_info(dir, cipher)?.is_none() {
        report.malformed_lines.push(format!("{name}/chat.json"));
    }
    report.chats_checked += 1;

    let log = MessageLog::load(dir, cipher)?;
    report.messages_checked += log.records.len();
    report.malformed_lines.extend(
        log.malformed_lines
            .iter()
            .map(|line| format!("{name}/messages.jsonl:L{line}")),
    );

    // Several messages may share one file; hash it only once.
    let mut digests: HashMap<String, Option<String>> = HashMap::new();
    let kept = read_note(&dir.join(KEEPSAKES_FILE), cipher)?.unwrap_or_else(|_| {
        report
            .malformed_lines
            .push(format!("{name}/{KEEPSAKES_FILE}"));
        Keepsakes::default()
    });
    let of_messages = (log.records.iter().filter_map(|m| m.media.as_ref()))
        .map(|att| (&att.path, att.sha256.as_ref()));
    let beside = files_of(&kept).map(|item| (&item.path, Some(&item.sha256)));
    for (path, sha256) in of_messages.chain(beside) {
        let label = format!("{name}/{path}");
        if !is_safe_relative_media_path(path) {
            report.malformed_lines.push(label);
            continue;
        }
        let target_file = if path.starts_with("stickers/") {
            backup_dir.join(path)
        } else {
            dir.join(path)
        };
        let digest = digests
            .entry(path.clone())
            .or_insert_with(|| hash_decrypted_file(&target_file, cipher));
        match (digest, sha256) {
            (None, _) => report.media_missing.push(label),
            (Some(actual), Some(expected)) if actual != expected => {
                report.media_hash_mismatch.push(label);
            }
            (Some(_), Some(_)) => report.media_files_verified += 1,
            (Some(_), None) => report.media_without_checksum += 1,
        }
    }
    Ok(())
}

pub(crate) fn is_safe_relative_media_path(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.trim().is_empty()
        && !p.is_absolute()
        && (p.starts_with("media") || p.starts_with("stickers"))
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn hash_decrypted_file(path: &Path, cipher: &VaultCipher) -> Option<String> {
    let plain = cipher.read_file(path).ok()?;
    Some(to_hex(&Sha256::digest(&plain)))
}
