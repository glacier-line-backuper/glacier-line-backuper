//! Parse CRX3 extension files, cryptographically verify the Chrome extension ID from the
//! CRX3 public key header, extract the embedded ZIP archive, and preserve `"key"` in
//! `manifest.json` so Chromium assigns the exact official `chrome-extension://<id>` origin
//! required by LINE's Letter Sealing Module (`ltsmSandbox.js`).

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::Path;

pub const LINE_EXTENSION_ID: &str = "ophjlpahpchlmihnnnihgmmeilfjmjjc";

/// Compute the 32-character Chrome extension ID (`'a'..='p'`) from a DER SubjectPublicKeyInfo.
pub fn extension_id_from_pubkey(der_pubkey: &[u8]) -> String {
    let digest = Sha256::digest(der_pubkey);
    let mut id = String::with_capacity(32);
    for &byte in &digest[..16] {
        let hi = (byte >> 4) & 0x0f;
        let lo = byte & 0x0f;
        id.push((b'a' + hi) as char);
        id.push((b'a' + lo) as char);
    }
    id
}

/// Read a protobuf varint from `buf`, returning `(value, bytes_consumed)`.
fn read_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0;
    for (i, &b) in buf.iter().enumerate() {
        if i >= 10 {
            return None;
        }
        result |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some((result, i + 1));
        }
        shift += 7;
    }
    None
}

