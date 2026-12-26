//! Parse CRX3 extension files, cryptographically verify the CRX3 RSA / ECDSA signature over
//! `signed_header_data` + embedded ZIP archive against the expected Chrome extension ID,
//! extract the ZIP payload, and preserve `"key"` in `manifest.json` so Chromium assigns the
//! exact official `chrome-extension://<id>` origin required by LINE's Letter Sealing Module
//! (`ltsmSandbox.js`).

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ring::signature::{ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::Path;

pub const LINE_EXTENSION_ID: &str = "ophjlpahpchlmihnnnihgmmeilfjmjjc";

/// Domain-separation prefix specified by Chromium `components/crx_file/crx_verifier.cc`.
const CRX3_SIGNED_DATA_PREFIX: &[u8] = b"CRX3 SignedData\0";
/// `CrxFileHeader.signed_header_data` protobuf field number.
const CRX3_SIGNED_HEADER_DATA_FIELD: u64 = 10_000;

/// ASN.1 DER OID `1.2.840.113549.1.1.1` (`rsaEncryption`).
const OID_RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
/// ASN.1 DER OID `1.2.840.10045.2.1` (`id-ecPublicKey`).
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
/// ASN.1 DER OID `1.2.840.10045.3.1.7` (`prime256v1` / `secp256r1`).
const OID_SECP256R1: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProofKind {
    RsaPkcs1Sha256,
    EcdsaP256Sha256,
}

#[derive(Debug, Clone, Copy)]
struct CrxKeyProof<'a> {
    kind: ProofKind,
    public_key_spki: &'a [u8],
    signature: &'a [u8],
}

#[derive(Debug, Default)]
struct ParsedCrx3Header<'a> {
    proofs: Vec<CrxKeyProof<'a>>,
    signed_header_data: Option<&'a [u8]>,
}

/// Compute the 32-character Chrome extension ID (`'a'..='p'`) from a DER SubjectPublicKeyInfo.
pub fn extension_id_from_pubkey(der_pubkey: &[u8]) -> String {
    let digest = Sha256::digest(der_pubkey);
    extension_id_from_crx_id(&digest[..16])
}

fn extension_id_from_crx_id(crx_id_16: &[u8]) -> String {
    let mut id = String::with_capacity(32);
    for &byte in crx_id_16 {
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

/// Parse a CRX3 `CrxFileHeader` protobuf message:
/// - `repeated AsymmetricKeyProof sha256_with_rsa = 2;`
/// - `repeated AsymmetricKeyProof sha256_with_ecdsa = 3;`
/// - `optional bytes signed_header_data = 10000;`
fn parse_crx3_header(header: &[u8]) -> Option<ParsedCrx3Header<'_>> {
    let mut out = ParsedCrx3Header::default();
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
                let end = pos.checked_add(usize::try_from(len).ok()?)?;
                if end > header.len() {
                    return None;
                }
                let payload = &header[pos..end];
                pos = end;

                match field_num {
                    2 => {
                        if let Some((pk, sig)) = parse_asymmetric_key_proof(payload) {
                            out.proofs.push(CrxKeyProof {
                                kind: ProofKind::RsaPkcs1Sha256,
                                public_key_spki: pk,
                                signature: sig,
                            });
                        }
                    }
                    3 => {
                        if let Some((pk, sig)) = parse_asymmetric_key_proof(payload) {
                            out.proofs.push(CrxKeyProof {
                                kind: ProofKind::EcdsaP256Sha256,
                                public_key_spki: pk,
                                signature: sig,
                            });
                        }
                    }
                    CRX3_SIGNED_HEADER_DATA_FIELD => {
                        out.signed_header_data = Some(payload);
                    }
                    _ => {}
                }
            }
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    Some(out)
}

/// Parse `AsymmetricKeyProof { optional bytes public_key = 1; optional bytes signature = 2; }`.
fn parse_asymmetric_key_proof(proof: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut pubkey = None;
    let mut signature = None;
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
                let end = pos.checked_add(usize::try_from(len).ok()?)?;
                if end > proof.len() {
                    return None;
                }
                let bytes = &proof[pos..end];
                pos = end;
                match field_num {
                    1 => pubkey = Some(bytes),
                    2 => signature = Some(bytes),
                    _ => {}
                }
            }
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    match (pubkey, signature) {
        (Some(pk), Some(sig)) if !pk.is_empty() && !sig.is_empty() => Some((pk, sig)),
        _ => None,
    }
}

