//! Request guards and password login.

use crate::AppState;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

pub(crate) const TOKEN_HEADER: &str = "x-glb-token";
const FAILED_LOGIN_DELAY: Duration = Duration::from_millis(500);
/// Wrong passwords in a row that are answered normally before logins are blocked for a while.
const FREE_LOGIN_ATTEMPTS: u32 = 5;
const FIRST_LOCKOUT: Duration = Duration::from_secs(30);
const LONGEST_LOCKOUT: Duration = Duration::from_secs(15 * 60);

/// Create the session token of a password-protected server. It is random and lives only as long
/// as the process: a token derived from the password would let anyone who sees one (in a URL, a
/// log or a browser history) test password guesses offline, and it could never be revoked.
pub(crate) fn random_session_token() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the operating system provides random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Slows down password guessing: after a few wrong passwords, every login is refused for a
/// period that doubles with each further wrong one. It counts all clients together, because
/// behind a reverse proxy they share one address and an attacker can use many addresses.
#[derive(Default)]
pub(crate) struct LoginThrottle {
    failures: u32,
    locked_until: Option<Instant>,
}

impl LoginThrottle {
    /// How long attempts are still refused, if they are.
    pub(crate) fn locked_for(&self, now: Instant) -> Option<Duration> {
        self.locked_until
            .and_then(|until| until.checked_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    pub(crate) fn record_failure(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        if let Some(extra) = self.failures.checked_sub(FREE_LOGIN_ATTEMPTS) {
            let lockout = FIRST_LOCKOUT
                .saturating_mul(1u32.checked_shl(extra).unwrap_or(u32::MAX))
                .min(LONGEST_LOCKOUT);
            self.locked_until = Some(now + lockout);
        }
    }

    pub(crate) fn record_success(&mut self) {
        *self = Self::default();
    }
}

/// Compare secrets without revealing through timing how much of them matches.
fn is_same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (Sha256::digest(a), Sha256::digest(b));
    a.iter()
        .zip(b.iter())
        .fold(0, |diff, (x, y)| diff | (x ^ y))
        == 0
}

/// Origins of the desktop webview, of the app for phones, and of a local development server.
pub(crate) fn is_trusted_origin(origin: &HeaderValue) -> bool {
    origin.to_str().is_ok_and(|origin| {
        matches!(
            origin,
            "tauri://localhost"
                | "http://tauri.localhost"
                | "https://tauri.localhost"
                | "http://phone.localhost"
        ) || origin.starts_with("http://127.0.0.1:")
            || origin.starts_with("http://localhost:")
    })
}

fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next(),
        None => host.split(':').next(),
    };
    matches!(name, Some("127.0.0.1" | "localhost" | "::1"))
}

/// Reject requests that a foreign website makes through the user's browser. Applies to every
/// route, including those that need no token.
pub(crate) async fn browser_guard(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let headers = req.headers();
    if state.loopback_host_guard
        && let Some(host) = headers.get(header::HOST)
        && !host.to_str().is_ok_and(is_loopback_host)
    {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "Invalid Host header"));
    }

    // Without a password there is no token either, and requests without a body bypass CORS, so
    // requests that change something are refused when another website's page sends them.
    let changes_state = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if changes_state && is_from_foreign_page(headers) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "Cross-site request rejected",
        ));
    }

    let mut resp = next.run(req).await;
    let resp_headers = resp.headers_mut();
    // The session token can be part of media URLs; never pass those on as a referrer.
    resp_headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    Ok(resp)
}

/// Whether a browser sent this request from a page of another origin that is not trusted.
/// Programs other than browsers send neither header and are not affected.
fn is_from_foreign_page(headers: &HeaderMap) -> bool {
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN);
    if origin.is_some_and(is_trusted_origin) {
        return false;
    }
    let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    if matches!(site, Some("same-origin" | "none")) {
        return false;
    }
    match origin.and_then(|v| v.to_str().ok()) {
        // "same-site" still covers other ports of this host, and older browsers send no
        // `Sec-Fetch-Site` at all: compare the page's origin with the address that was called.
        Some(origin) => {
            let origin_host = origin.split_once("://").map_or(origin, |(_, host)| host);
            ![
                header::HOST,
                header::HeaderName::from_static("x-forwarded-host"),
            ]
            .into_iter()
            .filter_map(text)
            .any(|host| host.eq_ignore_ascii_case(origin_host))
        }
        None => site == Some("cross-site"),
    }
}

