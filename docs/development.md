# 開發與建置

## 專案結構

```text
glacier-line-backuper/
├── crates/
│   ├── glb-model/             共用資料模型與 JSONL 格式
│   ├── glb-dedup/             對齊合併（錨點對齊＋容錯 LCS）
│   ├── glb-collector-txt/     LINE .txt 聊天記錄解析
│   ├── glb-collector-chrome/  Chrome for Testing 與 LINE 擴充功能的佈建、登入、排程、同步；頁面腳本在 src/js/
│   ├── glb-collector-bot/     官方帳號 Messaging API Webhook
│   ├── glb-store/             正本讀寫、索引、垃圾桶、冷儲存、加密、匯出
│   ├── glb-mcp/               本機 MCP Server
│   ├── glb-api/               共用 HTTP API（axum）與封存上傳
│   ├── glb-line-reader/       讀取 LINE 應用程式的獨立程式（Windows、macOS、Android）
│   ├── glb-server/            伺服器版主程式與告警
│   └── glb-poc/               早期技術驗證用 CLI
├── apps/
│   ├── desktop/               桌面版（Tauri v2）
│   ├── android/               不需要電腦的 Android App（Java，內含伺服器版與介面）
│   └── server/                伺服器版 Dockerfile、docker-compose 與 NAS 範本
├── deploy/android/            在 Docker 裡執行 Android 的映像檔（供讀取程式使用）
├── deploy/ocr/                文字辨識服務的映像檔（供讀取程式使用，實驗）
├── rules/chrome-ext.json      LINE 擴充功能的選擇器規則包
├── web/                       共用的 React + TypeScript 介面（含展示版）
├── site/                      官方網站（靜態頁面）
├── scripts/                   版本檢查、截圖等工具
└── docs/                      文件與截圖
```

## 需要的工具

