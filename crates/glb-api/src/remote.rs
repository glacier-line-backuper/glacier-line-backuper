//! Copies of archives outside this computer: a WebDAV folder, or a bucket of S3 or of a
//! service that speaks its protocol. Files are sent and fetched in pieces, never held whole.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use glb_store::RemoteTarget;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, RequestBuilder, Response, Url};
use ring::hmac;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// What S3 wants as the hash of a body that is not hashed: allowed where TLS protects it.
const UNSIGNED: &str = "UNSIGNED-PAYLOAD";
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

pub(crate) struct Remote {
    client: reqwest::Client,
    target: RemoteTarget,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Percent-encode one path segment the way S3 signs it.
fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn http_url(raw: &str, what: &str) -> Result<Url> {
    let url = Url::parse(raw.trim()).with_context(|| format!("{what}不是有效的網址"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("{what}必須是 http 或 https 網址");
    }
    Ok(url)
}

/// Check what the user typed before anything is sent anywhere.
pub(crate) fn validate(target: &RemoteTarget) -> Result<()> {
    match target {
        RemoteTarget::Webdav { url, .. } => {
            http_url(url, "WebDAV 資料夾網址")?;
        }
        RemoteTarget::S3 {
            endpoint,
            region,
            bucket,
            access_key,
            ..
        } => {
            http_url(endpoint, "S3 端點")?;
            if region.trim().is_empty() || bucket.trim().is_empty() || access_key.trim().is_empty()
            {
                bail!("S3 的區域、儲存桶與存取金鑰都必須填寫");
            }
            if bucket.contains('/') {
                bail!("儲存桶名稱不可包含斜線");
            }
        }
    }
    Ok(())
}

struct S3Account<'a> {
    access_key: &'a str,
    secret_key: &'a str,
    region: &'a str,
}

/// The `Authorization` header of AWS Signature Version 4 for a request to S3.
/// `headers` are the headers that are signed, as (lower-case name, value), `host` among them.
fn sigv4_authorization(
    method: &str,
    canonical_path: &str,
    headers: &[(&str, &str)],
    payload_hash: &str,
    account: &S3Account,
    now: DateTime<Utc>,
) -> String {
    let S3Account {
        access_key,
        secret_key,
        region,
    } = account;
    let mut headers: Vec<(&str, &str)> = headers.to_vec();
    headers.sort_by_key(|(name, _)| *name);
    let canonical_headers: String = headers
        .iter()
        .map(|(name, value)| format!("{name}:{}\n", value.trim()))
        .collect();
    let signed_headers = headers
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request = format!(
        "{method}\n{canonical_path}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );

    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let scope = format!("{date}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical_request.as_bytes()))
    );
    let sign = |key: &[u8], data: &str| {
        hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data.as_bytes())
            .as_ref()
            .to_vec()
    };
    let mut key = sign(format!("AWS4{secret_key}").as_bytes(), &date);
    for part in [region, "s3", "aws4_request"] {
        key = sign(&key, part);
    }
    let signature = hex(&sign(&key, &string_to_sign));
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    )
}

async fn ok(response: Response, what: &str) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let detail: String = body.chars().take(200).collect();
    bail!("{what}失敗（{status}）{}", detail.trim());
}

