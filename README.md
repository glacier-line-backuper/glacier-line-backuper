# Glacier LINE Backuper（GLB）

開源、免費、可自架的 LINE 聊天記錄持續備份與檢視系統（Rust 核心 + Tauri v2 桌面外殼 + React 網頁介面）。

- 總體專案規劃：[glacier-line-backuper.md](glacier-line-backuper.md)
- 大眾版細部規劃：[glb-desktop.md](glb-desktop.md)
- M0 技術驗證指南：[docs/m0-verification.md](docs/m0-verification.md)

## 專案結構

```text
glacier-line-backuper/
├── crates/
│   ├── glb-model/             # 共用資料模型與 JSONL 儲存格式定義
│   ├── glb-dedup/             # 對齊追加法（Anchor Alignment + LCS 容錯去重）
│   ├── glb-collector-txt/     # 跨平台 LINE .txt 聊天記錄解析器（macOS / Windows / iOS / Android）
│   ├── glb-collector-chrome/  # Chrome for Testing + LINE 擴充功能自動佈建與 CDP 控制
│   ├── glb-store/             # JSONL 正本讀寫、SQLite FTS5 trigram 中文搜尋索引、靜態 HTML 匯出器
│   ├── glb-api/               # 共用 axum HTTP API（含隨機 Token 與 DNS rebinding 防護）
│   ├── glb-server/            # 專業版 / 瀏覽器獨立 HTTP 伺服器啟動器
│   └── glb-poc/               # M0 技術驗證互動式 CLI
├── apps/
│   └── desktop/               # 大眾版 Tauri v2 桌面程式（系統匣常駐、內嵌本機 glb-api）
└── web/                       # 大眾版與專業版 100% 共用的 React + TypeScript 網頁介面
```

## 快速啟動

### 1. 建置前端介面

```bash
cd web
npm install
npm run build
cd ..
```

### 2. 啟動大眾版桌面程式（Tauri v2）

```bash
cargo run -p glb-desktop
```

- 備份正本預設存放於：`~/Documents/GLB/`（Windows 為 `Documents\GLB\`）
- 關閉視窗後會最小化常駐於選單列 / 系統匣，可從圖示選單重新開啟或結束。

### 3. 啟動獨立網頁伺服器模式（專業版原型 / 瀏覽器檢視）

```bash
cargo run -p glb-server
```

啟動後以瀏覽器開啟 `http://127.0.0.1:8080`。

### 4. 執行全專案單元測試

```bash
cargo test --workspace
```