/// Extract `SignedData.crx_id` (`optional bytes crx_id = 1;`, 16 bytes) from `signed_header_data`.
fn extract_crx_id_from_signed_data(signed_data: &[u8]) -> Option<&[u8]> {
    let mut pos = 0;
    let mut crx_id = None;
    while pos < signed_data.len() {
        let (tag, n) = read_varint(&signed_data[pos..])?;
        pos += n;
        let wire_type = tag & 0x07;
        let field_num = tag >> 3;
        match wire_type {
            0 => {
                let (_, vn) = read_varint(&signed_data[pos..])?;
                pos += vn;
            }
            1 => pos = pos.checked_add(8)?,
            2 => {
                let (len, ln) = read_varint(&signed_data[pos..])?;
                pos += ln;
                let end = pos.checked_add(usize::try_from(len).ok()?)?;
                if end > signed_data.len() {
                    return None;
                }
                let bytes = &signed_data[pos..end];
                pos = end;
                if field_num == 1 {
                    crx_id = Some(bytes);
                }
            }
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    crx_id.filter(|id| id.len() == 16)
}

/// Read one ASN.1 DER Tag-Length-Value element, returning `(tag, value, remaining)`.
fn read_der_tlv(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if buf.len() < 2 {
        return None;
    }
    let tag = buf[0];
    let first_len = buf[1];
    let (hdr_len, content_len) = if (first_len & 0x80) == 0 {
        (2usize, usize::from(first_len))
    } else {
        let num_octets = usize::from(first_len & 0x7f);
        if num_octets == 0 || num_octets > 4 || buf.len() < 2 + num_octets {
            return None;
        }
        let mut len = 0usize;
        for &b in &buf[2..2 + num_octets] {
            len = (len << 8) | usize::from(b);
        }
        (2 + num_octets, len)
    };
    let end = hdr_len.checked_add(content_len)?;
    if end > buf.len() {
        return None;
    }
    Some((tag, &buf[hdr_len..end], &buf[end..]))
}

/// Extract the raw inner public key bytes from an X.509 `SubjectPublicKeyInfo` DER buffer,
/// verifying that its `AlgorithmIdentifier` OID matches `kind`.
fn extract_spki_public_key(spki_der: &[u8], kind: ProofKind) -> Result<&[u8]> {
    let (outer_tag, outer_body, trailing) =
        read_der_tlv(spki_der).context("Invalid SPKI DER outer TLV")?;
    if outer_tag != 0x30 || !trailing.is_empty() {
        bail!("Invalid SPKI DER outer SEQUENCE");
    }
    let (alg_tag, alg_body, rest) =
        read_der_tlv(outer_body).context("Missing AlgorithmIdentifier in SPKI")?;
    if alg_tag != 0x30 {
        bail!("Invalid SPKI AlgorithmIdentifier SEQUENCE");
    }
    let (oid_tag, oid_bytes, alg_params) =
        read_der_tlv(alg_body).context("Missing algorithm OID in SPKI")?;
    if oid_tag != 0x06 {
        bail!("Invalid algorithm OID tag in SPKI");
    }
    match kind {
        ProofKind::RsaPkcs1Sha256 => {
            if oid_bytes != OID_RSA_ENCRYPTION {
                bail!("SPKI algorithm OID is not rsaEncryption");
            }
        }
        ProofKind::EcdsaP256Sha256 => {
            if oid_bytes != OID_EC_PUBLIC_KEY {
                bail!("SPKI algorithm OID is not id-ecPublicKey");
            }
            let (curve_tag, curve_oid, curve_rest) =
                read_der_tlv(alg_params).context("Missing EC curve OID in SPKI")?;
            if curve_tag != 0x06 || curve_oid != OID_SECP256R1 || !curve_rest.is_empty() {
                bail!("SPKI EC curve is not secp256r1 (P-256)");
            }
        }
    }

    let (bs_tag, bs_body, bs_rest) =
        read_der_tlv(rest).context("Missing subjectPublicKey BIT STRING in SPKI")?;
    if bs_tag != 0x03 || !bs_rest.is_empty() || bs_body.first().copied() != Some(0x00) {
        bail!("Invalid subjectPublicKey BIT STRING in SPKI");
    }
    Ok(&bs_body[1..])
}

/// Build the exact CRX3 message signed by `AsymmetricKeyProof.signature`:
/// `"CRX3 SignedData\0" || u32_le(signed_header_data.len()) || signed_header_data || zip_slice`.
fn build_crx3_signed_message(signed_header_data: &[u8], zip_slice: &[u8]) -> Result<Vec<u8>> {
    let shd_len =
        u32::try_from(signed_header_data.len()).context("CRX3 signed_header_data too large")?;
    let total = CRX3_SIGNED_DATA_PREFIX
        .len()
        .checked_add(4)
        .and_then(|n| n.checked_add(signed_header_data.len()))
        .and_then(|n| n.checked_add(zip_slice.len()))
        .context("CRX3 signed payload size overflow")?;
    let mut msg = Vec::with_capacity(total);
    msg.extend_from_slice(CRX3_SIGNED_DATA_PREFIX);
    msg.extend_from_slice(&shd_len.to_le_bytes());
    msg.extend_from_slice(signed_header_data);
    msg.extend_from_slice(zip_slice);
    Ok(msg)
}

fn verify_proof_signature(proof: &CrxKeyProof<'_>, signed_message: &[u8]) -> Result<()> {
    let raw_key = extract_spki_public_key(proof.public_key_spki, proof.kind)?;
    let verifier = match proof.kind {
        ProofKind::RsaPkcs1Sha256 => UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, raw_key),
        ProofKind::EcdsaP256Sha256 => UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, raw_key),
    };
    verifier
        .verify(signed_message, proof.signature)
        .map_err(|_| anyhow::anyhow!("CRX3 cryptographic signature verification failed"))
}