impl Remote {
    pub(crate) fn new(target: RemoteTarget) -> Result<Self> {
        validate(&target)?;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(120))
            .user_agent("glacier-line-backuper")
            .build()?;
        Ok(Self { client, target })
    }

    /// A request for the file of this name, authorized. `payload_hash` is for S3.
    fn request(&self, method: Method, name: &str, payload_hash: &str) -> Result<RequestBuilder> {
        match &self.target {
            RemoteTarget::Webdav {
                url,
                username,
                password,
            } => {
                let base = http_url(url, "WebDAV 資料夾網址")?;
                let mut target = base.clone();
                target
                    .path_segments_mut()
                    .map_err(|()| anyhow::anyhow!("WebDAV 資料夾網址無效"))?
                    .pop_if_empty()
                    .push(name);
                let mut request = self.client.request(method, target);
                if !username.is_empty() || !password.is_empty() {
                    request = request.basic_auth(username, Some(password));
                }
                Ok(request)
            }
            RemoteTarget::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                access_key,
                secret_key,
            } => {
                let base = http_url(endpoint, "S3 端點")?;
                let key = format!("{}{name}", prefix.trim_start_matches('/'));
                let canonical_path = format!(
                    "{}/{}/{}",
                    base.path().trim_end_matches('/'),
                    encode_segment(bucket.trim()),
                    key.split('/')
                        .map(encode_segment)
                        .collect::<Vec<_>>()
                        .join("/")
                );
                let host = match base.port() {
                    Some(port) => format!("{}:{port}", base.host_str().unwrap_or_default()),
                    None => base.host_str().unwrap_or_default().to_string(),
                };
                let now = Utc::now();
                let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
                let authorization = sigv4_authorization(
                    method.as_str(),
                    &canonical_path,
                    &[
                        ("host", &host),
                        ("x-amz-content-sha256", payload_hash),
                        ("x-amz-date", &amz_date),
                    ],
                    payload_hash,
                    &S3Account {
                        access_key: access_key.trim(),
                        secret_key: secret_key.trim(),
                        region: region.trim(),
                    },
                    now,
                );
                let target = Url::parse(&format!("{}://{host}{canonical_path}", base.scheme()))?;
                let mut headers = HeaderMap::new();
                headers.insert(
                    HeaderName::from_static("x-amz-content-sha256"),
                    HeaderValue::from_str(payload_hash)?,
                );
                headers.insert(
                    HeaderName::from_static("x-amz-date"),
                    HeaderValue::from_str(&amz_date)?,
                );
                headers.insert(AUTHORIZATION, HeaderValue::from_str(&authorization)?);
                Ok(self.client.request(method, target).headers(headers))
            }
        }
    }

    /// Make the WebDAV folder if it is not there. Servers answer in many ways when it is, so
    /// the answer is not looked at: the upload that follows tells.
    async fn ensure_folder(&self) {
        if let RemoteTarget::Webdav {
            url,
            username,
            password,
        } = &self.target
            && let Ok(base) = http_url(url, "")
            && let Ok(method) = Method::from_bytes(b"MKCOL")
        {
            let mut request = self.client.request(method, base);
            if !username.is_empty() || !password.is_empty() {
                request = request.basic_auth(username, Some(password));
            }
            let _ = request.send().await;
        }
    }

    /// Upload a file under this name, replacing one that is there.
    pub(crate) async fn put_file(&self, name: &str, path: &Path) -> Result<()> {
        self.ensure_folder().await;
        let file = tokio::fs::File::open(path)
            .await
            .with_context(|| format!("無法開啟 {}", path.display()))?;
        let size = file.metadata().await?.len();
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file));
        let response = self
            .request(Method::PUT, name, UNSIGNED)?
            .header(CONTENT_LENGTH, size)
            .body(body)
            // A large file takes as long as it takes; a stalled connection still times out.
            .timeout(Duration::from_secs(24 * 60 * 60))
            .send()
            .await
            .context("無法連線到遠端空間")?;
        ok(response, "上傳").await?;
        Ok(())
    }

    async fn put_bytes(&self, name: &str, bytes: &'static [u8]) -> Result<()> {
        self.ensure_folder().await;
        let response = self
            .request(Method::PUT, name, UNSIGNED)?
            .header(CONTENT_LENGTH, bytes.len())
            .body(bytes)
            .send()
            .await
            .context("無法連線到遠端空間")?;
        ok(response, "寫入").await?;
        Ok(())
    }

    /// Fetch the file of this name, to `dest` if given, and return its SHA-256 and size.
    /// Without `dest` nothing is kept: that is how an uploaded copy is checked.
    pub(crate) async fn fetch(&self, name: &str, dest: Option<&Path>) -> Result<(String, u64)> {
        let response = self
            .request(Method::GET, name, EMPTY_SHA256)?
            .timeout(Duration::from_secs(24 * 60 * 60))
            .send()
            .await
            .context("無法連線到遠端空間")?;
        let mut response = ok(response, "下載").await?;
        let tmp = dest.map(|dest| dest.with_extension(format!("{}.part", std::process::id())));
        let mut file = match &tmp {
            Some(tmp) => Some(tokio::fs::File::create(tmp).await?),
            None => None,
        };
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let received: Result<()> = async {
            while let Some(chunk) = response.chunk().await.context("下載中斷")? {
                hasher.update(&chunk);
                size += chunk.len() as u64;
                if let Some(file) = &mut file {
                    file.write_all(&chunk).await?;
                }
            }
            if let Some(file) = &mut file {
                file.sync_all().await?;
            }
            Ok(())
        }
        .await;
        drop(file);
        match (received, tmp, dest) {
            (Ok(()), Some(tmp), Some(dest)) => tokio::fs::rename(&tmp, dest).await?,
            (Err(err), Some(tmp), _) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(err);
            }
            (Err(err), None, _) => return Err(err),
            _ => {}
        }
        Ok((hex(&hasher.finalize()), size))
    }

    async fn delete(&self, name: &str) -> Result<()> {
        let response = self
            .request(Method::DELETE, name, EMPTY_SHA256)?
            .send()
            .await
            .context("無法連線到遠端空間")?;
        ok(response, "刪除").await?;
        Ok(())
    }

    /// Write a small file, read it back and delete it: the settings work if this returns.
    pub(crate) async fn probe(&self) -> Result<()> {
        const NAME: &str = "GLB-archive-connection-test.zip";
        const CONTENT: &[u8] = b"Glacier Line Backuper connection test";
        self.put_bytes(NAME, CONTENT).await?;
        let (sha256, _) = self.fetch(NAME, None).await?;
        if sha256 != hex(&Sha256::digest(CONTENT)) {
            bail!("遠端空間讀回的內容與寫入的不同");
        }
        // Not being allowed to delete does not stop archives from being kept there.
        let _ = self.delete(NAME).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// "GET Object" from the examples of the Amazon S3 API reference (Signature Version 4).
    #[test]
    fn signs_like_the_s3_reference_example() {
        let authorization = sigv4_authorization(
            "GET",
            "/test.txt",
            &[
                ("host", "examplebucket.s3.amazonaws.com"),
                ("range", "bytes=0-9"),
                ("x-amz-content-sha256", EMPTY_SHA256),
                ("x-amz-date", "20130524T000000Z"),
            ],
            EMPTY_SHA256,
            &S3Account {
                access_key: "AKIAIOSFODNN7EXAMPLE",
                secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
                region: "us-east-1",
            },
            Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap(),
        );
        assert_eq!(
            authorization,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn encodes_path_segments_for_signing() {
        assert_eq!(
            encode_segment("GLB-archive-2026-10.zip"),
            "GLB-archive-2026-10.zip"
        );
        assert_eq!(encode_segment("my folder+備"), "my%20folder%2B%E5%82%99");
    }
}
