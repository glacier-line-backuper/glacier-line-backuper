//! Verification of all canonical files and media checksums.

use crate::canonical::{MessageLog, read_chat_info};
use crate::{BackupStore, chat_dirs, to_hex};
use anyhow::Result;
use glb_model::IntegrityReport;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;

impl BackupStore {
    pub fn verify_backup_integrity(&self) -> Result<IntegrityReport> {
        let mut report = IntegrityReport {
            chats_checked: 0,
            messages_checked: 0,
            media_files_verified: 0,
            media_missing: Vec::new(),
            media_hash_mismatch: Vec::new(),
            malformed_lines: Vec::new(),
            healthy: false,
        };
        for dir in chat_dirs(&self.backup_dir())? {
            verify_chat(&dir, &mut report)?;
        }
        report.healthy = report.media_missing.is_empty()
            && report.media_hash_mismatch.is_empty()
            && report.malformed_lines.is_empty();
        Ok(report)
    }
}

fn verify_chat(dir: &Path, report: &mut IntegrityReport) -> Result<()> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if read_chat_info(dir)?.is_none() {
        report.malformed_lines.push(format!("{name}/chat.json"));
    }
    report.chats_checked += 1;

    let log = MessageLog::load(dir)?;
    report.messages_checked += log.records.len();
    report.malformed_lines.extend(
        log.malformed_lines
            .iter()
            .map(|line| format!("{name}/messages.jsonl:L{line}")),
    );

    // Several messages may share one file; hash it only once.
    let mut digests: HashMap<&str, Option<String>> = HashMap::new();
    for att in log.records.iter().filter_map(|m| m.media.as_ref()) {
        let label = format!("{name}/{}", att.path);
        if !is_safe_relative_media_path(&att.path) {
            report.malformed_lines.push(label);
            continue;
        }
        let digest = digests
            .entry(&att.path)
            .or_insert_with(|| hash_file(&dir.join(&att.path)).ok());
        match (digest, &att.sha256) {
            (None, _) => report.media_missing.push(label),
            (Some(actual), Some(expected)) if actual != expected => {
                report.media_hash_mismatch.push(label);
            }
            _ => report.media_files_verified += 1,
        }
    }
    Ok(())
}

fn is_safe_relative_media_path(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.trim().is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(to_hex(&hasher.finalize()))
}