/// Compute the byte offset where the embedded ZIP payload begins inside a CRX3 buffer and
/// cryptographically verify the CRX3 signature over `signed_header_data` + ZIP payload.
pub fn parse_crx<'a>(
    buf: &'a [u8],
    expected_id: Option<&str>,
) -> Result<(usize, Option<&'a [u8]>)> {
    if buf.len() < 16 {
        bail!("CRX buffer too small ({} bytes)", buf.len());
    }
    if &buf[0..4] != b"Cr24" {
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
            let parsed = parse_crx3_header(&buf[12..offset])
                .context("Malformed CRX3 protobuf CrxFileHeader")?;
            let signed_header_data = parsed
                .signed_header_data
                .context("CRX3 header missing signed_header_data")?;
            let crx_id = extract_crx_id_from_signed_data(signed_header_data)
                .context("CRX3 signed_header_data missing valid 16-byte crx_id")?;

            if let Some(exp_id) = expected_id {
                let signed_ext_id = extension_id_from_crx_id(crx_id);
                if signed_ext_id != exp_id {
                    bail!(
                        "CRX3 signed crx_id ('{signed_ext_id}') does not match expected extension ID '{exp_id}'"
                    );
                }
            }

            let zip_slice = &buf[offset..];
            let signed_message = build_crx3_signed_message(signed_header_data, zip_slice)?;

            let verified_pk = parsed
                .proofs
                .iter()
                .filter(|proof| {
                    let pk_hash = Sha256::digest(proof.public_key_spki);
                    &pk_hash[..16] == crx_id
                        && expected_id
                            .is_none_or(|exp| extension_id_from_pubkey(proof.public_key_spki) == exp)
                })
                .find_map(|proof| {
                    verify_proof_signature(proof, &signed_message)
                        .ok()
                        .map(|()| proof.public_key_spki)
                })
                .with_context(|| match expected_id {
                    Some(exp_id) => format!(
                        "CRX3 archive failed cryptographic signature verification for extension ID '{exp_id}'"
                    ),
                    None => "CRX3 archive failed cryptographic signature verification".to_string(),
                })?;

            Ok((offset, Some(verified_pk)))
        }
        2 => {
            bail!(
                "Legacy CRX2 archives are rejected (SHA-1 deprecated); a signed CRX3 package is required"
            )
        }
        other => bail!("Unsupported CRX version: {other}"),
    }
}

