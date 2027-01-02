# 技術架構

給想了解運作方式、檢查資料格式或評估安全性的人。操作說明見[使用手冊](user-guide.md)，建置方式見[開發與建置](development.md)。

## 總覽

一套 Rust 核心，兩種外殼，共用同一個網頁介面：

| 版本 | 組成 | 適合 |
|---|---|---|
| 桌面版（`apps/desktop`） | Tauri v2 外殼＋內嵌的本機 HTTP API＋React 介面 | macOS、Windows 個人電腦 |
| 伺服器版（`crates/glb-server`、`apps/server`） | 獨立 HTTP 伺服器，以 Docker 打包 | Linux、NAS、VPS，24 小時運行 |

兩者使用完全相同的備份格式，資料夾可以互相搬移。

## 資料從哪裡來（採集器）

| 採集器 | 來源 | 說明 |
|---|---|---|
| A：Chrome 擴充功能（到 2027 年 1 月 26 日） | 官方「LINE」Chrome 擴充功能 | 程式自動下載官方 Chrome for Testing 與官方擴充功能，以無視窗模式（`--headless=new`）在本機執行，定期讀取新訊息並下載原圖、影片、檔案與貼圖。登入資訊保存在本機，重開後免重新掃碼。 |
| LINE 應用程式 | 已登入的 Windows、macOS、Android 版 LINE | 由獨立的程式 `glb-line-reader` 讀取：LINE 匯出的文字檔、輔助功能告知的畫面內容、畫面辨識，或 Android 上的 LINE 資料檔。主程式啟動它、接收每個聊天的結果，再走和匯入相同的合併流程。見[從 LINE 應用程式備份](line-app.md)與[讀取程式](line-reader.md)。 |
| C：官方帳號 Bot（伺服器版） | LINE Messaging API Webhook | 給擁有 LINE 官方帳號的人：把 Bot 加入群組後即時接收訊息與媒體，以 `X-Line-Signature`（HMAC-SHA256）驗證。 |
| D：`.txt` 匯入 | 手機／電腦版 LINE 匯出的聊天記錄 | 支援 iOS、Android、macOS、Windows 的匯出格式。 |

不同來源的同一段對話會以「錨點對齊＋容錯 LCS」合併去重，所以可以重複匯入，也可以用 `.txt` 補上自動備份接不到的較早歷史。

LINE 擴充功能的畫面結構可能隨版本改變。讀取畫面用的選擇器集中在規則包 `rules/chrome-ext.json`，可以不更新程式就單獨更新。

## 備份格式

備份資料夾就是唯一的正本：

```text
<備份資料夾>/
├── manifest.json                 格式版本
├── encryption.json               加密參數，不含密碼（啟用加密後才有）
├── chats/<chat_id>/
│   ├── chat.json                 聊天室名稱與成員
│   ├── messages.jsonl            一行一則訊息（JSON）
│   ├── readings.json             哪個來源在何時讀過、讀到哪裡、哪裡可能缺漏
│   ├── screens/…                 保留下來的讀取畫面（選用）
│   ├── media/YYYY/MM/…           原始媒體檔
│   ├── keepsakes.json            相簿、記事本與對不到訊息的縮圖（LINE 不再顯示的也留著，只加上標記）
│   ├── media/albums/…、notes/…   相簿與記事本的照片和影片
│   └── purged.json               已永久刪除訊息的指紋，每個來源的說法各一（避免再次備份回來）
├── stickers/…                    去重後共用的貼圖
├── avatars/…                     成員大頭貼
├── trash/<chat_id>__<時間>/       已刪除的聊天室（30 天後清除）
├── line-saved/…                  LINE（Windows）自己另存的照片與影片
└── archives.json                 冷儲存設定與已封存月份
```

