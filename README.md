# Glacier LINE Backuper（GLB）

開源、免費、100% 本機優先的 **LINE 聊天記錄與原始媒體持續備份系統**（Rust 核心 + Tauri v2 桌面外殼 + 雙版本共享 React 網頁介面）。

- 總體專案規劃：[glacier-line-backuper.md](glacier-line-backuper.md)
- 大眾版細部規劃：[glb-desktop.md](glb-desktop.md)
- 專業版 Docker 部署說明：[apps/server/README.md](apps/server/README.md)
- M0 技術驗證紀錄：[docs/m0-verification.md](docs/m0-verification.md)

## 核心特色

- **完全無視窗背景自動備份（採集器 A）**：自動佈建官方 Chrome for Testing 與官方 LINE 擴充功能，以 `--headless=new` 零視窗模式於本機增量備份新訊息、原圖、貼圖與檔案附件；支援跨重開 Cookie 持久化免重新掃碼、睡眠喚醒補抓與向上翻頁回溯。
- **跨平台 `.txt` 歷史匯入（採集器 D）**：支援 iOS、Android、macOS 與 Windows 版 LINE 匯出的 `.txt`，透過 **Anchor Alignment + 容錯 LCS** 自動對齊去重。
- **官方帳號 Bot 即時 Webhook（採集器 C，專業版）**：支援 LINE Messaging API `HMAC-SHA256` 簽章驗證與媒體原檔即時下載。
- **開放正本格式，零綁架**：`chats/<chat_id>/messages.jsonl` + `chat.json` + `media/YYYY/MM/` 為唯一正本；SQLite FTS5 `trigram` 資料庫僅作為可隨時一鍵重建的中日泰英全文搜尋索引，亦支援單一聊天室匯出為**獨立離線 HTML**。
- **一套核心、雙版本 100% 共用前端**：
  - **大眾版（`apps/desktop`）**：macOS / Windows 常駐選單列／系統匣程式（四色狀態指示、快速暫停選單、開機自啟、首次設定精靈、原生資料夾選擇器、自動更新檢查）。
  - **專業版（`crates/glb-server` + `apps/server`）**：基於 `jlesage/docker-baseimage-gui` 的 24 小時 Docker 容器，支援 `GLB_AUTH_PASSWORD` 登入保護、Telegram / Webhook 異常告警與 Prometheus `/metrics`。

## 專案結構

```text
glacier-line-backuper/
├── crates/
│   ├── glb-model/             # 共用資料模型與 JSONL 儲存格式定義
│   ├── glb-dedup/             # 對齊追加法（Anchor Alignment + LCS 容錯去重、TXT 補回較早歷史與登出缺口）
│   ├── glb-collector-txt/     # 跨平台 LINE .txt 聊天記錄解析器
│   ├── glb-collector-chrome/  # Chrome for Testing + LINE 擴充功能佈建、登入／排程／同步流程；頁面腳本在 src/js/
│   ├── glb-collector-bot/     # 官方帳號 Messaging API Webhook 採集器（採集器 C）
│   ├── glb-store/             # JSONL 正本原子寫入、資料夾切換、SQLite FTS5 trigram 索引（可自動重建）、HTML / ZIP 匯出
│   ├── glb-api/               # 共用 axum HTTP API（Token、DNS rebinding 與跨站請求防護、媒體 Range 串流、/metrics）
│   ├── glb-server/            # 專業版獨立 HTTP 伺服器與 Telegram / Webhook 告警器
│   └── glb-poc/               # M0 技術驗證 CLI
├── apps/
│   ├── desktop/               # 大眾版 Tauri v2 桌面程式（四色系統匣、對話框、自啟、更新器）
│   └── server/                # 專業版 Dockerfile（jlesage GUI base）與 docker-compose.yml
├── rules/
│   └── chrome-ext.json        # 可獨立熱更新之 LINE 擴充功能 DOM 選擇器規則包
└── web/                       # 大眾版與專業版 100% 共用的 React + TypeScript 網頁介面（繁中/英/日/泰、明暗主題）
```

## 快速啟動

### 1. 建置共享前端介面

```bash
cd web
npm install
npm run build
cd ..
```

### 2. 啟動大眾版桌面程式（Tauri v2）

```bash
cargo build -p glb-desktop
./target/debug/glb-desktop
```

- 備份正本預設存放於 `~/Documents/GLB/`（可於設定精靈或「設定」頁面隨時透過原生對話框切換至外接硬碟或任意本機資料夾）。
- 關閉視窗後會自動最小化常駐於選單列／系統匣。

### 3. 啟動專業版伺服器（本機或 Docker）

```bash
# 本機直接執行
GLB_AUTH_PASSWORD=my-secret cargo run -p glb-server

# 或使用 Docker Compose 24 小時常駐
cd apps/server && docker compose up -d --build
```

### 4. 執行全工作區單元與整合測試

```bash
cargo test --workspace
```

頁面腳本（`crates/glb-collector-chrome/src/js/`）另有一個需要真實瀏覽器的測試，對仿製的 LINE 頁面執行，不需登入：

```bash
GLB_TEST_CHROME="/path/to/Google Chrome for Testing" cargo test -p glb-collector-chrome -- --ignored
```

### 已知限制

- LINE 擴充功能的畫面不提供聊天室 ID，因此以**標題**辨識聊天室；同名聊天室無法區分，只會備份列表中的第一個。
- 每次同步最多向上回溯數頁。離線太久而無法與既有歷史銜接時，請在手機匯出 `.txt` 後匯入，缺少的訊息會補進正確位置。