#[derive(Deserialize)]
pub(crate) struct TokenQuery {
    token: Option<String>,
}

/// Check the session token, given as a header or, for URLs used in `<img>`, `<video>` and
/// download links, as a query parameter.
pub(crate) async fn require_token(
    State(state): State<AppState>,
    Query(query): Query<TokenQuery>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if let Some(expected) = &state.session_token {
        let provided = token_from_headers(req.headers()).or(query.token.as_deref());
        if !provided.is_some_and(|token| is_same_secret(token, expected)) {
            return Err(ApiError::unauthorized("Unauthorized session token"));
        }
    }
    Ok(next.run(req).await)
}

fn token_from_headers(headers: &HeaderMap) -> Option<&str> {
    let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    value(TOKEN_HEADER).or_else(|| value("authorization")?.strip_prefix("Bearer "))
}

#[derive(Serialize)]
pub(crate) struct AuthRequiredResponse {
    required: bool,
}

pub(crate) async fn get_auth_required(State(state): State<AppState>) -> Json<AuthRequiredResponse> {
    Json(AuthRequiredResponse {
        required: state.auth_password.is_some(),
    })
}

#[derive(Deserialize)]
pub(crate) struct AuthLoginRequest {
    password: String,
}

#[derive(Serialize)]
pub(crate) struct AuthLoginResponse {
    token: String,
}

pub(crate) async fn post_auth_login(
    State(state): State<AppState>,
    Json(payload): Json<AuthLoginRequest>,
) -> Result<Json<AuthLoginResponse>, ApiError> {
    // The desktop app has a token but no password. It must not hand the token out here, where any
    // local program could ask for it.
    let (Some(password), Some(token)) = (state.auth_password.clone(), state.session_token.clone())
    else {
        return Err(ApiError::bad_request("此環境未啟用密碼登入"));
    };
    let locked_for = state.login_throttle().locked_for(Instant::now());
    if let Some(left) = locked_for {
        // Refused without looking at the password, so that waiting is the only way forward.
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            format!("密碼錯誤次數過多，請於 {} 秒後再試", left.as_secs().max(1)),
        ));
    }
    if !is_same_secret(&password, &payload.password) {
        state.login_throttle().record_failure(Instant::now());
        tokio::time::sleep(FAILED_LOGIN_DELAY).await;
        return Err(ApiError::unauthorized("密碼錯誤"));
    }
    state.login_throttle().record_success();
    Ok(Json(AuthLoginResponse { token }))
}

/// Guard for `/metrics`: open when the API needs no token at all, otherwise the session token or
/// the dedicated metrics token (for a Prometheus scraper) is required.
pub(crate) async fn require_metrics_access(
    State(state): State<AppState>,
    Query(query): Query<TokenQuery>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if let Some(session_token) = &state.session_token {
        let provided = token_from_headers(req.headers()).or(query.token.as_deref());
        let allowed = provided.is_some_and(|token| {
            [Some(session_token), state.metrics_token.as_ref()]
                .into_iter()
                .flatten()
                .any(|expected| is_same_secret(token, expected))
        });
        if !allowed {
            return Err(ApiError::unauthorized("Unauthorized metrics token"));
        }
    }
    Ok(next.run(req).await)
}

impl AppState {
    fn login_throttle(&self) -> std::sync::MutexGuard<'_, LoginThrottle> {
        self.login_throttle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Run a check of the vault password, refusing it while too many wrong ones were given.
    /// Each check costs a key derivation, so unlimited attempts would also keep the CPU busy.
    pub(crate) async fn with_vault_password_throttle<T, F>(&self, check: F) -> Result<T, ApiError>
    where
        F: Future<Output = Result<T, ApiError>>,
    {
        let throttle = || {
            self.vault_throttle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let locked_for = throttle().locked_for(Instant::now());
        if let Some(left) = locked_for {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("密碼錯誤次數過多，請於 {} 秒後再試", left.as_secs().max(1)),
            ));
        }
        let result = check.await;
        match &result {
            Ok(_) => throttle().record_success(),
            Err(_) => throttle().record_failure(Instant::now()),
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_loopback_hosts() {
        for host in ["127.0.0.1", "localhost:8080", "[::1]:8080", "[::1]"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in ["evil.example", "localhost.evil.example:80", "[::2]:80", ""] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }
}