/// Extract the DER public key inside a CRX3 protobuf `CrxFileHeader` that hashes to `expected_id`.
///
/// `CrxFileHeader` (CRX3):
///   repeated AsymmetricKeyProof sha256_with_rsa = 2;
///   repeated AsymmetricKeyProof sha256_with_ecdsa = 3;
/// `AsymmetricKeyProof`:
///   optional bytes public_key = 1;
///   optional bytes signature = 2;
pub fn find_pubkey_in_crx3_header<'a>(header: &'a [u8], expected_id: &str) -> Option<&'a [u8]> {
    let mut pos = 0;
    while pos < header.len() {
        let (tag, n) = read_varint(&header[pos..])?;
        pos += n;
        let wire_type = tag & 0x07;
        let field_num = tag >> 3;
        match wire_type {
            0 => {
                let (_, vn) = read_varint(&header[pos..])?;
                pos += vn;
            }
            1 => pos = pos.checked_add(8)?,
            2 => {
                let (len, ln) = read_varint(&header[pos..])?;
                pos += ln;
                let end = pos.checked_add(len as usize)?;
                if end > header.len() {
                    return None;
                }
                let payload = &header[pos..end];
                pos = end;

                // Fields 2 and 3 are AsymmetricKeyProof submessages
                if (field_num == 2 || field_num == 3)
                    && let Some(pk) = extract_pubkey_from_proof(payload)
                    && extension_id_from_pubkey(pk) == expected_id
                {
                    return Some(pk);
                }
            }
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    None
}

fn extract_pubkey_from_proof(proof: &[u8]) -> Option<&[u8]> {
    let mut pos = 0;
    while pos < proof.len() {
        let (tag, n) = read_varint(&proof[pos..])?;
        pos += n;
        let wire_type = tag & 0x07;
        let field_num = tag >> 3;
        match wire_type {
            0 => {
                let (_, vn) = read_varint(&proof[pos..])?;
                pos += vn;
            }
            1 => pos = pos.checked_add(8)?,
            2 => {
                let (len, ln) = read_varint(&proof[pos..])?;
                pos += ln;
                let end = pos.checked_add(len as usize)?;
                if end > proof.len() {
                    return None;
                }
                let bytes = &proof[pos..end];
                pos = end;
                if field_num == 1 {
                    return Some(bytes);
                }
            }
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    None
}

/// Compute the byte offset where the embedded ZIP payload begins inside a CRX buffer,
/// along with an optional verified DER public key matching `expected_id`.
pub fn parse_crx<'a>(
    buf: &'a [u8],
    expected_id: Option<&str>,
) -> Result<(usize, Option<&'a [u8]>)> {
    if buf.len() < 16 {
        bail!("CRX buffer too small ({} bytes)", buf.len());
    }
    if &buf[0..4] != b"Cr24" {
        // A bare ZIP carries no key, so its origin cannot be verified.
        if &buf[0..4] == b"PK\x03\x04" && expected_id.is_none() {
            return Ok((0, None));
        }
        bail!(
            "Invalid CRX magic bytes: {:02x?} (expected 'Cr24')",
            &buf[0..4]
        );
    }

    let version = u32::from_le_bytes(buf[4..8].try_into().unwrap());
    match version {
        3 => {
            let header_len = u32::from_le_bytes(buf[8..12].try_into().unwrap()) as usize;
            let offset = 12usize
                .checked_add(header_len)
                .context("CRX3 header length overflow")?;
            if offset >= buf.len() {
                bail!(
                    "CRX3 header offset ({offset}) exceeds file size ({})",
                    buf.len()
                );
            }
            let header = &buf[12..offset];
            let pubkey = if let Some(exp_id) = expected_id {
                let pk = find_pubkey_in_crx3_header(header, exp_id).with_context(|| {
                    format!("CRX3 header does not contain a valid public key matching extension ID '{exp_id}'")
                })?;
                Some(pk)
            } else {
                None
            };
            Ok((offset, pubkey))
        }
        2 => {
            let pubkey_len = u32::from_le_bytes(buf[8..12].try_into().unwrap()) as usize;
            let sig_len = u32::from_le_bytes(buf[12..16].try_into().unwrap()) as usize;
            let pk_end = 16usize
                .checked_add(pubkey_len)
                .context("CRX2 pubkey overflow")?;
            let offset = pk_end
                .checked_add(sig_len)
                .context("CRX2 header length overflow")?;
            if offset >= buf.len() {
                bail!(
                    "CRX2 header offset ({offset}) exceeds file size ({})",
                    buf.len()
                );
            }
            let pk = &buf[16..pk_end];
            if let Some(exp_id) = expected_id
                && extension_id_from_pubkey(pk) != exp_id
            {
                bail!("CRX2 public key does not match expected extension ID '{exp_id}'");
            }
            Ok((offset, Some(pk)))
        }
        other => bail!("Unsupported CRX version: {other}"),
    }
}

/// Extract a CRX byte buffer into `dest_dir`, verifying `expected_id` and injecting `"key"`
/// into `manifest.json` so unpacked loading preserves `chrome-extension://<expected_id>`.
pub fn extract_crx_bytes(buf: &[u8], dest_dir: &Path, expected_id: Option<&str>) -> Result<String> {
    let (offset, verified_pubkey) = parse_crx(buf, expected_id)?;
    let zip_slice = &buf[offset..];

    // Unpack next to the destination, so an interruption never leaves a half-written extension.
    let staging = dest_dir.with_extension("partial");
    remove_dir_if_exists(&staging)?;
    fs::create_dir_all(&staging)
        .with_context(|| format!("Failed to create dir {}", staging.display()))?;
    zip::ZipArchive::new(Cursor::new(zip_slice))
        .context("Failed to open embedded CRX ZIP")?
        .extract(&staging)
        .with_context(|| format!("Failed to extract CRX ZIP to {}", staging.display()))?;

    let manifest_path = staging.join("manifest.json");
    let manifest_raw =
        fs::read_to_string(&manifest_path).context("manifest.json missing in extension")?;
    let mut manifest: serde_json::Value =
        serde_json::from_str(&manifest_raw).context("Invalid JSON in extension manifest.json")?;

    if let Some(pk) = verified_pubkey
        && let Some(obj) = manifest.as_object_mut()
        && !obj.contains_key("key")
    {
        obj.insert(
            "key".to_string(),
            serde_json::Value::String(BASE64.encode(pk)),
        );
        fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)
            .context("Failed to write manifest.json with injected public key")?;
    }
    remove_dir_if_exists(dest_dir)?;
    fs::rename(&staging, dest_dir)
        .with_context(|| format!("Failed to install extension to {}", dest_dir.display()))?;

    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    Ok(version)
}

fn remove_dir_if_exists(dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir)
            .with_context(|| format!("Failed to clean existing dir {}", dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_crx3_offset_and_id() {
        let fake_pk = b"test_public_key_der_bytes";
        let expected_id = extension_id_from_pubkey(fake_pk);
        assert_eq!(expected_id.len(), 32);

        // Build minimal AsymmetricKeyProof: field 1 (tag 0x0a), len, fake_pk
        let mut proof = vec![0x0a, fake_pk.len() as u8];
        proof.extend_from_slice(fake_pk);

        // Build minimal CrxFileHeader: field 2 (tag 0x12), len, proof
        let mut header = vec![0x12, proof.len() as u8];
        header.extend_from_slice(&proof);

        let mut fake = Vec::new();
        fake.extend_from_slice(b"Cr24");
        fake.extend_from_slice(&3u32.to_le_bytes());
        fake.extend_from_slice(&(header.len() as u32).to_le_bytes());
        fake.extend_from_slice(&header);
        fake.extend_from_slice(b"PK\x03\x04rest_of_zip");

        let (offset, pk) = parse_crx(&fake, Some(&expected_id)).unwrap();
        assert_eq!(offset, 12 + header.len());
        assert_eq!(pk.unwrap(), fake_pk);
        assert_eq!(&fake[offset..offset + 4], b"PK\x03\x04");
    }
}
