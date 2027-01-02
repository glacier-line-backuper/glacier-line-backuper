use super::*;
use axum::body::{Body, Bytes};
use axum::http::{Request, Response, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use glb_model::{CollectorStatus, Edition, HistoryGap, IntegrityReport, MessageRecord, SearchHit};
use http_body_util::BodyExt;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const TOKEN: &str = "secret-tok-123";

struct TestApp {
    router: Router,
    collector: Arc<CollectorManager>,
    _dir: TempDir,
}

impl TestApp {
    fn new(session_token: Option<&str>, auth_password: Option<&str>) -> Self {
        Self::build(session_token, auth_password, None)
    }

    fn with_metrics_token(session_token: Option<&str>, metrics_token: &str) -> Self {
        Self::build(session_token, None, Some(metrics_token))
    }

    fn build(
        session_token: Option<&str>,
        auth_password: Option<&str>,
        metrics_token: Option<&str>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = BackupStore::open(
            dir.path().join("backup"),
            dir.path().join("index.db"),
            Edition::Desktop,
        );
        let store = Arc::new(store.unwrap());
        let collector_dir = dir.path().join("collector");
        let collector = CollectorManager::new(collector_dir.clone(), Arc::clone(&store));
        let accounts = AccountManager::new(
            dir.path().to_path_buf(),
            Arc::clone(&store),
            Arc::clone(&collector),
            collector_dir,
        )
        .unwrap();
        let inbox = dir.path().join("inbox");
        std::fs::create_dir(&inbox).unwrap();
        let router = build_router(ApiConfig {
            store,
            collector: Arc::clone(&collector),
            accounts: Some(accounts),
            host: None,
            session_token: session_token.map(str::to_string),
            auth_password: auth_password.map(str::to_string),
            loopback_host_guard: true,
            static_web_dir: None,
            metrics_token: metrics_token.map(str::to_string),
            phone_inbox: Some(inbox),
        });
        Self {
            router,
            collector,
            _dir: dir,
        }
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Response<Body> {
        let mut req = Request::builder().method(method).uri(uri);
        if !headers.iter().any(|(name, _)| *name == "Host") {
            req = req.header("Host", "127.0.0.1:8080");
        }
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let body = match body {
            Some(json) => {
                req = req.header("Content-Type", "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let req = req.body(body).unwrap();
        self.router.clone().oneshot(req).await.unwrap()
    }

    async fn get(&self, uri: &str) -> Response<Body> {
        self.send("GET", uri, &[("X-GLB-Token", TOKEN)], None).await
    }

    async fn post(&self, uri: &str, body: Value) -> Response<Body> {
        let headers = [("X-GLB-Token", TOKEN)];
        self.send("POST", uri, &headers, Some(body)).await
    }

    async fn import(&self, content: &str) -> String {
        let filename = "[LINE] 與專案群組的聊天.txt";
        let body = json!({ "content": content, "filename": filename });
        let resp = self.post("/api/import/txt", body).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let result: Value = parse(resp).await;
        assert_eq!(result["chat_title"], "專案群組");
        result["chat_id"].as_str().unwrap().to_string()
    }
}

async fn bytes(resp: Response<Body>) -> Bytes {
    resp.into_body().collect().await.unwrap().to_bytes()
}

async fn parse<T: DeserializeOwned>(resp: Response<Body>) -> T {
    serde_json::from_slice(&bytes(resp).await).unwrap()
}

#[tokio::test]
async fn rejects_foreign_hosts_sites_and_missing_tokens() {
    let app = TestApp::new(Some(TOKEN), None);
    let foreign_host = [("Host", "evil.example.com"), ("X-GLB-Token", TOKEN)];
    for uri in ["/api/status", "/api/auth/required", "/metrics"] {
        let resp = app.send("GET", uri, &foreign_host, None).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{uri}");
    }

    let resp = app.send("GET", "/api/status", &[], None).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(app.get("/api/status").await.status(), StatusCode::OK);
    let uri = format!("/api/status?token={TOKEN}");
    let resp = app.send("GET", &uri, &[], None).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Without password and token, other websites must still not be able to trigger actions.
    let open = TestApp::new(None, None);
    for (origin, expected) in [
        ("https://evil.example", StatusCode::FORBIDDEN),
        ("tauri://localhost", StatusCode::OK),
    ] {
        let headers = [("Sec-Fetch-Site", "cross-site"), ("Origin", origin)];
        let resp = open
            .send("POST", "/api/index/rebuild", &headers, None)
            .await;
        assert_eq!(resp.status(), expected, "{origin}");
    }
}

#[tokio::test]
async fn login_hands_out_the_token_only_for_the_password() {
    // Desktop: a token but no password. Nobody may obtain the token through the login route.
    let desktop = TestApp::new(Some(TOKEN), None);
    let login = json!({ "password": "" });
    let resp = desktop
        .send("POST", "/api/auth/login", &[], Some(login))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(!String::from_utf8_lossy(&bytes(resp).await).contains(TOKEN));

    let server = TestApp::new(None, Some("hunter2"));
    let wrong = json!({ "password": "hunter3" });
    let resp = server
        .send("POST", "/api/auth/login", &[], Some(wrong))
        .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let right = json!({ "password": "hunter2" });
    let resp = server
        .send("POST", "/api/auth/login", &[], Some(right))
        .await;
    let login: Value = parse(resp).await;
    let token = login["token"].as_str().unwrap().to_string();
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str())];
    let resp = server.send("GET", "/api/status", &headers, None).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // The token is random: another server with the same password hands out a different one, so
    // a leaked token says nothing about the password.
    let other = TestApp::new(None, Some("hunter2"));
    let right = json!({ "password": "hunter2" });
    let resp = other
        .send("POST", "/api/auth/login", &[], Some(right))
        .await;
    let other_login: Value = parse(resp).await;
    assert_eq!(token.len(), 64);
    assert_ne!(other_login["token"].as_str().unwrap(), token);
    let resp = other.send("GET", "/api/status", &headers, None).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(start_paused = true)]
async fn repeated_wrong_passwords_lock_the_login_for_a_while() {
    let server = TestApp::new(None, Some("hunter2"));
    let login = |password: &'static str| {
        let body = json!({ "password": password });
        server.send("POST", "/api/auth/login", &[], Some(body))
    };
    for _ in 0..5 {
        assert_eq!(login("guess").await.status(), StatusCode::UNAUTHORIZED);
    }
    // Locked: even the right password is refused, without being checked.
    let resp = login("hunter2").await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(String::from_utf8_lossy(&bytes(resp).await).contains("秒後再試"));
    assert_eq!(login("guess").await.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn metrics_need_a_token_once_the_api_is_protected() {
    // No password and no token: metrics stay open, as the whole API is.
    let open = TestApp::new(None, None);
    assert_eq!(
        open.send("GET", "/metrics", &[], None).await.status(),
        StatusCode::OK
    );

    let protected = TestApp::with_metrics_token(Some(TOKEN), "scraper-secret");
    let resp = protected.send("GET", "/metrics", &[], None).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(protected.get("/metrics").await.status(), StatusCode::OK);
    let scraper = [("Authorization", "Bearer scraper-secret")];
    let resp = protected.send("GET", "/metrics", &scraper, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    // The metrics token opens nothing else.
    let resp = protected.send("GET", "/api/status", &scraper, None).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn serves_import_search_paging_integrity_and_metrics() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app
        .import("2026.12.24 星期四\n10:30 王小明 測試整合搜尋關鍵字\n10:31 小華 收到\n")
        .await;

    let search = "/api/search?q=%E6%95%B4%E5%90%88%E6%90%9C%E5%B0%8B\
                  &date_from=2026-12-24&date_to=2026-12-24";
    let hits: Vec<SearchHit> = parse(app.get(search).await).await;
    assert_eq!(hits.len(), 1);

    for (query, expected) in [("after_seq=1", 2), ("before_seq=2", 1)] {
        let uri = format!("/api/chats/{chat_id}/messages?{query}");
        let page: Vec<MessageRecord> = parse(app.get(&uri).await).await;
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].seq, expected, "{query}");
    }

    let resp = app.post("/api/integrity/verify", json!({})).await;
    let report: IntegrityReport = parse(resp).await;
    assert!(report.healthy);
    assert_eq!(report.chats_checked, 1);

    let metrics = bytes(app.get("/metrics").await).await;
    let metrics = String::from_utf8_lossy(&metrics);
    assert!(metrics.contains("glb_chats_total 1\n"));
    assert!(metrics.contains("glb_messages_total 2\n"));
}

#[tokio::test]
async fn media_supports_ranges_and_never_renders_documents() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app
        .import("2026.12.24 星期四\n10:30 王小明 影片\n10:31 王小明 報告.html\n")
        .await;
    let attach = |seq: u64, filename: &str, data: &str| {
        let body = json!({
            "target_seq": seq,
            "filename": filename,
            "data_base64": data,
        });
        (format!("/api/chats/{chat_id}/media"), body)
    };

    let mut urls = Vec::new();
    for (seq, filename, data) in [
        (1, "clip.mp4", "MDEyMzQ1Njc4OQ=="), // 0123456789
        (2, "報告.html", "PGgxPg=="),
    ] {
        let (uri, body) = attach(seq, filename, data);
        let resp = app.post(&uri, body).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let record: MessageRecord = parse(resp).await;
        let path = record.media.unwrap().path;
        urls.push(format!("/api/chats/{chat_id}/{}", percent_encode(&path)));
    }

    let headers = [("X-GLB-Token", TOKEN), ("Range", "bytes=2-4")];
    let resp = app.send("GET", &urls[0], &headers, None).await;
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.headers()["content-type"], "video/mp4");
    assert!(!resp.headers().contains_key("content-disposition"));
    assert_eq!(bytes(resp).await, "234");

    let resp = app.get(&urls[1]).await;
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
    let disposition = resp.headers()["content-disposition"].to_str().unwrap();
    assert!(disposition.starts_with("attachment; filename*=UTF-8''"));

    let resp = app
        .get(&format!(
            "/api/chats/{chat_id}/media/..%2F..%2Fmanifest.json"
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

fn percent_encode(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'/' | b'.' | b'_' | b'-' => char::from(b).to_string(),
            b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn zip_export_streams_with_its_unicode_filename() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app.import("2026.12.24 星期四\n10:30 王小明 哈囉\n").await;
    let resp = app.get(&format!("/api/chats/{chat_id}/export/zip")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let disposition = resp.headers()["content-disposition"].to_str().unwrap();
    assert!(disposition.contains("%E5%B0%88%E6%A1%88"), "{disposition}");
    let length: usize = resp.headers()["content-length"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body = bytes(resp).await;
    assert_eq!(body.len(), length);
    assert!(body.starts_with(b"PK\x03\x04"));

    let resp = app.get("/api/chats/missing/export/zip").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn txt_import_automatically_resolves_covered_history_gaps() {
    let app = TestApp::new(Some(TOKEN), None);
    // Store both pre-gap (12/20 10:00) and post-gap (12/24 10:30) messages, with an unanchored gap in between:
    let chat_id = app
        .import(
            "2026.12.20 星期日\n10:00 王小明 第一則\n2026.12.24 星期四\n10:30 王小明 接回最新\n",
        )
        .await;

    // TXT imports without an explicit offset use this computer's time zone, so the gap
    // boundaries must be expressed in it too (CI runs in UTC, not +08:00):
    let local = |s: &str| {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_local_timezone(chrono::Local)
            .unwrap()
            .fixed_offset()
    };
    let t1 = local("2026-12-20T10:00:35");
    let t2 = local("2026-12-24T10:30:18");
    assert!(app.collector.record_history_gap(HistoryGap {
        chat_id: chat_id.clone(),
        chat_title: "專案群組".into(),
        detected_at: t2,
        after_timestamp: t1,
        before_timestamp: t2,
        unverified_overlap: false,
    }));

    let status: CollectorStatus = parse(app.get("/api/collector/status").await).await;
    assert_eq!(status.history_gaps.len(), 1);

    // 1) A TXT spanning 12/19 .. 12/25 WITHOUT matching the stored boundary anchors must NOT clear the gap:
    app.import("2026.12.19 星期六\n09:00 路人 無關更早\n2026.12.25 星期五\n18:00 路人 無關更晚\n")
        .await;
    let status_mid: CollectorStatus = parse(app.get("/api/collector/status").await).await;
    assert_eq!(
        status_mid.history_gaps.len(),
        1,
        "timestamp span alone without anchor match must not clear HistoryGap"
    );

    // 2) A TXT matching BOTH boundary anchors (10:00 第一則 & 10:30 接回最新) bridges and clears the gap:
    app.import(
        "2026.12.20 星期日\n10:00 王小明 第一則\n2026.12.22 星期二\n12:00 王小明 補回中間缺口\n2026.12.24 星期四\n10:30 王小明 接回最新\n",
    )
    .await;

    let status_after: CollectorStatus = parse(app.get("/api/collector/status").await).await;
    assert!(status_after.history_gaps.is_empty());
}

#[tokio::test]
async fn multi_account_switching_encryption_avatars_and_shared_stickers_work_end_to_end() {
    let app = TestApp::new(Some(TOKEN), None);

    // Capabilities reflect new brand & multi-account support:
    let caps: Value = parse(app.get("/api/capabilities").await).await;
    assert_eq!(caps["app_name"], "Glacier Line Backuper");
    assert_eq!(caps["multi_account"], true);

    // Import into default account and attach a sticker + video:
    let chat_a = app
        .import("2026.12.24 星期四\n10:30 王小明 [貼圖]\n10:31 王小明 影片\n")
        .await;

    // Tiny PNG magic bytes for sticker (`\x89PNG\r\n\x1a\n...`) and MP4 bytes for video:
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let sticker_resp = app
        .post(
            &format!("/api/chats/{chat_a}/media"),
            json!({ "target_seq": 1, "filename": "line_sticker.png", "data_base64": png_b64 }),
        )
        .await;
    assert_eq!(sticker_resp.status(), StatusCode::OK);
    let sticker_rec: MessageRecord = parse(sticker_resp).await;
    let sticker_path = sticker_rec.media.unwrap().path;
    assert!(
        sticker_path.starts_with("stickers/"),
        "stickers must live in shared pool: {sticker_path}"
    );
    let sticker_url = format!(
        "/api/chats/{chat_a}/media/{}",
        percent_encode(&sticker_path)
    );
    let get_sticker = app.get(&sticker_url).await;
    assert_eq!(get_sticker.status(), StatusCode::OK);
    assert_eq!(get_sticker.headers()["content-type"], "image/png");

    let mp4_resp = app
        .post(
            &format!("/api/chats/{chat_a}/media"),
            json!({ "target_seq": 2, "filename": "clip.mp4", "data_base64": "MDEyMzQ1Njc4OQ==" }),
        )
        .await;
    let mp4_rec: MessageRecord = parse(mp4_resp).await;
    let mp4_url = format!(
        "/api/chats/{chat_a}/{}",
        percent_encode(&mp4_rec.media.unwrap().path)
    );

    // Enable AES-256-GCM encryption on default account:
    let enc_resp = app
        .post(
            "/api/encryption/enable",
            json!({ "password": "Vault#2026" }),
        )
        .await;
    assert_eq!(enc_resp.status(), StatusCode::OK);
    let enc_st: Value = parse(enc_resp).await;
    assert_eq!(enc_st["encrypted"], true);
    assert_eq!(enc_st["locked"], false);

    // Encrypted video still supports HTTP Range requests (`206 Partial Content`):
    let range_resp = app
        .send(
            "GET",
            &mp4_url,
            &[("X-GLB-Token", TOKEN), ("Range", "bytes=3-6")],
            None,
        )
        .await;
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes(range_resp).await, "3456");

    // Create & switch to a second LINE account:
    let created: Vec<Value> = parse(
        app.post("/api/accounts", json!({ "label": "工作帳號" }))
            .await,
    )
    .await;
    assert_eq!(created.len(), 2);
    let work_id = created.iter().find(|a| a["active"] == true).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(work_id, "default");

    // Second account starts clean (0 chats, unencrypted):
    let st_work: Value = parse(app.get("/api/status").await).await;
    assert_eq!(st_work["chat_count"], 0);
    let enc_work: Value = parse(app.get("/api/encryption/status").await).await;
    assert_eq!(enc_work["encrypted"], false);

    // Switch back to default account -> sees its chat again:
    let switched: Vec<Value> = parse(
        app.post("/api/accounts/switch", json!({ "account_id": "default" }))
            .await,
    )
    .await;
    assert_eq!(
        switched.iter().find(|a| a["active"] == true).unwrap()["id"],
        "default"
    );
    let st_def: Value = parse(app.get("/api/status").await).await;
    assert_eq!(st_def["chat_count"], 1);
    assert_eq!(st_def["sticker_count"], 1);
    assert_eq!(st_def["video_count"], 1);
    assert!(st_def["storage"]["total_bytes"].as_u64().unwrap() > 0);

    // MCP endpoint is opt-in (403 when disabled, 200 JSON-RPC once enabled):
    let mcp_call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "list_chats", "arguments": {} }
    });
    assert_eq!(
        app.post("/api/mcp", mcp_call.clone()).await.status(),
        StatusCode::FORBIDDEN
    );
    let mcp_st: Value = parse(
        app.post("/api/mcp/config", json!({ "enabled": true }))
            .await,
    )
    .await;
    assert_eq!(mcp_st["enabled"], true);
    let mcp_resp: Value = parse(app.post("/api/mcp", mcp_call).await).await;
    assert!(
        mcp_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("專案群組")
    );
}

#[tokio::test]
async fn data_export_returns_csv_and_json_limited_to_the_date_range() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app
        .import(
            "2026.12.20 星期日\n10:00 王小明 第一則\n2026.12.24 星期四\n10:30 王小明 =SUM(A1)\n",
        )
        .await;
    let base = format!("/api/chats/{chat_id}/export/data");

    let csv: Value = parse(app.get(&format!("{base}?format=csv")).await).await;
    assert_eq!(csv["filename"], "專案群組.csv");
    let content = csv["content"].as_str().unwrap();
    assert!(content.starts_with("\u{feff}seq,timestamp,date,time,sender,"));
    assert_eq!(content.lines().count(), 3);
    assert!(content.contains(",2026-12-20,10:00:00,\"王小明\","));
    // Text that a spreadsheet would run as a formula is neutralised.
    assert!(content.contains(",\"'=SUM(A1)\","));

    let uri = format!("{base}?format=json&date_from=2026-12-24&date_to=2026-12-24");
    let json_export: Value = parse(app.get(&uri).await).await;
    assert_eq!(
        json_export["filename"],
        "專案群組_2026-12-24_2026-12-24.json"
    );
    let doc: Value = serde_json::from_str(json_export["content"].as_str().unwrap()).unwrap();
    assert_eq!(doc["message_count"], 1);
    assert_eq!(doc["chat"]["title"], "專案群組");
    assert_eq!(doc["messages"][0]["text"], "=SUM(A1)");

    for bad in [
        "format=xml",
        "format=csv&date_from=2026-13-40",
        "format=csv&date_from=2026-12-25&date_to=2026-12-24",
    ] {
        let resp = app.get(&format!("{base}?{bad}")).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let resp = app.get("/api/chats/missing/export/data?format=csv").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn state_changing_requests_from_other_origins_are_refused() {
    let open = TestApp::new(None, None);
    type Headers = &'static [(&'static str, &'static str)];
    let cases: [(&str, Headers, StatusCode); 6] = [
        // Another site, any method that changes something.
        (
            "DELETE",
            &[
                ("Sec-Fetch-Site", "cross-site"),
                ("Origin", "https://evil.example"),
            ],
            StatusCode::FORBIDDEN,
        ),
        // A browser without `Sec-Fetch-Site`: the origin does not match the address called.
        (
            "POST",
            &[("Origin", "https://evil.example")],
            StatusCode::FORBIDDEN,
        ),
        // Another port of this machine counts as "same-site" but is a different origin.
        (
            "POST",
            &[
                ("Sec-Fetch-Site", "same-site"),
                ("Origin", "http://127.0.0.1.evil.example"),
            ],
            StatusCode::FORBIDDEN,
        ),
        // The page served by this server itself, with and without `Sec-Fetch-Site`.
        (
            "POST",
            &[
                ("Sec-Fetch-Site", "same-origin"),
                ("Origin", "http://nas.example:8080"),
            ],
            StatusCode::OK,
        ),
        (
            "POST",
            &[("Origin", "http://127.0.0.1:8080")],
            StatusCode::OK,
        ),
        // Not a browser at all.
        ("POST", &[], StatusCode::OK),
    ];
    for (method, headers, expected) in cases {
        let uri = if method == "DELETE" {
            "/api/accounts/nobody"
        } else {
            "/api/index/rebuild"
        };
        let status = open.send(method, uri, headers, None).await.status();
        if expected == StatusCode::FORBIDDEN {
            assert_eq!(status, expected, "{method} {headers:?}");
        } else {
            assert_ne!(status, StatusCode::FORBIDDEN, "{method} {headers:?}");
        }
    }
    let resp = open.send("GET", "/api/status", &[], None).await;
    assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
    assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn repeated_wrong_vault_passwords_are_throttled() {
    let app = TestApp::new(Some(TOKEN), None);
    let enable = json!({ "password": "correct horse" });
    let resp = app.post("/api/encryption/enable", enable).await;
    assert_eq!(resp.status(), StatusCode::OK);
    for _ in 0..5 {
        let wrong = json!({ "password": "wrong guess" });
        let resp = app.post("/api/encryption/unlock", wrong).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }
    let right = json!({ "password": "correct horse" });
    let resp = app.post("/api/encryption/unlock", right).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn deleting_goes_through_the_trash_and_can_stop_the_backup_of_a_chat() {
    let app = TestApp::new(Some(TOKEN), None);
    let token = [("X-GLB-Token", TOKEN)];
    let chat_id = app
        .import("2026.12.24 星期四\n10:30 王小明 留著\n10:31 小華 要刪掉的\n")
        .await;
    let messages_uri = format!("/api/chats/{chat_id}/messages");
    let page: Vec<MessageRecord> = parse(app.get(&messages_uri).await).await;
    let doomed = page[1].id.clone();

    // One message: to the trash, back, and then away for good.
    let delete_uri = format!("/api/chats/{chat_id}/messages/delete");
    let resp = app.post(&delete_uri, json!({ "ids": [doomed] })).await;
    assert_eq!(parse::<Value>(resp).await["messages"], 1);
    let page: Vec<MessageRecord> = parse(app.get(&messages_uri).await).await;
    assert_eq!(page.len(), 1);
    let trash: Value = parse(app.get("/api/trash").await).await;
    assert_eq!(trash["retention_days"], 30);
    assert_eq!(trash["messages"][0]["message"]["text"], "要刪掉的");
    assert_eq!(trash["messages"][0]["chat_title"], "專案群組");

    let restore_uri = format!("/api/trash/messages/{chat_id}/restore");
    app.post(&restore_uri, json!({ "ids": [doomed] })).await;
    let page: Vec<MessageRecord> = parse(app.get(&messages_uri).await).await;
    assert_eq!(page.len(), 2);

    app.post(&delete_uri, json!({ "ids": [doomed] })).await;
    let purge_uri = format!("/api/trash/messages/{chat_id}/purge");
    let resp = app.post(&purge_uri, json!({ "ids": [doomed] })).await;
    assert_eq!(parse::<Value>(resp).await["messages"], 1);
    let trash: Value = parse(app.get("/api/trash").await).await;
    assert_eq!(trash["messages"].as_array().unwrap().len(), 0);

    // The whole chat, also taking it out of the automatic backup.
    let chat_uri = format!("/api/chats/{chat_id}");
    let body = Some(json!({ "stop_backup": true }));
    let resp = app.send("DELETE", &chat_uri, &token, body).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let trashed: Value = parse(resp).await;
    assert_eq!(trashed["message_count"], 1);
    assert_eq!(
        app.collector.status().config.excluded_chat_titles,
        ["專案群組"]
    );
    let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
    assert!(chats.is_empty());

    let trash_id = trashed["trash_id"].as_str().unwrap();
    let restore = format!("/api/trash/chats/{trash_id}/restore");
    let restored: Value = parse(app.post(&restore, json!({})).await).await;
    assert_eq!(restored["chat_id"], chat_id.as_str());
    let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
    assert_eq!(chats.len(), 1);

    // Without a body the chat is deleted and the backup settings stay as they are.
    let resp = app.send("DELETE", &chat_uri, &token, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = app.send("DELETE", "/api/trash", &token, None).await;
    assert_eq!(parse::<Value>(resp).await["chats"], 1);
    let trash: Value = parse(app.get("/api/trash").await).await;
    assert_eq!(trash["chats"].as_array().unwrap().len(), 0);
    let resp = app.send("DELETE", &chat_uri, &token, None).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_month_is_archived_removed_and_imported_back_through_the_api() {
    let app = TestApp::new(Some(TOKEN), None);
    let token = [("X-GLB-Token", TOKEN)];
    let chat_id = app
        .import("2025.10.24 星期五\n10:30 王小明 十月的訊息\n10:31 小華 收到\n")
        .await;
    let messages_uri = format!("/api/chats/{chat_id}/messages");

    // Without a folder nothing is archived.
    let resp = app.post("/api/archive/months/2025-10", json!({})).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let cold = app._dir.path().join("cold");
    let settings = json!({ "target_dir": cold.to_string_lossy(), "auto": false });
    let overview: Value = parse(app.post("/api/archive/settings", settings).await).await;
    assert_eq!(overview["encrypted"], false);
    assert_eq!(overview["months"][0]["month"], "2025-10");
    assert_eq!(overview["months"][0]["local_messages"], 2);
    assert_eq!(overview["months"][0]["finished"], true);

    // Turning automatic archiving on archives the finished months at once.
    let auto = json!({ "target_dir": cold.to_string_lossy(), "auto": true });
    let overview: Value = parse(app.post("/api/archive/settings", auto).await).await;
    assert_eq!(overview["months"][0]["file_present"], true);

    let entry: Value = parse(app.post("/api/archive/months/2025-10", json!({})).await).await;
    assert_eq!(entry["messages"], 2);
    assert!(cold.join("GLB-archive-2025-10.zip").is_file());
    let resp = app.post("/api/archive/months/2025-13x", json!({})).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let uri = "/api/archive/months/2025-10/local";
    let removed: Value = parse(app.send("DELETE", uri, &token, None).await).await;
    assert_eq!(removed["messages"], 2);
    let page: Vec<MessageRecord> = parse(app.get(&messages_uri).await).await;
    assert!(page.is_empty());
    let overview: Value = parse(app.get("/api/archive").await).await;
    assert_eq!(overview["months"][0]["archive"]["removed_local"], true);
    assert_eq!(overview["files"][0], "GLB-archive-2025-10.zip");

    let body = json!({ "file": "GLB-archive-2025-10.zip" });
    let imported: Value = parse(app.post("/api/archive/import", body).await).await;
    assert_eq!(imported["messages_added"], 2);
    let page: Vec<MessageRecord> = parse(app.get(&messages_uri).await).await;
    assert_eq!(page.len(), 2);
}

#[tokio::test]
async fn a_second_source_adds_what_is_new_and_notes_what_differs() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app
        .import(
            "2026.12.20 星期日\n10:00 小安 明天要不要去爬山\n10:02 阿哲 好啊幾點集合\n\
             10:05 小安 七點在捷運站\n10:06 阿哲 我帶早餐\n",
        )
        .await;

    // The app that reads the window: it misread one line and saw two newer messages.
    let line = |time: &str, sender: &str, text: &str| json!({ "date": "2026-12-20", "time": time, "sender": sender, "text": text });
    let mut newer = line("11:30", "阿哲", "到了跟我說");
    newer["gap_before"] = json!(true);
    let transcript = json!({
        "format": "aletsch-transcript/2",
        "source": "line-android-app",
        "method": "picture",
        "title": "專案群組",
        "reached_start": false,
        "ended": "time",
        "gaps": 1,
        "lines": [
            line("10:02", "阿哲", "好啊幾點集合"),
            line("10:05", "小安", "七點在捷運站"),
            line("10:06", "阿哲", "我帶旱餐"),
            newer,
            { "date": "2026-12-20", "time": "11:31", "sender_unknown": true, "text": "好" },
        ],
    });
    let body = json!({ "content": transcript.to_string(), "filename": "a.json" });
    let resp = app.post("/api/import/txt", body.clone()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let result: Value = parse(resp).await;
    assert_eq!(result["chat_id"], chat_id.as_str());
    assert_eq!(result["appended_count"], 2);
    assert_eq!(result["differing_count"], 1);

    // The export stays what is shown; the other version is kept with it.
    let messages: Vec<Value> =
        parse(app.get(&format!("/api/chats/{chat_id}/messages")).await).await;
    assert_eq!(messages.len(), 6);
    assert_eq!(messages[3]["text"], "我帶早餐");
    let other = &messages[3]["readings"][1];
    assert_eq!(other["source"]["method"], "recognition");
    assert_eq!(other["text"], "我帶旱餐");
    assert_eq!(messages[5]["sender"]["id"], "unknown");

    let readings: Value = parse(app.get(&format!("/api/chats/{chat_id}/readings")).await).await;
    assert_eq!(readings["runs"].as_array().unwrap().len(), 2);
    assert_eq!(readings["differing"].as_array().unwrap().len(), 1);
    let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
    assert_eq!(chats[0]["differing_count"], 1);
    assert_eq!(chats[0]["coverage"]["gaps"].as_array().unwrap().len(), 1);

    // Once more, and nothing changes.
    let again: Value = parse(app.post("/api/import/txt", body).await).await;
    assert_eq!(again["appended_count"], 0);

    let bad = json!({ "content": "{\"title\": \"A\"}", "filename": "b.json" });
    let resp = app.post("/api/import/txt", bad).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_order_the_sources_come_in_changes_nothing() {
    let export = "[LINE] 週末爬山小隊的聊天記錄\n\n2026/12/20（日）\n\
        10:00\t小安\t明天要不要去爬山(happy)\n10:02\t王小明\t好啊幾點集合\n\
        10:03\t小安\t[貼圖]\n10:05\t小安\t七點在捷運站\n10:06\t王小明\t我帶早餐\n\
        10:40\t阿哲加入聊天\n10:41\t阿哲\t大家好(wave)(wave)\n10:41\t王小明\t歡迎\n";
    let line = |time: &str, sender: &str, text: &str| json!({ "date": "2026-12-20", "time": time, "sender": sender, "text": text });
    let notice = json!({ "date": "2026-12-20", "text": "阿哲加入聊天" });
    // LINE on a phone: a sticker without a word for it, and pieces out of order.
    let phone = json!({
        "format": "aletsch-transcript/2", "source": "line-android-app", "title": "週末爬山小隊",
        "lines": [
            line("10:00", "小安", "明天要不要去爬山(happy)"),
            line("10:02", "", "好啊幾點集合"),
            line("10:03", "小安", "[照片、貼圖或檔案]"),
            notice.clone(),
            line("10:05", "小安", "七點在捷運站"),
            line("10:06", "", "我帶早餐"),
            line("10:41", "阿哲", "大家好(wave)(wave)"),
            line("10:41", "", "歡迎"),
            line("11:00", "", "明天見"),
        ],
    });
    // LINE on a Mac: a mark for each small picture, an empty line for a sticker.
    let mac = json!({
        "format": "aletsch-transcript/2", "source": "line-mac", "title": "週末爬山小隊",
        "lines": [
            line("10:00", "小安", "明天要不要去爬山\u{fffc}"),
            line("10:02", "", "好啊幾點集合"),
            line("10:03", "小安", ""),
            line("10:05", "小安", "七點在捷運站"),
            line("10:06", "", "我帶早餐"),
            notice.clone(),
            line("10:41", "阿哲", "大家好\u{fffc}\u{fffc}"),
            line("10:41", "", "歡迎"),
        ],
    });
    // The first form of the file: a notice has the time of the line before it.
    let mut early = notice;
    early["time"] = json!("10:06");
    let windows = json!({
        "format": "glb-line-transcript/1", "source": "line-windows", "title": "週末爬山小隊",
        "lines": [
            line("10:05", "小安", "七點在捷運站"),
            line("10:06", "", "我帶早餐"),
            early,
            line("10:41", "阿哲", "大家好(emoji)(emoji)"),
            line("10:41", "", "歡迎"),
        ],
    });
    let sources = [
        export.to_string(),
        phone.to_string(),
        mac.to_string(),
        windows.to_string(),
    ];
    let mut orders: Vec<Vec<usize>> = vec![vec![]];
    for next in 0..sources.len() {
        orders = orders
            .iter()
            .flat_map(|order| {
                (0..=order.len()).map(move |at| {
                    let mut order = order.clone();
                    order.insert(at, next);
                    order
                })
            })
            .collect();
    }
    assert_eq!(orders.len(), 24);
    let mut first: Option<Vec<Value>> = None;
    for order in orders {
        let app = TestApp::new(Some(TOKEN), None);
        let mut chat = String::new();
        for &source in &order {
            let body = json!({ "content": sources[source], "chat_title": "週末爬山小隊" });
            let result: Value = parse(app.post("/api/import/txt", body).await).await;
            chat = result["chat_id"].as_str().unwrap().to_string();
        }
        let messages: Vec<Value> =
            parse(app.get(&format!("/api/chats/{chat}/messages")).await).await;
        let shown: Vec<Value> = messages
            .iter()
            .map(|m| {
                let mut readings: Vec<String> = m["readings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        assert!(
                            r["text"].is_null() && r["sender"].is_null(),
                            "{order:?} {m}"
                        );
                        format!("{}{}", r["source"], r["untold"])
                    })
                    .collect();
                readings.sort();
                json!([
                    m["timestamp"],
                    m["sender"]["display_name"],
                    m["type"],
                    m["text"],
                    readings
                ])
            })
            .collect();
        // The eight of the export, and the one only the phone had.
        assert_eq!(shown.len(), 9, "{order:?} {shown:#?}");
        assert_eq!(shown[0][3], "明天要不要去爬山(happy)");
        assert_eq!(shown[1][1], "本人");
        match &first {
            None => first = Some(shown),
            Some(first) => assert_eq!(&shown, first, "{order:?}"),
        }
    }
}

#[tokio::test]
async fn chats_that_share_a_name_are_told_apart() {
    let app = TestApp::new(Some(TOKEN), None);
    let import = async |name: &str, words: [&str; 3]| -> Value {
        let content = format!(
            "[LINE] {name}的聊天記錄\n\n2026/12/20\n10:00\t小安\t{}\n10:01\t阿哲\t{}\n\
             10:02\t小安\t{}\n10:03\t阿哲\t{}那就這樣\n10:04\t小安\t{}沒問題\n",
            words[0], words[1], words[2], words[0], words[1]
        );
        let body = json!({ "content": content });
        parse(app.post("/api/import/txt", body).await).await
    };
    // Every chat whose members have left has the same name in LINE.
    let first = import(
        "沒有成員",
        ["租屋的押金退了嗎", "上週已經退了", "那鑰匙我寄回去"],
    )
    .await;
    let second = import(
        "沒有成員",
        ["同樂會的帳目在這", "還差兩百塊錢", "我明天補給你"],
    )
    .await;
    assert_ne!(first["chat_id"], second["chat_id"]);
    assert_eq!(first["chat_title"], "沒有成員 (小安、阿哲)");
    assert_eq!(second["chat_title"], "沒有成員 (小安、阿哲) (2)");
    assert_eq!(second["appended_count"], 5);
    // Each finds its own again.
    let again = import(
        "沒有成員",
        ["同樂會的帳目在這", "還差兩百塊錢", "我明天補給你"],
    )
    .await;
    assert_eq!(again["chat_id"], second["chat_id"]);
    assert_eq!(again["appended_count"], 0);

    // A chat that had a name while somebody was in it is found by its messages.
    let named = import(
        "春酒籌備",
        ["餐廳訂在車站旁邊", "素食的有三位", "記得跟店家說一聲"],
    )
    .await;
    let left = import(
        "沒有成員",
        ["餐廳訂在車站旁邊", "素食的有三位", "記得跟店家說一聲"],
    )
    .await;
    assert_eq!(left["chat_id"], named["chat_id"]);
    assert_eq!(left["chat_title"], "春酒籌備");
    assert_eq!(left["appended_count"], 0);
}

/// What LINE for a computer wrote into a file ends where that computer has no more.
#[tokio::test]
async fn an_export_of_a_computer_is_not_the_whole_chat() {
    let app = TestApp::new(None, None);
    let import = async |title: &str, content: &str| -> Value {
        let request = json!({ "content": content, "chat_title": title });
        parse(app.post("/api/import/txt", request).await).await
    };
    let computer = import("T1", "2026.10.13 星期二\n13:01 小安 您好\n13:02 阿哲 好").await;
    assert_eq!(computer["coverage"]["whole"], false);
    assert_eq!(computer["coverage"]["ended"], "this_computer");
    let phone = import(
        "T2",
        "[LINE] T2的聊天記錄\n\n2026/10/13（二）\n13:01\t小安\t您好\n13:02\t阿哲\t好",
    )
    .await;
    assert_eq!(phone["coverage"]["whole"], true);
}

/// A run of the LINE app's reader, played by a script that says what the reader says: two
/// readings of one chat, one chat that failed, and the end of the run in the middle of it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_the_reader_is_taken_in_and_one_that_broke_off_is_gone_on_with() {
    use std::os::unix::fs::PermissionsExt;
    let app = TestApp::new(Some(TOKEN), None);
    let folder = app._dir.path();
    let reader = folder.join("reader.sh");
    let script = r#"#!/bin/sh
case "$*" in *version) echo "{\"event\":\"version\",\"version\":\"$(cat HERE/line)\"}"; exit;; esac
echo "$@" >> "HERE/asked"
all="$*"
while [ $# -gt 0 ]; do
  case "$1" in --out) out=$2;; --state) state=$2;; esac
  shift
done
line() { printf '{"date":"2026-03-13",%s}' "$1"; }
chat() {
  printf '{"format":"glb-line-transcript/2","source":"line-mac","method":"%s","title":"T1","reached_start":false,"ended":"time","read_back_to":"2026-03-13","gaps":0,"lines":[%s,%s]}' \
    "$1" "$(line '"time":"21:04","sender":"Alice","text":"see you"')" "$(line '"text":"Alice left","kind":"notice"')" > "$out/$1.json"
  printf '{"event":"chat","kind":"transcript","file":"%s.json","title":"T1","method":"%s"}\n' "$1" "$1"
}
if [ -f HERE/finish ]; then
  cp HERE/t3.json "$out/t3.json"; cp HERE/t3.json "$out/t3-again.json"
  for n in 1 2 3; do [ -f HERE/thumb-$n ] && cp HERE/thumb-$n "$out/t3-thumb-$n.jpg"; done
  for n in 1 2 3; do [ -f HERE/k$n.jpg ] && cp HERE/k$n.jpg "$out/k$n.jpg"; done
  [ -f HERE/keepsakes.json ] && cp HERE/keepsakes.json "$out/keepsakes.json"
  printf '{"format":"glb-line-thumbnails/1","files":[{"file":"t3-thumb-1.jpg","of_message":true},{"file":"t3-thumb-2.jpg","of_message":false,"mark":"m2"},{"file":"t3-thumb-3.jpg","of_message":false}]}' > "$out/thumbnails.json"
  echo known > "$state"
  cat HERE/finish; exit 0
fi
case "$all" in *"--chat T3"*)
  cp HERE/t3.json "$out/t3.json"
  echo '{"event":"chat","kind":"transcript","file":"t3.json","title":"T3","method":"screen"}'
  exit;; esac
echo '{"event":"started","method":"screen+picture"}'
if [ -f "$state" ]; then
  echo '{"event":"finished","chats":0,"left_unread":2,"line_is_full":true}'
  exit 0
fi
chat tree
chat picture
echo '{"event":"chat_failed","title":"T2","text":"its background","method":"picture"}'
echo known > "$state"
echo 'Error: the device is gone' >&2
exit 1
"#
    .replace("HERE", &folder.to_string_lossy());
    std::fs::write(folder.join("line"), "26.7.0").unwrap();
    std::fs::write(&reader, script).unwrap();
    std::fs::set_permissions(&reader, std::fs::Permissions::from_mode(0o700)).unwrap();
    // SAFETY: no other test of this program starts a reader or reads this name.
    unsafe { std::env::set_var("GLB_LINE_READER", &reader) };

    let mut config = serde_json::to_value(app.collector.status().config).unwrap();
    config["line_app_methods"] = json!(["screen", "picture"]);
    config["line_app_recognizer"] = json!("http://127.0.0.1:8097");
    config["sources"] = json!(["line_app"]);
    let saved = app.post("/api/collector/config", config).await;
    assert_eq!(saved.status(), StatusCode::OK);

    let run_with = async |request: Value| {
        let resp = app.post("/api/line-app/sync", request).await;
        assert!(resp.status().is_success());
        for _ in 0..200 {
            let status: Value = parse(app.get("/api/line-app/status").await).await;
            if status["running"] == false {
                return status["run"].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the run does not end");
    };
    let run = async || run_with(json!({})).await;
    let first = run().await;
    assert_eq!(first["error"], "the device is gone");
    assert_eq!(
        (&first["chats"], &first["failed_chats"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(first["chats_not_read"], 1);
    // Two readings of the same two lines are two messages.
    assert_eq!(first["messages_added"], 2);
    // The chat that failed can be chosen about as well, though the backup does not have it.
    let known: Vec<Value> = parse(app.get("/api/collector/chats").await).await;
    let titles: Vec<&str> = known.iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["T1", "T2"]);

    // To read no chat is not to read every one.
    let config = app.collector.status().config;
    let mut none = serde_json::to_value(&config).unwrap();
    none["select_all_chats"] = json!(false);
    app.post("/api/collector/config", none).await;
    let refused = app.post("/api/line-app/sync", json!({})).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let config = serde_json::to_value(&config).unwrap();
    app.post("/api/collector/config", config).await;

    // What was handed over before the run broke off stays known.
    let second = run().await;
    assert_eq!(second["error"], Value::Null);
    assert_eq!(second["chats_unread"], 2);
    assert_eq!(second["line_was_full"], true);
    let asked = std::fs::read_to_string(folder.join("asked")).unwrap();
    assert_eq!(asked.lines().count(), 2);
    assert!(asked.contains("--method screen,picture --ocr http://127.0.0.1:8097"));
    assert_eq!(second["version_check"], Value::Null);

    // LINE is updated. A short chat that is there already is read first and compared.
    let said = ["到了嗎", "再五分鐘", "我在出口等", "看到你了", "好", "走吧"];
    let mut export = "[LINE] T3的聊天記錄\n\n2026/12/20\n".to_string();
    let mut lines = Vec::new();
    for (at, text) in said.iter().enumerate() {
        let sender = ["小安", "阿哲"][at % 2];
        export += &format!("10:0{at}\t{sender}\t{text}\n");
        lines.push(json!({ "date": "2026-12-20", "time": format!("10:0{at}"), "sender": sender, "text": text }));
    }
    let imported = app
        .post("/api/import/txt", json!({ "content": export }))
        .await;
    assert_eq!(imported.status(), StatusCode::OK);

    // A kept picture of the screen is shown by the path its message has.
    let imported: Value = parse(imported).await;
    let id = imported["chat_id"].as_str().unwrap();
    let kept = folder.join("backup/chats").join(id).join("screens/run");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("look-1.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let shown = app
        .get(&format!("/api/chats/{id}/media/screens/run/look-1.png"))
        .await;
    assert_eq!(shown.status(), StatusCode::OK);
    assert_eq!(shown.headers()["content-type"], "image/png");

    let try_out = |version: &str, lines: &[Value]| {
        let transcript = json!({
            "format": "glb-line-transcript/2", "source": "line-mac", "title": "T3", "lines": lines,
        });
        std::fs::write(folder.join("t3.json"), transcript.to_string()).unwrap();
        std::fs::write(folder.join("line"), version).unwrap();
        std::fs::write(folder.join("asked"), "").unwrap();
    };
    let runs = || {
        let asked = std::fs::read_to_string(folder.join("asked")).unwrap();
        asked.lines().count()
    };
    let versions = folder.join("line-app-versions.json");
    std::fs::write(&versions, r#"{"computer":"26.7.0"}"#).unwrap();
    try_out("26.8.0", &lines);
    let updated = run().await;
    assert_eq!(updated["version_check"]["outcome"], "passed");
    assert_eq!(updated["error"], Value::Null);
    assert_eq!(runs(), 2);

    // The next one shows senders one row too low, and every second message not at all.
    let mut wrong: Vec<Value> = lines.iter().step_by(2).cloned().collect();
    wrong[1]["sender"] = json!("阿哲");
    wrong[1]["text"] = json!("走吧");
    try_out("26.9.0", &wrong);
    let updated = run().await;
    assert_eq!(updated["version_check"]["outcome"], "failed");
    assert_eq!(updated["version_check"]["before"], "26.8.0");
    assert!(updated["error"].as_str().unwrap().contains("26.9.0"));
    assert_eq!((runs(), &updated["messages_added"]), (1, &json!(0)));
    let messages: Vec<Value> = parse(app.get("/api/chats").await).await;
    assert!(messages.iter().any(|chat| chat["message_count"] == 6));

    // The user wants it anyway.
    let anyway = run_with(json!({ "unchecked": true })).await;
    assert_eq!(anyway["error"], Value::Null);
    assert_eq!(anyway["version_check"], Value::Null);

    // A chat that shows no last message is not opened, so that there is nothing to compare: the
    // backup goes on.
    let silent = r#"{"event":"finished","chats":0,"nothing_shown":1}"#;
    std::fs::write(folder.join("finish"), silent).unwrap();
    std::fs::write(folder.join("line"), "26.9.1").unwrap();
    let updated = run().await;
    assert_eq!(updated["version_check"]["outcome"], "not_compared");
    assert_eq!(updated["error"], Value::Null);

    // How far each chat is read back is for the reader to know, by its file.
    let since = |lines: &[Value]| {
        json!({
            "format": "glb-line-transcript/2", "source": "line-mac", "title": "T3",
            "ended": "since", "reached_start": false, "read_back_to": "2026-12-20", "lines": lines,
        })
        .to_string()
    };
    let chat = |file: &str| {
        format!(r#"{{"event":"chat","kind":"transcript","file":"{file}.json","title":"T3"}}"#)
    };
    // One chat handed over twice in a run is stored once.
    let finished = format!(
        "{}\n{}\n{}\n",
        chat("t3"),
        chat("t3-again"),
        r#"{"event":"finished","chats":2,"not_reached":1,"not_told_apart":2,"not_joined":1,"nothing_shown":2,"whole_list":false}"#
    );
    std::fs::write(folder.join("finish"), finished).unwrap();
    let t3 = async || -> u64 {
        let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
        let chat = chats.iter().find(|chat| chat["title"] == "T3");
        chat.map_or(0, |chat| chat["message_count"].as_u64().unwrap())
    };
    let mut more = lines.clone();
    more.push(json!({ "date": "2026-12-20", "time": "10:09", "sender": "小安", "text": "到家了" }));
    std::fs::write(folder.join("t3.json"), since(&more[2..])).unwrap();
    std::fs::write(folder.join("asked"), "").unwrap();
    let known = folder.join("line-app-known.json");
    let next = run_with(json!({ "unchecked": true })).await;
    assert_eq!(next["error"], Value::Null);
    assert_eq!((&next["messages_added"], t3().await), (&json!(1), 7));
    assert_eq!(next["chats_not_reached"], 3);
    assert_eq!(next["chats_silent"], 2);
    let asked = std::fs::read_to_string(folder.join("asked")).unwrap();
    assert!(
        asked.contains("--state") && !asked.contains("--days"),
        "{asked}"
    );
    assert!(known.exists());
    // It has a beginning by the export it was imported from, and stays whole.
    let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
    let of_t3 = chats.iter().find(|chat| chat["title"] == "T3").unwrap();
    assert_eq!(of_t3["coverage"]["whole"], true, "{}", of_t3["coverage"]);

    // LINE has thumbnails of T3 as files: those of no message that was read go into an album,
    // once, and stay when the device has them no more. Of a chat that did not come in they
    // are not taken.
    for n in 1..=3u8 {
        let picture = [b"\xff\xd8\xff".as_slice(), &[n; 9]].concat();
        std::fs::write(folder.join(format!("thumb-{n}")), picture).unwrap();
    }
    let thumbnails = |of: &str| {
        format!(
            r#"{{"event":"thumbnails","file":"thumbnails.json","transcript":"{of}.json","title":"T3"}}"#
        )
    };
    let finished =
        r#"{"event":"finished","chats":1,"thumbnail_folders":4,"thumbnail_folders_left_out":3}"#;
    for (of, gone, added, items) in [
        ("t9", None, 0, 0),
        ("t3", None, 2, 2),
        ("t3", None, 0, 2),
        ("t3", Some(2), 0, 2),
    ] {
        if let Some(gone) = gone {
            std::fs::remove_file(folder.join(format!("thumb-{gone}"))).unwrap();
        }
        let said = format!("{}\n{}\n{finished}\n", chat("t3"), thumbnails(of));
        std::fs::write(folder.join("finish"), said).unwrap();
        let run = run_with(json!({ "unchecked": true })).await;
        assert_eq!(run["error"], Value::Null);
        assert_eq!(
            (&run["files_added"], &run["failed_chats"]),
            (&json!(added), &json!(0))
        );
        let kept: Value = parse(app.get(&format!("/api/chats/{id}/keepsakes")).await).await;
        let here = kept["albums"].as_array().unwrap().iter();
        let here: usize = here.map(|a| a["items"].as_array().unwrap().len()).sum();
        assert_eq!(here, items);
        // The reader is told which of them it need not bring again.
        let marks = std::fs::read_to_string(known.with_extension("taken"));
        assert_eq!(marks.is_ok_and(|marks| marks.contains("m2\n")), items > 0);
    }
    // Its albums and notes come after it. What went in is told to the reader, and what LINE has
    // no more stays.
    let photo = |n: u8| [b"\xff\xd8\xff".as_slice(), &[n; 9]].concat();
    let album = |files: &[&str], all: bool, mark: &str| {
        let album = json!({ "name": "Trip", "told": 2, "all": all, "files": files, "mark": mark });
        json!({ "format": "glb-line-keepsakes/1", "album": album })
    };
    let note = |text: &str, mark: &str| {
        let at = "2026-03-13T21:10:00+08:00";
        let comments = json!([{ "author": "Bob", "at": at, "text": "nice" }]);
        let note = json!({
            "author": "Alice", "at": at, "text": text, "files": ["k3.jpg"],
            "comments": comments, "mark": mark,
        });
        json!({ "format": "glb-line-keepsakes/1", "notes": [note], "mark": "shelf" })
    };
    let marks = known.with_extension("taken");
    for (event, told, files, gone, mark) in [
        (
            "album",
            album(&["k1.jpg", "k2.jpg"], true, "a1"),
            2,
            0,
            "a1\n",
        ),
        // A file that is missing: nothing is taken for gone, and the album is read again.
        ("album", album(&["k1.jpg", "k9.jpg"], true, "a2"), 1, 0, ""),
        ("album", album(&["k1.jpg"], true, "a3"), 1, 1, "a3\n"),
        ("notes", note("first", "n1"), 1, 1, "n1\nshelf\n"),
        ("notes", note("second", ""), 1, 1, "shelf\n"),
    ] {
        for n in 1..=3u8 {
            std::fs::write(folder.join(format!("k{n}.jpg")), photo(n)).unwrap();
        }
        std::fs::write(folder.join("keepsakes.json"), told.to_string()).unwrap();
        let before = std::fs::read_to_string(&marks).unwrap();
        let of_it = json!({
            "event": event, "file": "keepsakes.json", "transcript": "t3.json", "title": "T3",
        });
        let said = format!("{}\n{of_it}\n{finished}\n", chat("t3"));
        std::fs::write(folder.join("finish"), said).unwrap();
        let run = run_with(json!({ "unchecked": true })).await;
        assert_eq!(
            (&run["error"], &run["files_added"]),
            (&Value::Null, &json!(files))
        );
        let after = std::fs::read_to_string(&marks).unwrap();
        assert_eq!(after.strip_prefix(&before), Some(mark));
        let kept: Value = parse(app.get(&format!("/api/chats/{id}/keepsakes")).await).await;
        let albums = kept["albums"].as_array().unwrap();
        let trip = albums.iter().find(|album| album["name"] == "Trip").unwrap();
        let items = trip["items"].as_array().unwrap();
        let no_more = items.iter().filter(|item| !item["gone_since"].is_null());
        assert_eq!((items.len(), no_more.count()), (2, gone), "{trip}");
    }
    let kept: Value = parse(app.get(&format!("/api/chats/{id}/keepsakes")).await).await;
    let notes = kept["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["text"], "second");
    assert_eq!(notes[0]["earlier_texts"], json!(["first"]));
    assert_eq!(notes[0]["items"].as_array().unwrap().len(), 1);
    assert_eq!(notes[0]["comments"][0]["author"], "Bob");

    let finished = format!("{}\n{}\n", chat("t3"), r#"{"event":"finished","chats":1}"#);
    std::fs::write(folder.join("finish"), finished).unwrap();

    let remove = async |id: &str| {
        let uri = format!("/api/chats/{id}");
        let gone = app
            .send("DELETE", &uri, &[("X-GLB-Token", TOKEN)], None)
            .await;
        assert!(gone.status().is_success());
    };
    // The chat was removed here: its newest days alone are not the chat, so that the next run
    // has to read all of it again.
    remove(id).await;
    let next = run_with(json!({ "unchecked": true })).await;
    assert_eq!((next["error"].clone(), t3().await), (Value::Null, 5));
    assert!(!known.exists());
    // A limit of days that the user gave says nothing of the kind.
    let chats: Vec<Value> = parse(app.get("/api/chats").await).await;
    let of_t3 = chats.iter().find(|chat| chat["title"] == "T3").unwrap();
    remove(of_t3["chat_id"].as_str().unwrap()).await;
    run_with(json!({ "unchecked": true, "days": 1 })).await;
    assert!(known.exists());

    // Another folder for the backup has nothing of what was read.
    let elsewhere = folder.join("elsewhere");
    let moved = app
        .post("/api/system/backup-dir", json!({ "backup_dir": elsewhere }))
        .await;
    assert_eq!(moved.status(), StatusCode::OK);
    assert!(!known.exists() && !known.with_extension("taken").exists());
}

#[tokio::test]
async fn an_album_is_brought_in_file_by_file_and_served_encrypted_too() {
    let app = TestApp::new(Some(TOKEN), None);
    let chat_id = app.import("2026.12.24 星期四\n10:30 王小明 哈囉\n").await;
    let uri = format!("/api/chats/{chat_id}/keepsakes");
    let kept: Value = parse(app.get(&uri).await).await;
    assert_eq!(kept, json!({ "albums": [], "notes": [] }));

    let add = |name: &str, filename: &str, data: &[u8]| json!({ "name": name, "filename": filename, "data_base64": BASE64.encode(data) });
    let albums = format!("{uri}/albums");
    let picture = b"\x89PNG\r\n\x1a\n0123456789";
    let clip = b"\x00\x00\x00\x18ftypmp420123456789";
    for (filename, data, added, items) in [
        ("1.png", picture.as_slice(), true, 1),
        ("2.mp4", clip.as_slice(), true, 2),
        ("again.png", picture.as_slice(), false, 2),
    ] {
        let resp = app.post(&albums, add("旅行", filename, data)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let done: Value = parse(resp).await;
        assert_eq!(
            (&done["added"], &done["items"]),
            (&json!(added), &json!(items))
        );
    }

    for (name, filename, data, told) in [
        (" ", "1.png", picture.as_slice(), "相簿名稱"),
        ("旅行", "a.html", b"<h1>".as_slice(), "不是照片或影片"),
        ("旅行", "a.png", b"".as_slice(), "空的檔案"),
    ] {
        let resp = app.post(&albums, add(name, filename, data)).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let error: Value = parse(resp).await;
        assert!(error["error"].as_str().unwrap().contains(told), "{error}");
    }
    let resp = app.get("/api/chats/missing/keepsakes").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let missing = "/api/chats/missing/keepsakes/albums";
    let resp = app.post(missing, add("旅行", "1.png", picture)).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let kept: Value = parse(app.get(&uri).await).await;
    assert_eq!(kept["albums"].as_array().unwrap().len(), 1);
    let path_of = |n: usize| {
        let path = kept["albums"][0]["items"][n]["path"].as_str().unwrap();
        format!("/api/chats/{chat_id}/{path}")
    };
    for encrypted in [false, true] {
        if encrypted {
            let body = json!({ "password": "correct horse battery" });
            let resp = app.post("/api/encryption/enable", body).await;
            assert_eq!(resp.status(), StatusCode::OK);
        }
        let resp = app.get(&path_of(0)).await;
        assert_eq!(resp.headers()["content-type"], "image/png");
        assert_eq!(bytes(resp).await, picture.as_slice());
        let headers = [("X-GLB-Token", TOKEN), ("Range", "bytes=12-14")];
        let resp = app.send("GET", &path_of(1), &headers, None).await;
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(bytes(resp).await, "012");
        assert_eq!(parse::<Value>(app.get(&uri).await).await, kept);
    }
}

/// Nobody is signed in to the Chrome extension.
#[tokio::test]
async fn the_chats_to_back_up_can_be_chosen_with_the_line_app_alone() {
    let app = TestApp::new(Some(TOKEN), None);
    app.import("[LINE] 與專案群組的聊天\n\n2026/12/20\n10:00\tAmy\t早\n")
        .await;
    let listed = async || -> Vec<Value> { parse(app.get("/api/collector/chats").await).await };
    assert!(listed().await.is_empty());

    let mut config = serde_json::to_value(app.collector.status().config).unwrap();
    config["sources"] = json!(["line_app"]);
    config["excluded_chat_titles"] = json!(["專案群組", "還沒備份過"]);
    app.post("/api/collector/config", config).await;
    let chats = listed().await;
    let told: Vec<(&str, bool)> = chats
        .iter()
        .map(|c| (c["title"].as_str().unwrap(), c["selected"] == true))
        .collect();
    assert_eq!(told, [("專案群組", false), ("還沒備份過", false)]);
    assert_eq!(chats[0]["date_label"], "2026/12/20");
}

#[tokio::test]
async fn notes_have_a_search_of_their_own_and_albums_are_counted() {
    let app = TestApp::new(Some(TOKEN), None);
    let id = app
        .import("[LINE] 與專案群組的聊天\n\n2026/12/20\n10:00\tAmy\t早\n")
        .await;
    let png = BASE64.encode(b"\x89PNG\r\n\x1a\n");
    let photo = json!({ "name": "旅行", "filename": "1.png", "data_base64": png });
    let uri = format!("/api/chats/{id}/keepsakes/albums");
    assert_eq!(app.post(&uri, photo).await.status(), StatusCode::OK);
    let status: Value = parse(app.get("/api/status").await).await;
    assert_eq!(
        status["kept"],
        json!({ "albums": 1, "album_items": 1, "notes": 0 })
    );

    let note = json!({
        "id": "n1", "author": "Amy", "at": "2026-12-20T10:05:00+08:00", "text": "Rent is due",
        "whole": true, "read_at": "2026-12-21T10:00:00+08:00",
    });
    let path = app
        ._dir
        .path()
        .join("backup/chats")
        .join(&id)
        .join("keepsakes.json");
    std::fs::write(path, json!({ "albums": [], "notes": [note] }).to_string()).unwrap();
    let hits: Vec<Value> = parse(app.get("/api/search/notes?q=rent").await).await;
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (&hits[0]["note_id"], &hits[0]["chat_title"]),
        (&json!("n1"), &json!("專案群組"))
    );
    let hits: Vec<Value> = parse(app.get("/api/search?q=rent").await).await;
    assert!(hits.is_empty());
}

/// The app for phones: no other app of the phone may get at anything, and what the reader left is
/// in the backup once it was handed over, with its pictures.
#[tokio::test]
async fn a_chat_read_on_the_phone_goes_into_the_backup() {
    let app = TestApp::new(Some(TOKEN), None);
    let inbox = app._dir.path().join("inbox");
    for path in [
        "/api/chats",
        "/api/chats/x/messages",
        "/api/chats/x/media/media/a.jpg",
        "/api/avatars/x",
        "/api/media",
        "/api/search?q=a",
        "/api/chats/x/export/zip",
        "/api/capabilities",
        "/api/status",
        "/metrics",
    ] {
        let answer = app.send("GET", path, &[], None).await;
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    let transcript = json!({
        "format": "glb-line-transcript/2", "source": "line-android-app", "title": "Book club",
        "reached_start": true, "ended": "beginning", "gaps": 0,
        "lines": [
            {"date": "2026-12-20", "time": "10:01", "sender": "Alice", "text": "hello"},
            {"date": "2026-12-20", "time": "10:02", "sender": "", "text": "[照片]",
             "kind": "photo", "media": {"file": "p1.png", "kind": "photo", "preview": true}},
        ],
    });
    std::fs::write(inbox.join("c1.json"), transcript.to_string()).unwrap();
    std::fs::write(inbox.join("p1.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
    let body = || Some(json!({"file": "c1.json", "utc_offset": 480}));
    let answer = app.send("POST", "/api/phone/take", &[], body()).await;
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    let token = [("x-glb-token", TOKEN)];
    let answer = app.send("POST", "/api/phone/take", &token, body()).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    let taken: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        (&taken["messages"], &taken["files"]),
        (&json!(2), &json!(1))
    );
    // The pages of the app are at an address of their own. (What was taken in is gone.)
    std::fs::write(inbox.join("c1.json"), transcript.to_string()).unwrap();
    std::fs::write(inbox.join("p1.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
    let from = |origin: &'static str| [("x-glb-token", TOKEN), ("origin", origin)];
    let pages = from("http://phone.localhost");
    let answer = app.send("POST", "/api/phone/take", &pages, body()).await;
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(
        answer.headers()["access-control-allow-origin"],
        "http://phone.localhost"
    );
    let other = from("http://phone.localhost.example.com");
    let answer = app.send("POST", "/api/phone/take", &other, body()).await;
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    // Nothing outside the folder is taken.
    let outside = Some(json!({"file": "../index.db"}));
    let answer = app.send("POST", "/api/phone/take", &token, outside).await;
    assert!(!answer.status().is_success());
}