/// The `manifest.json` to install for a verified package: the packaged one, with `"key"` added
/// when it is missing so that Chromium gives the unpacked extension its official ID. Returns the
/// file content and the extension version.
fn installed_manifest(
    packaged: &[u8],
    verified_pubkey: Option<&[u8]>,
) -> Result<(Vec<u8>, String)> {
    let mut manifest: serde_json::Value =
        serde_json::from_slice(packaged).context("Invalid JSON in extension manifest.json")?;
    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    if let Some(pk) = verified_pubkey
        && let Some(obj) = manifest.as_object_mut()
        && !obj.contains_key("key")
    {
        obj.insert(
            "key".to_string(),
            serde_json::Value::String(BASE64.encode(pk)),
        );
        return Ok((
            serde_json::to_string_pretty(&manifest)?.into_bytes(),
            version,
        ));
    }
    Ok((packaged.to_vec(), version))
}

/// Extract a CRX3 byte buffer into `dest_dir`, cryptographically verifying `expected_id` and
/// injecting `"key"` into `manifest.json` so unpacked loading preserves `chrome-extension://<expected_id>`.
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
    let packaged = fs::read(&manifest_path).context("manifest.json missing in extension")?;
    let (manifest, version) = installed_manifest(&packaged, verified_pubkey)?;
    if manifest != packaged {
        fs::write(&manifest_path, manifest)
            .context("Failed to write manifest.json with injected public key")?;
    }
    remove_dir_if_exists(dest_dir)?;
    fs::rename(&staging, dest_dir)
        .with_context(|| format!("Failed to install extension to {}", dest_dir.display()))?;

    Ok(version)
}