- 訊息以追加方式寫入，寫檔採「先寫暫存檔再改名」的原子操作。
- 全文搜尋用的 SQLite（FTS5 trigram，支援中日泰英）只是**索引**，放在備份資料夾之外，損毀或遺失時會由正本自動重建。
- 有多個來源的訊息在 `readings` 欄列出每個來源：方式、平台、讀取時間、把握度、沒有告訴的項目（時間、傳送者、種類），以及與該訊息不同的內容。沒有這一欄的舊訊息視為只有一個來源。
- 顯示的內容不受來源先後影響：時間、傳送者、內容各取自最可信的來源，同級時依固定順序決定。比對時忽略各版本 LINE 只在寫法上的差異（空白、全形半形、小表情的名稱）。
- 索引旁的 `line-app-versions.json` 記錄各裝置上次讀得好的 LINE 版本；換版本時先試讀一個短聊天再決定是否備份。
- 索引旁的 `line-app-known.json`（Android 為 `line-app-known-android.json`）記錄每個聊天讀到哪裡，只有算出來的數值、日期與時間，沒有標題與內容。刪掉它，下次就會全部重讀。
- 刪除單則訊息是在該行標記 `deleted_at`；永久刪除才會真正移除，並留下指紋。

### 冷儲存封存檔

`GLB-archive-YYYY-MM.zip`：

- 未加密的備份：一般 ZIP，內含 `archive.json`（清單）與 `chats/<資料夾>/chat.json、messages.jsonl、media/…`、`stickers/…`。
- 加密的備份：每個項目以該封存檔專屬的隨機金鑰用 AES-256-GCM 加密，檔名改為流水號，真實檔名放在加密的 `index` 中；`glb-archive-key.json` 存放以備份密碼保護的封存金鑰。因此只要有密碼就能在任何電腦匯入。
- 驗證與匯入一次只處理一個項目，記憶體用量不隨月份大小成長。
- 上傳到遠端空間時直接以串流傳送。S3 使用 Signature Version 4（路徑式位址，`UNSIGNED-PAYLOAD`）；WebDAV 使用 `PUT`／`GET`／`MKCOL` 與 Basic 認證。

## 加密

啟用靜態加密後，訊息、聊天室資料、媒體與設定檔都以 AES-256-GCM 加密（檔頭 `GLBE1`），金鑰由密碼經金鑰導出函式產生，參數記錄在 `encryption.json`。備份解鎖期間，金鑰只存在記憶體中。

不在加密範圍內的：已儲存的 LINE 登入資訊（cookie 與瀏覽器設定檔），僅以檔案權限保護。完整的威脅模型見[安全政策](../SECURITY.md)。

## 本機 API 與介面

介面是一個 React 單頁應用，透過 HTTP API（axum）存取核心。

- 桌面版：API 只綁定 `127.0.0.1` 的隨機連接埠，每次啟動產生新的權杖，並檢查 `Host` 與來源以防 DNS rebinding 與跨站請求。
- Android App：介面與桌面版相同，由 App 從自己的檔案提供，來源固定為 `http://phone.localhost`；核心是 App 啟動的 `glb-server`，只綁定 `127.0.0.1` 的隨機連接埠。權杖每次啟動重新產生並以環境變數交給它，所有資料路徑（包含媒體）都需要。見[在 Android 手機上備份](phone-app.md)。
- 伺服器版：以 `GLB_AUTH_PASSWORD` 登入；綁定非本機位址時強制要求高強度密碼。不內建 TLS，對外開放需放在 HTTPS 反向代理之後。
- 媒體以 Range 串流提供；伺服器版另有 Prometheus `/metrics`。

可選的本機 **MCP Server**（預設關閉）讓 AI 工具以唯讀方式查詢備份。

## 背景工作

- Chrome 版來源的排程器每 30 秒檢查一次是否該備份，LINE 應用程式來源每 60 秒一次；偵測到電腦從睡眠喚醒時會補抓。
- 背景瀏覽器閒置 3 分鐘後關閉，下次需要時以保存的登入重新啟動（備份間隔短於 10 分鐘時維持常開）。
- 每 6 小時整理一次：清除過期的垃圾桶項目、封存到期的月份、補傳尚未上傳的封存檔。

## 已知限制

- Chrome 版來源以聊天室**名稱**辨識聊天室；同名聊天室無法區分，只會備份列表中的第一個。
- Chrome 版來源每次同步最多往回翻數頁；離線太久而接不上時需以 `.txt` 匯入補齊。
- 同一個 LINE 帳號同時只能有一個 Chrome 版 LINE 的登入。
- LINE 應用程式來源的限制見[從 LINE 應用程式備份](line-app.md#限制)。
- 規則包目前沒有簽章驗證，由 HTTPS 保護傳輸。

原始的規劃文件保留在 [planning/](planning/)，內容可能與現況不同。