- Rust（stable，edition 2024）
- Node.js 22 以上
- 桌面版另需 [Tauri v2 的系統相依套件](https://v2.tauri.app/start/prerequisites/)

## 建置

```bash
# 1. 介面
cd web && npm install && npm run build && cd ..

# 2a. 桌面版
cargo build -p glb-desktop
./target/debug/glb-desktop

# 2b. 伺服器版（本機直接執行）
GLB_AUTH_PASSWORD=<至少 8 碼的密碼> cargo run -p glb-server

# 2c. 伺服器版（Docker）
cd apps/server && cp .env.example .env   # 填入密碼
docker compose up -d --build
```

### 讀取 LINE 應用程式的程式

```bash
cargo build --release -p glb-line-reader
```

安裝檔與伺服器映像檔都內含這支程式：發布流程用 `scripts/build-reader.sh` 把它建到 `apps/desktop/binaries/`，再以 `--config tauri.reader.conf.json` 讓 Tauri 把它放進安裝檔（平常的開發建置不需要它，所以這段設定獨立成一個檔）；`scripts/bundle-macos-app.sh` 與伺服器版的 Dockerfile 也會一併建置。自己建置時，把 `target/release/glb-line-reader` 放在桌面版或伺服器版執行檔旁邊，或以 `GLB_LINE_READER` 指定路徑。它也能單獨執行：`glb-line-reader sync --out <資料夾>` 會把讀到的聊天寫進資料夾，並在標準輸出逐行回報 JSON 事件；加上 `--android` 讀取以 `adb` 連接的裝置，`--method` 選擇讀取方式。`probe`、`chats` 等子指令用來診斷，輸出的文字預設會遮蔽。指令列的用法見[讀取程式](line-reader.md)，各平台的狀態見[從 LINE 應用程式備份](line-app.md#測試到什麼程度)。

Windows 版可以在 Linux 上交叉編譯（`x86_64-pc-windows-gnu`，需要 MinGW-w64）。

### Android App

[在手機上備份](phone-app.md)的 App 在 `apps/android/`，不需要 Android SDK 或 Gradle。它由三個部分組成：讀取畫面的 Java 程式、`web/dist`，以及替手機建置的 `glb-server`（放在 `lib/<abi>/libglbserver.so`，由 App 啟動）。

```bash
cd web && npm run build && cd ../apps/android
ANDROID_NDK=<NDK 資料夾> ./server.sh arm64-v8a      # 手機；模擬器用 x86_64
R8_JAR=<r8.jar> KEY=<私鑰> CERT=<憑證> ./build.sh arm64-v8a=<上一步印出的路徑>
./test.sh                                          # 讀取程式的測試，不需要裝置
```

- 需要 JDK 17 以上、Python 3 與 `cryptography`、Android 命令列工具裡的 `r8.jar`、Android NDK，以及 Rust 的目標 `aarch64-linux-android`。
- 沒有 NDK 時，`./server.sh x86_64 linux` 可以在 Linux 上用 GCC 建出只供模擬器使用的版本。它查不到網路上的主機名稱，所以更新檢查等連網功能不能用。
- 專案裡沒有簽署用的金鑰。`TEST=1` 建出來的版本可以用 `run-as` 查看內部資料，不可以散布。試用時不想讀完整個聊天，可以在它的 `files/days.txt` 寫一個數字，第一次就只讀最近幾天。

伺服器版的環境變數（`GLB_BIND`、`GLB_BACKUP_DIR`、`GLB_INDEX_PATH`、`GLB_COLLECTOR_DIR`、`GLB_WEB_DIR` 等）見 `crates/glb-server/src/main.rs` 與 [伺服器版說明](../apps/server/README.md)。

## 測試與檢查

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cd web && npx tsc -b && npm run build
```

頁面腳本另有一個需要真實瀏覽器的測試，對仿製的 LINE 頁面執行，不需登入：

```bash
GLB_TEST_CHROME="/path/to/Google Chrome for Testing" cargo test -p glb-collector-chrome -- --ignored
```

## 展示版與截圖

展示版是同一套介面加上假的後端（`web/src/demo/`），內含四種語言的虛構聊天，不需要伺服器。

```bash
cd web && npm run build:demo      # 輸出到 web/dist-demo
cd .. && CHROME="/path/to/chrome" node scripts/screenshots.mjs   # 重新產生 docs/screenshots/
```

網址加上 `?lang=zh|en|ja|th` 可指定語言。官方網站（`site/`）與展示版由 `.github/workflows/pages.yml` 發布到 GitHub Pages；儲存庫的 Pages 來源需設定為「GitHub Actions」。

## 發布流程

1. 更新版本號，四處必須一致：`Cargo.toml`（`[workspace.package]`）、`apps/desktop/tauri.conf.json`、`web/package.json`、`web/package-lock.json`；然後執行 `cargo update --workspace --offline` 更新 `Cargo.lock`。
2. 把 `CHANGELOG.md` 的「未發布」改成版本號。
3. `./scripts/check-version.sh v<版本>` 確認一致，並跑完上面的檢查。
4. 提交、推送，打上 `v<版本>` 標籤並推送。

標籤會觸發 `.github/workflows/release.yml`：先驗證版本與測試，再建置 macOS（universal）與 Windows 安裝檔、產生更新用的 `latest.json`、發布 GitHub Release，並把伺服器版映像檔推送到 GHCR。版本號帶有連字號（例如 `0.2.0-1`）時會標記為預發行版，不會成為「最新版本」，App 內更新也不會抓到它，適合用來在實機上測試安裝檔。

### 需要的 Secrets

| Secret | 用途 | 必要 |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | App 內更新檔的 Ed25519 簽章 | 是，缺少時拒絕發布 |
| `APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` | macOS Developer ID 簽章 | 否 |
| `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID` | Apple 公證 | 否 |

### 啟用 macOS 簽章與公證

工作流程已經支援，只要設定好上表的六個 Apple Secrets，下一次發布的 `.dmg` 就會簽章並公證，使用者不會再看到「無法驗證開發者」的警告。需要付費的 Apple Developer 帳號：

1. 在 Apple Developer 網站建立 **Developer ID Application** 憑證，匯入鑰匙圈後連同私鑰匯出成 `.p12`。
2. `base64 -i certificate.p12 | pbcopy`，貼到 `APPLE_CERTIFICATE`；匯出時設定的密碼填到 `APPLE_CERTIFICATE_PASSWORD`。
3. `APPLE_SIGNING_IDENTITY` 填憑證名稱，形如 `Developer ID Application: 名稱 (TEAMID)`。
4. `APPLE_ID` 填 Apple 帳號，`APPLE_PASSWORD` 填在 appleid.apple.com 產生的 **App 專用密碼**，`APPLE_TEAM_ID` 填團隊編號。

沒有設定時，工作流程會照常產出未簽章的安裝檔。Windows 的程式碼簽章目前尚未設定。