/// Check that the unpacked extension in `dir` is exactly what the signed package `buf` contains:
/// every packaged file is present and unchanged, and there is no other file. Returns the version.
///
/// The signature is checked first, so this ties the code Chrome is about to load to the
/// publisher's key. Only `_metadata/` may differ: Chromium removes the packaged one when it loads
/// the unpacked extension and keeps generated files of its own there. It holds no code.
pub fn verify_unpacked_extension(buf: &[u8], dir: &Path, expected_id: &str) -> Result<String> {
    let (offset, verified_pubkey) = parse_crx(buf, Some(expected_id))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(&buf[offset..]))
        .context("Failed to open embedded CRX ZIP")?;

    let mut expected_files = std::collections::HashSet::new();
    let mut version = None;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let rel = entry
            .enclosed_name()
            .with_context(|| format!("Unsafe path in extension package: {}", entry.name()))?;
        // Chromium deletes the packaged `_metadata/` when it loads an unpacked extension.
        if rel.starts_with("_metadata") {
            continue;
        }
        let mut packaged = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
        std::io::Read::read_to_end(&mut entry, &mut packaged)?;
        if rel == Path::new("manifest.json") {
            let (manifest, manifest_version) = installed_manifest(&packaged, verified_pubkey)?;
            packaged = manifest;
            version = Some(manifest_version);
        }
        let installed = dir.join(&rel);
        let is_regular_file = fs::symlink_metadata(&installed).is_ok_and(|meta| meta.is_file());
        if !is_regular_file || fs::read(&installed)? != packaged {
            bail!(
                "Extension file was changed or is missing: {}",
                rel.display()
            );
        }
        expected_files.insert(rel);
    }

    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let path = entry.path();
            let rel = path.strip_prefix(dir).unwrap_or(&path).to_path_buf();
            if rel.starts_with("_metadata") {
                continue;
            }
            if entry.file_type()?.is_dir() {
                pending.push(path);
            } else if !expected_files.contains(&rel) {
                bail!("Unexpected file in the extension folder: {}", rel.display());
            }
        }
    }
    version.context("manifest.json missing in extension package")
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
    use ring::rand::SystemRandom;
    use ring::signature::{
        ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair, RSA_PKCS1_SHA256, RsaKeyPair,
    };
    use std::io::Write;
    use tempfile::tempdir;

    const TEST_RSA2048_PKCS8_B64: &str = "MIIEogIBAAKCAQEAjbkb1Ssk37jZmzxffj1gg0EBqJOq49bl8IuoGVhzcfKU45iK+88jaQnvyJ7/ap9mpJcUJ22Zv2ikK/3iBhphNo+cqWYtEk+kiaVP/AHk4e2imnJ92efjBPjD11BHeRQXZMivpJrpBvZaY/9RFb7i+JmG+XlQ3IiWjbVCrCgynLrkxx6qrymlAmAJQ8djqmv2Bq7zd/z2qqQiszMnxczta026GdK7tzv0xOyqWSI9SJG291UhbHRdSl54tvNuC1AZu3uextgVwkyh4aNLY6wDnH/Bc4i7PvltX4hMTZF/zpL6WVLyTg6dyZHKHn9W9Lyo7Uo143aGoZUpqNLbpEVKGwIDAQABAoIBABVNfMSHDqzeQT9XTNdR7H7uN4yaXbaPp9KHe4YLyJaZKw4m8MU29pCkYLmcRLJHMYuN9gaTL+gYl4zRRbc7Id+sqJTB+gZlmErkYWh09G2NZcKncQlfFL27ktx7gbLOdVG95MDuVBaq0x1y1EJbhgxuL16ygJgVo+O7GkF8bVcne0bxzLK5s4ykARmwh4UDTZ7M+KPHAzBYs26EftyiukFtWMezITITwwJJVFEFAQ5c2yDYfndCFuC9SgN8wgwzOLVdJcdfIJcXPw3rRdDV4uTkt3UJH+9BVToGf2mSveBDVNkSnrohd0eOcXkc2fuTV7DELq1cEYc5sXHKM5+QsNECgYEAx4nvl+nTaSgo/FD/ilirTV80mK9HcSC0ZhkfVf2Ia0pF5HF/Wgu+LXJx5VZ6FrhApbx+qWOr5jdJgZlZvbxGmiq+YkhJfGmOX4hVptrHF9tV4sqGMlJQvw+mNYSGDmfZEFDzAxrHs3yVwHLfmejFnzh+xLKNi/p9NgnepcWCaXkCgYEAtdMncT8njbqtnGfc11SJre1KSvbfE3i8XaOQjFdP13DmTkNQ1mYolx1aWQzp2CaaXU1ZuOD7ctEsisff3cLu3SFPToQYQRai0BrSUHabYlcEE0PGTBrA1iQgu5gopBOCga7+GQUrsiryz8GnFyIfpiV6gach64VAoVU2IRYhvzMCgYA90z1LYoXApVLdqvMimIqrNH6FeHm4UZvTrqEI8b9dDuxM9eWxrsXEKxujJYI6m+hb8eWE8n8Gm8bIww0NPtLZXbkTlrY+OC6G5yUyx8K8X5di58FgwiSGroCfQGqQ+BhHd+1z3s5VjJqRwIYLmBXzWXvd0j0NTBWTsscrseDQcQKBgD1O75O96cZeVb/RPaPVu37L7isMxvc31Lv2NP09S4ynYuCszgsc8z7RBO/V7NuXWKFxPXmbUu3KHizFbHTID+a8HpOo8syvp0JoaNX8yDQGhzc/uRNcSf1qvSbEDaAVfAHiUYd6ONugo7Lt5ztjpCxPotko08Uobzx3EQNjBQoFAoGAQBLEmSiRTBd93jRr5vwl5CsT19juXUQchbDoLON4MtjJhwVQvo0LM6GwUL4qAmKEdE4ewgF5d2FB82W83eUdHFOgP4kydeSFH/ay2olhVBiYvqQ8XtFFNCIk5oXo857xSesJT9YZpnXjYJDfQu62OXc+r31alfO1aWd8pvy9KTA=";
    const TEST_RSA2048_SPKI_B64: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAjbkb1Ssk37jZmzxffj1gg0EBqJOq49bl8IuoGVhzcfKU45iK+88jaQnvyJ7/ap9mpJcUJ22Zv2ikK/3iBhphNo+cqWYtEk+kiaVP/AHk4e2imnJ92efjBPjD11BHeRQXZMivpJrpBvZaY/9RFb7i+JmG+XlQ3IiWjbVCrCgynLrkxx6qrymlAmAJQ8djqmv2Bq7zd/z2qqQiszMnxczta026GdK7tzv0xOyqWSI9SJG291UhbHRdSl54tvNuC1AZu3uextgVwkyh4aNLY6wDnH/Bc4i7PvltX4hMTZF/zpL6WVLyTg6dyZHKHn9W9Lyo7Uo143aGoZUpqNLbpEVKGwIDAQAB";

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_proto_bytes(field_num: u64, bytes: &[u8], out: &mut Vec<u8>) {
        encode_varint((field_num << 3) | 2, out);
        encode_varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }

    fn make_extension_zip(version: &str) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            zw.start_file("manifest.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            write!(
                zw,
                r#"{{"manifest_version":3,"name":"Test Ext","version":"{version}"}}"#
            )
            .unwrap();
            zw.start_file(
                "_metadata/verified_contents.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zw.write_all(b"[]").unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn build_signed_crx3(
        proof_field: u64,
        spki_der: &[u8],
        zip_bytes: &[u8],
        sign_fn: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> Vec<u8> {
        let crx_id = &Sha256::digest(spki_der)[..16];
        let mut signed_header_data = Vec::new();
        encode_proto_bytes(1, crx_id, &mut signed_header_data);

        let to_sign = build_crx3_signed_message(&signed_header_data, zip_bytes).unwrap();
        let signature = sign_fn(&to_sign);

        let mut proof = Vec::new();
        encode_proto_bytes(1, spki_der, &mut proof);
        encode_proto_bytes(2, &signature, &mut proof);

        let mut header = Vec::new();
        encode_proto_bytes(proof_field, &proof, &mut header);
        encode_proto_bytes(
            CRX3_SIGNED_HEADER_DATA_FIELD,
            &signed_header_data,
            &mut header,
        );

        let mut crx = Vec::new();
        crx.extend_from_slice(b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
        crx.extend_from_slice(&header);
        crx.extend_from_slice(zip_bytes);
        crx
    }

    /// Wrap a 65-byte uncompressed P-256 EC point into an RFC 5480 SPKI DER buffer.
    fn wrap_p256_point_in_spki(point_65: &[u8]) -> Vec<u8> {
        assert_eq!(point_65.len(), 65);
        // SEQUENCE (0x30, len 89):
        //   SEQUENCE (0x30, len 19): OID id-ecPublicKey (7B) + OID prime256v1 (8B)
        //   BIT STRING (0x03, len 66): 0x00 + 65-byte uncompressed point
        let mut spki = vec![
            0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
            0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
        ];
        spki.extend_from_slice(point_65);
        spki
    }

    #[test]
    fn verifies_valid_rsa_crx3_and_rejects_tampered_zip_or_signature() {
        let rsa_der = BASE64.decode(TEST_RSA2048_PKCS8_B64).unwrap();
        let spki = BASE64.decode(TEST_RSA2048_SPKI_B64).unwrap();
        let expected_id = extension_id_from_pubkey(&spki);
        let keypair = RsaKeyPair::from_der(&rsa_der).unwrap();
        let rng = SystemRandom::new();
        let zip_bytes = make_extension_zip("3.7.2");

        let crx = build_signed_crx3(2, &spki, &zip_bytes, |msg| {
            let mut sig = vec![0u8; keypair.public().modulus_len()];
            keypair
                .sign(&RSA_PKCS1_SHA256, &rng, msg, &mut sig)
                .unwrap();
            sig
        });

        // 1) Valid RSA-signed CRX3 installs cleanly and injects `"key"` into manifest.json:
        let dir = tempdir().unwrap();
        let dest = dir.path().join("line_ext");
        let ver = extract_crx_bytes(&crx, &dest, Some(&expected_id)).unwrap();
        assert_eq!(ver, "3.7.2");
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dest.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["key"].as_str(), Some(TEST_RSA2048_SPKI_B64));

        // 2) Flipping 1 byte inside the embedded ZIP payload MUST fail verification & refuse install:
        let mut tampered_zip = crx.clone();
        let last = tampered_zip.len() - 6;
        tampered_zip[last] ^= 0x01;
        let bad_dest = dir.path().join("tampered_ext");
        assert!(extract_crx_bytes(&tampered_zip, &bad_dest, Some(&expected_id)).is_err());
        assert!(!bad_dest.exists());

        // 3) Wrong expected extension ID MUST fail:
        assert!(parse_crx(&crx, Some(LINE_EXTENSION_ID)).is_err());

        // 4) Unsigned CRX3 header (public key without valid cryptographic signature) MUST fail:
        let mut fake_proof = Vec::new();
        encode_proto_bytes(1, &spki, &mut fake_proof);
        encode_proto_bytes(2, &[0xde, 0xad, 0xbe, 0xef], &mut fake_proof);
        let mut shd = Vec::new();
        encode_proto_bytes(1, &Sha256::digest(&spki)[..16], &mut shd);
        let mut header = Vec::new();
        encode_proto_bytes(2, &fake_proof, &mut header);
        encode_proto_bytes(CRX3_SIGNED_HEADER_DATA_FIELD, &shd, &mut header);
        let mut forged = Vec::new();
        forged.extend_from_slice(b"Cr24");
        forged.extend_from_slice(&3u32.to_le_bytes());
        forged.extend_from_slice(&(header.len() as u32).to_le_bytes());
        forged.extend_from_slice(&header);
        forged.extend_from_slice(&zip_bytes);
        assert!(parse_crx(&forged, Some(&expected_id)).is_err());
    }

    #[test]
    fn verifies_valid_ecdsa_p256_crx3_and_rejects_crx2_downgrade() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let keypair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap();
        let spki = wrap_p256_point_in_spki(keypair.public_key().as_ref());
        let expected_id = extension_id_from_pubkey(&spki);
        let zip_bytes = make_extension_zip("1.0.0");

        let crx = build_signed_crx3(3, &spki, &zip_bytes, |msg| {
            keypair.sign(&rng, msg).unwrap().as_ref().to_vec()
        });
        let (offset, verified_pk) = parse_crx(&crx, Some(&expected_id)).unwrap();
        assert_eq!(verified_pk.unwrap(), spki.as_slice());
        assert_eq!(&crx[offset..offset + 4], b"PK\x03\x04");

        // CRX2 downgrade must be rejected even if the public key matches expected_id:
        let mut crx2 = Vec::new();
        crx2.extend_from_slice(b"Cr24");
        crx2.extend_from_slice(&2u32.to_le_bytes());
        crx2.extend_from_slice(&(spki.len() as u32).to_le_bytes());
        crx2.extend_from_slice(&4u32.to_le_bytes());
        crx2.extend_from_slice(&spki);
        crx2.extend_from_slice(&[1, 2, 3, 4]);
        crx2.extend_from_slice(&zip_bytes);
        assert!(parse_crx(&crx2, Some(&expected_id)).is_err());
    }

    #[test]
    fn unpacked_extension_must_match_its_signed_package_exactly() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let keypair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap();
        let spki = wrap_p256_point_in_spki(keypair.public_key().as_ref());
        let id = extension_id_from_pubkey(&spki);
        let crx = build_signed_crx3(3, &spki, &make_extension_zip("2.5.0"), |msg| {
            keypair.sign(&rng, msg).unwrap().as_ref().to_vec()
        });

        let dir = tempdir().unwrap();
        let ext = dir.path().join("line");
        // Nothing installed yet, then a clean install.
        assert!(verify_unpacked_extension(&crx, &ext, &id).is_err());
        extract_crx_bytes(&crx, &ext, Some(&id)).unwrap();
        assert_eq!(verify_unpacked_extension(&crx, &ext, &id).unwrap(), "2.5.0");

        // Chromium removes the packaged `_metadata/` on load; that is not a change to the code.
        fs::remove_dir_all(ext.join("_metadata")).unwrap();
        assert!(verify_unpacked_extension(&crx, &ext, &id).is_ok());

        // Chromium's own generated files are tolerated; an added script is not.
        fs::create_dir_all(ext.join("_metadata")).unwrap();
        fs::write(ext.join("_metadata/generated"), b"x").unwrap();
        assert!(verify_unpacked_extension(&crx, &ext, &id).is_ok());
        fs::write(ext.join("injected.js"), b"steal()").unwrap();
        assert!(verify_unpacked_extension(&crx, &ext, &id).is_err());
        fs::remove_file(ext.join("injected.js")).unwrap();

        // A changed file is noticed, and so is a package signed for another extension.
        let manifest = fs::read_to_string(ext.join("manifest.json")).unwrap();
        fs::write(
            ext.join("manifest.json"),
            manifest.replace("Test Ext", "Evil"),
        )
        .unwrap();
        assert!(verify_unpacked_extension(&crx, &ext, &id).is_err());
        extract_crx_bytes(&crx, &ext, Some(&id)).unwrap();
        assert!(verify_unpacked_extension(&crx, &ext, LINE_EXTENSION_ID).is_err());
    }
}
