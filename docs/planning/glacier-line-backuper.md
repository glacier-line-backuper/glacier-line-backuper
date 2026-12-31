# Glacier LINE Backuper（GLB）— 專案規劃

> 一個開源、免費、可自架的 LINE 聊天記錄**持續備份**系統。
> 狀態：原始規劃文件（v0.3），主要功能已實作；現況以 [README.md](../../README.md) 為準。與規劃不同之處：規則包採用 JSON（`rules/chrome-ext.json`），且尚未實作簽章驗證
>
> v0.3 變更：專案更名為 **glacier-line-backuper（代號 GLB）**；技術棧定案為 **Rust 核心 + Tauri 外殼 + 網頁前端**（取代 Python）；大眾版 Windows / macOS 同時支援；大眾版細部規劃見 [glb-desktop.md](glb-desktop.md)。
>
> v0.2 變更：新增「大眾版 / 專業版」雙版本規劃（§3、§7）、程式碼共用架構（§8）；專業版改採 `jlesage/docker-baseimage-gui` 打包模式（參考 [backblaze-personal-wine-container](https://github.com/JonathanTreffler/backblaze-personal-wine-container)）；Wine 方案由「排除」改為「實驗性採集器」；補充安全性風險。

---

## 1. 背景與問題

LINE 沒有良好的聊天備份 / 匯出機制：

| 官方功能 | 限制 |
|---|---|
| iCloud / Google Drive 備份 | 只用於換機還原，使用者無法自行檢視；跨 iOS ↔ Android 限制多 |
| 單一聊天室匯出 `.txt` | 只有文字，圖片 / 影片 / 檔案只剩佔位文字 |
| 相簿 / Keep memo | 需手動逐一保存 |
| 聊天中的媒體檔 | 伺服器上的檔案過期後即無法下載 |

另外，LINE **沒有開放讀取個人聊天的 API**（Messaging API 僅限官方帳號），且個人聊天使用 Letter Sealing 端對端加密，無法從伺服器端取得資料。

## 2. 目標與非目標

### 目標（主軸）
- **持續、排程、無人值守**地備份新訊息（文字、圖片、影片、GIF、檔案）
- 提供兩種版本：**大眾版**（一般人裝了就能用）與**專業版**（Linux / Docker 自架、24 小時運行）
- 透過**網頁介面**瀏覽備份與管理系統（兩版共用同一套介面）
- 輸出為**開放、通用**的儲存格式，兩版格式完全相同，可互相遷移
- 開源、免費、可自架，資料不離開使用者自己的機器

### 次要目標
- 匯入過往記錄（解析官方匯出的 `.txt`）

### 非目標
- 不依賴雲端 AI 才能運作（AI 僅為選配）
- 不破解 LINE 的加密或通訊協定
- 不處理已在伺服器端過期的媒體（技術上無法取得）

## 3. 產品版本

| | 大眾版（Desktop App） | 專業版（Server） |
|---|---|---|
| 目標使用者 | 一般 LINE 使用者，不懂指令列 | 有 Linux / NAS / Docker 經驗的人 |
| 形式 | Windows / macOS 安裝檔，常駐系統匣 | Docker 映像檔（`docker compose up -d`） |
| 運行環境 | 使用者自己的電腦，開機時備份 | Linux 主機 / NAS / VPS，24 小時運行 |
| 設計原則 | **零設定、預設值即最佳值**，進階選項隱藏 | **可設定、可組合、可監控**，所有參數開放 |
| 參考模式 | 一般桌面工具（系統匣 + 首次設定精靈） | backblaze-personal-wine-container（jlesage GUI base image） |

兩版是**同一套程式碼**，差別只在「執行環境（Host）」與「啟用的功能」。詳見 §7（功能取捨）與 §8（程式碼共用）。

## 4. 核心設計決策

1. **以確定性自動化為主，不靠 AI。**
   切換聊天室、捲動、下載都是固定動作，腳本比 AI Agent 更快、更穩、零成本。AI（VLM / Computer Use）只作為選配的「異常處理」與加值功能。
2. **持續備份優先於歷史回溯。**
   每次只抓「上次備份之後」的新訊息，捲動量小、可容錯（失敗下次補）。
3. **優先讀取結構化資料，避免 OCR。**
   能讀 DOM / IndexedDB / 匯出檔就不截圖；OCR 只作為最後手段。
4. **一套核心，兩種外殼。**
   核心邏輯（格式、去重、採集腳本、API、網頁介面）完全共用；大眾版與專業版只是不同的打包與執行環境。
5. **檔案為正本，資料庫為索引。**
   `messages.jsonl` + 媒體資料夾是唯一正本；SQLite / PostgreSQL 只是可隨時重建的索引與搜尋層。兩版之間遷移 = 複製備份資料夾。

## 5. 資料來源（採集器 Collectors）

系統以「採集器」為插件單位，不同來源輸出相同的內部格式。

| 採集器 | 適用範圍 | 方法 | 優點 | 缺點 / 風險 | 大眾版 | 專業版 |
|---|---|---|---|---|---|---|
| **A. Chrome 擴充功能採集器** | 一對一 + 群組 | Chrome for Testing + LINE 官方擴充功能，Rust 透過 CDP 讀取 DOM / IndexedDB | 無需 OCR、可取得發送者 / 精確時間 / 回覆 / 原圖；Linux 原生 | 與 PC 版共用登入位置；可能閒置登出；DOM 改版需更新規則 | ⭐ 主要 | ⭐ 主要 |
| **B. LINE PC 版採集器** | 一對一 + 群組 | 操作使用者電腦上**已登入的** LINE PC 版（Windows UI Automation / macOS Accessibility），「儲存聊天記錄」匯出 txt + 媒體列表下載 | **不佔用額外登入位置**（直接用使用者現有的 PC 版） | 執行時會操作畫面、需解鎖螢幕；txt 資訊少；UI 改版會壞 | 備用（閒置時執行） | — |
| **C. 官方帳號 Bot 採集器** | 僅群組 | 將 Bot 邀入群組，透過 Messaging API webhook 接收所有訊息與媒體原檔 | 完全合規、最穩定、即時 | 無法用於一對一；成員看得到 Bot；**需要公開的 HTTPS webhook 網址** | — | 加值 |
| **D. TXT 匯入器** | 過往記錄 | 解析手機 / Mac / PC 匯出的 `.txt` | 零風險、可補足完整歷史文字 | 無媒體、時間只到分鐘 | ✅（拖放匯入） | ✅ |
| **E. Wine 採集器（實驗性）** | 一對一 + 群組 | 在容器內以 Wine 執行 LINE Windows 版，使用匯出 txt + 媒體列表下載 | 可用 PC 版專屬功能（匯出、媒體列表），不需 OCR | Wine 內無 UI Automation，只能靠 xdotool / 圖像比對；LINE 強制更新易壞；QR 登入有相容性回報；仍佔用 PC 登入位置 | — | 實驗 |

> [!NOTE]
> **更正（實測）**：採集器 A 使用的擴充功能登入與 LINE PC 版是分開的，兩者可以同時使用，並不互斥；本文件其他提到「登入位置互斥」之處皆以此為準。

### 已排除的方案
| 方案 | 排除原因 |
|---|---|
| 純 AI Agent 操作（VLM + 點擊捲動） | 成本高、慢、不穩定，作為完整備份不可驗證 |
| Windows VM（如 `dockur/windows`） | 需 4GB+ RAM 與 Windows 授權，過重（可作為進階選項） |
| macOS VM | 授權與技術問題 |
| Android 容器（Waydroid / redroid） | LINE Android 會佔用「主手機」位置，會踢掉使用者的手機 |
| iPad 自動化 | 需接上裝有 Xcode 的 Mac 才能讀取（已驗證可行），不適合一般使用者 |

> Wine 方案（原列於此）改列為實驗性採集器 E。原排除理由「仍需 OCR」不成立——PC 版可匯出 txt 並批次下載媒體；真正的難點是 Wine 內缺乏 UI Automation 與 LINE 強制更新。

### LINE 多裝置登入規則（設計依據）
- 可同時登入：**主手機 + 一台 PC（或 Chrome 擴充功能）+ iPad**
- Chrome 擴充功能、PC 桌面版、Wine 版 PC 共用同一個位置 → 使用者若平常用 PC 版，大眾版應改用採集器 B；專業版需接受互斥

## 6. 系統架構

```mermaid
flowchart LR
  subgraph Collectors["採集器（插件）"]
    A["A. Chromium + LINE 擴充功能"]
    B["B. LINE PC 版自動化"]
    C["C. 官方帳號 Bot"]
    D["D. TXT 匯入器"]
    E["E. Wine（實驗）"]
  end
  A --> Core
  B --> Core
  C --> Core
  D --> Core
  E --> Core
  Core["核心<br/>排程 / 去重合併 / 媒體對應"] --> FS[("正本<br/>JSONL + 媒體資料夾")]
  Core --> IDX[("索引<br/>SQLite / PostgreSQL")]
  Core --> API["API 伺服器<br/>(axum)"]
  API --> W["網頁介面<br/>瀏覽 / 搜尋 / 設定 / 登入"]
  Core --> N["通知<br/>OS 通知 / Email / Telegram / Webhook"]
  subgraph Hosts["執行環境（Host）"]
    H1["大眾版：桌面殼<br/>系統匣 / 安裝檔 / 自動更新"]
    H2["專業版：Docker<br/>jlesage GUI base image"]
  end
  H1 -.-> Core
  H2 -.-> Core
```

### 元件說明
- **排程器**：定期觸發採集（例如每 15 分鐘），依未讀標記 / 最後訊息時間只處理有變動的聊天室。大眾版另外監聽睡眠 / 喚醒事件，喚醒後立即補抓。
- **去重合併引擎**：將新抓到的訊息序列與正本末端對齊後追加（見 §10）。
- **媒體對應**：將下載的媒體檔依時間 / 順序對回訊息佔位。
- **工作階段管理**：偵測 LINE 登出 → 通知使用者 → 重新登入（大眾版直接彈出視窗；專業版透過網頁 noVNC 掃碼）。
- **網頁介面**：仿聊天介面瀏覽備份、全文搜尋、媒體瀏覽、採集器狀態、排程設定、匯出。依版本能力（capabilities）顯示 / 隱藏功能。
- **規則包（Rule Pack）**：DOM 選擇器與 UI 操作規則抽離成 YAML，獨立於程式版本發佈、可線上更新（簽章驗證）。LINE 改版時不必等使用者更新整個程式。

## 7. 功能取捨（大眾版 vs 專業版）

**取捨原則**
- 大眾版：只放「一般人能理解、預設就能動、出錯能自己恢復」的功能。任何需要網路設定、伺服器、API 金鑰的功能都不放。
- 專業版：大眾版的所有功能 + 需要基礎設施或技術知識的功能。
- 判斷標準：**這個功能出錯時，一般使用者能不能自己處理？** 不能 → 只放專業版。

| 功能 | 大眾版 | 專業版 | 說明 |
|---|:-:|:-:|---|
| 採集器 A（擴充功能） | ✅ | ✅ | 共用同一個 Rust 採集器 + 規則包 |
| 採集器 B（LINE PC 版自動化） | ✅ | — | 只有在使用者自己的電腦上才有意義 |
| 採集器 C（Bot） | — | ✅ | 需要公開 HTTPS 網址、LINE Developers 設定 |
| 採集器 D（TXT 匯入） | ✅ | ✅ | 大眾版提供拖放介面 |
| 採集器 E（Wine） | — | 🧪 | 實驗性，需手動開啟 |
| 排程增量備份 | ✅（開機時） | ✅（24h） | |
| 網頁瀏覽 / 全文搜尋 | ✅ | ✅ | 同一套前端 |
| HTML 靜態匯出 | ✅ | ✅ | |
| 登出通知 | OS 通知 | Email / Telegram / Webhook | |
| 首次設定精靈 | ✅ | 簡化版 | |
| 規則包線上更新 | ✅ 自動 | ✅ 可關閉 / 鎖版本 | |
| 程式自動更新 | ✅ | —（由使用者拉新映像檔） | |
| 儲存位置 | 本機資料夾（可選外接碟 / NAS 路徑） | 本機 / S3 相容 | |
| 索引資料庫 | SQLite | SQLite / PostgreSQL | |
| 加密儲存 | ✅（金鑰存 OS Keychain） | ✅（金鑰由環境變數 / Docker secret 提供） | |
| 多 LINE 帳號 | — | ✅（每個帳號一個採集器容器） | |
| REST API / Prometheus metrics | —（僅內部使用） | ✅ | |
| 選配 AI（本機模型） | 之後評估 | ✅（可接 GPU / Ollama） | |
| 遠端存取 | — | 文件指引（Tailscale / 反向代理） | |

### 兩版間的遷移
因為正本格式相同（§11），大眾版使用者日後升級到專業版，只需把備份資料夾複製到伺服器的 volume，專業版啟動時重建索引即可。反之亦然。

## 8. 程式碼共用架構

**原則：所有業務邏輯都在共用套件裡；兩個「外殼（Host）」只負責打包、啟動與平台整合，不含業務邏輯。**

### Monorepo 結構（草案）
```
glacier-line-backuper/            # Cargo workspace + pnpm workspace
├── crates/
│   ├── glb-model/             # 共用：資料模型、儲存格式（serde）
│   ├── glb-store/             # 共用：JSONL 正本讀寫 + SQLite 索引 / 全文搜尋
│   ├── glb-dedup/             # 共用：對齊去重、媒體對應
│   ├── glb-scheduler/         # 共用：排程（tokio）
│   ├── glb-collector/         # 共用：Collector trait
│   ├── glb-collector-chrome/  # 共用：CDP 採集（chromiumoxide）+ 規則包執行器
│   ├── glb-collector-txt/     # 共用：TXT 匯入
│   ├── glb-collector-linepc/  # 大眾版：Windows UIA / macOS Accessibility
│   ├── glb-collector-bot/     # 專業版：webhook 接收
│   ├── glb-collector-wine/    # 專業版：實驗性
│   ├── glb-host/              # 共用：Host trait（Notifier / SecretStore / Storage / Lifecycle / Updater）
│   └── glb-api/               # 共用：axum（REST + WebSocket），提供 /api/capabilities
├── apps/
│   ├── desktop/               # 大眾版外殼：Tauri v2（系統匣、視窗、安裝檔、自動更新、Keychain、睡眠喚醒）
│   └── server/                # 專業版外殼：獨立 binary + Dockerfile（jlesage base）、compose、NAS 範本
├── web/                       # 共用：React + Vite + TypeScript 前端，依 capabilities 顯示功能
├── rules/                     # 共用：DOM 選擇器 / UI 操作規則包（YAML，獨立簽章發佈）
└── docs/
```

> [!IMPORTANT]
> 前端一律透過 HTTP 呼叫 `glb-api`（大眾版內嵌於 Tauri，綁 `127.0.0.1` 隨機埠 + 工作階段 token），**不使用 Tauri IPC 處理業務邏輯**，確保兩版前端程式碼完全相同。Tauri command 只用於外殼專屬功能（系統匣、檔案對話框、開機自啟）。

### Host 抽象介面
核心不直接呼叫平台 API，而是透過一組由外殼實作的介面：

| 介面 | 大眾版實作 | 專業版實作 |
|---|---|---|
| `Display`（瀏覽器 / LINE 顯示在哪） | 使用者桌面上的隱藏 / 最小化視窗 | jlesage 內建的 Xvnc，透過 noVNC 檢視 |
| `Notifier` | OS 原生通知 | Email / Telegram / Webhook |
| `SecretStore` | OS Keychain / Credential Manager | 環境變數 / Docker secret |
| `Storage` | 本機資料夾 | 本機 volume / S3 |
| `Lifecycle` | 開機自啟、睡眠 / 喚醒事件 | 容器啟動、健康檢查 |
| `Updater` | 程式 + 規則包自動更新 | 只更新規則包（可關閉） |

### 版本設定檔（Edition Profile）
同一份程式以設定檔決定行為，而非分叉程式碼：
```yaml
# apps/desktop/edition.yaml
edition: desktop
collectors: [chrome_ext, line_pc, txt_import]
notifier: os
index: sqlite
features: { api_public: false, multi_account: false, ai: false }
```
```yaml
# apps/server/edition.yaml
edition: server
collectors: [chrome_ext, txt_import, bot, wine]
notifier: [email, telegram, webhook]
index: [sqlite, postgres]
features: { api_public: true, multi_account: true, ai: optional }
```
前端透過 `/api/capabilities` 取得目前版本能力，自動隱藏不支援的功能。

### 共用比例預估
| 區塊 | 共用程度 |
|---|---|
| model、store、dedup、scheduler、chrome / txt 採集器、api、web、rules | 100% 共用（約佔程式碼 80%+） |
| linepc 採集器、Tauri 外殼 | 大眾版專屬 |
| bot、wine 採集器、server 外殼 / Docker | 專業版專屬 |

## 9. 部署與運行

### 專業版：Docker（採 jlesage 打包模式）

參考 [backblaze-personal-wine-container](https://github.com/JonathanTreffler/backblaze-personal-wine-container)，以 [jlesage/docker-baseimage-gui](https://github.com/jlesage/docker-baseimage-gui) 為基底：

| 借用的特性 | 用途 |
|---|---|
| 內建 Xvnc + Openbox + noVNC（網頁 `:5800`、VNC `:5900`） | LINE QR Code 掃碼登入、除錯時直接看畫面，不需自建 Xvfb + noVNC |
| 所有狀態放在 `/config` volume | 瀏覽器 profile / LINE 登入狀態 / Wine prefix 持久化，重建容器不會登出 |
| 環境變數設定（`USER_ID`、`GROUP_ID`、`TZ`、`VNC_PASSWORD`、`WEB_AUTHENTICATION`…） | 權限對應 NAS 使用者；GUI 預設上密碼 |
| 啟動時下載 / 更新應用程式（不打包在映像檔內，與大眾版共用同一套下載邏輯） | LINE 擴充功能 / LINE 安裝檔**不重新散布**，避免授權問題 |
| Unraid / Synology 範本 | NAS 使用者一鍵安裝 |

```yaml
# docker-compose.yml（草案）
services:
  core:            # API + 排程 + 網頁介面
    image: ilb/core
    volumes: [./backup:/backup]
    ports: ["8080:8080"]
  collector-chrome:   # jlesage base + Chromium + LINE 擴充功能（由 core 透過 CDP 控制）
    image: ilb/collector-chrome
    volumes: [./config/chrome:/config]
    environment: [TZ=Asia/Taipei, VNC_PASSWORD=change-me]
    ports: ["127.0.0.1:5800:5800"]   # 預設只綁 localhost
  # collector-wine:   # 實驗性：jlesage base + Wine + LINE Windows 版
  #   image: ilb/collector-wine
  #   volumes: [./config/wine:/config]
```

可運行於：自有 Linux 主機 / VM、NAS（Synology、QNAP、Unraid）、VPS、Windows / macOS 上的 Docker Desktop。ARM 主機僅支援採集器 A（Wine 採集器需 x86_64）。

### 大眾版：桌面安裝檔（Tauri）
- Windows（NSIS `.exe` / `.msi`）、macOS（Universal `.dmg`），**兩平台同時支援**
- Tauri 外殼 + 內嵌 Rust 核心 + 網頁介面；安裝檔小（數 MB 至數十 MB）
- Chromium（Chrome for Testing）於首次啟動時下載，用以載入 LINE 擴充功能（品牌版 Google Chrome 已不支援 `--load-extension`）
- 系統匣常駐、開機自啟、自動更新（Tauri updater）
- 程式碼簽章：Apple Developer（公證）、Windows 程式碼簽章憑證——作者自行申請
- 詳細規劃見 [glb-desktop.md](glb-desktop.md)

### 首次使用流程
1. 啟動（大眾版：開啟程式；專業版：`docker compose up -d` 後打開網頁介面）
2. 設定精靈偵測使用者是否在用 LINE PC 版 → 建議採集器 A 或 B
3. 顯示 LINE 登入 QR Code → 用手機掃碼
4. 選擇要備份的聊天室（或全部）與排程頻率
5. 系統自動持續備份；若被登出則發通知請使用者重新掃碼

## 10. 增量備份與去重演算法

難點：TXT 來源時間只到分鐘，同一分鐘可能多則訊息，無唯一 ID。

**對齊追加法（Anchor Alignment）**
1. 取正本中該聊天室最後 *N* 則訊息（例如 N = 20）作為錨點序列。
2. 每則訊息計算指紋：`hash(日期, 時間(分鐘), 發送者ID, 內容正規化)`（發送者用穩定 ID 而非顯示名稱，避免改名造成誤判）。
3. 在新抓到的訊息序列中以**容錯比對**（LCS / diff）尋找與錨點序列最佳吻合位置，容許收回訊息造成的缺漏。
4. 吻合位置之後的訊息即為新訊息，依序追加，並保留「同指紋出現次序」避免誤刪重複內容（例如連續兩則「好」）。
5. 找不到錨點 → 標記為「需人工確認 / 重疊不足」，擴大抓取範圍後重試。

DOM 來源若能取得訊息 ID 或精確時間戳，則直接以 ID 去重，演算法退化為簡單比對。不同來源（如 TXT 與 DOM）合併時，將時間統一截斷到分鐘再比對指紋。

## 11. 儲存格式（草案）

業界無通用聊天記錄格式，自行定義「JSON + 媒體資料夾」，參考 Telegram 匯出的 `result.json` 結構。**此格式為正本，兩版完全相同。**

```
backup/
├── manifest.json            # 格式版本、帳號、匯出時間、產生的版本（desktop / server）
└── chats/
    └── <chat_id>/
        ├── chat.json        # 聊天室資訊 + 成員
        ├── messages.jsonl   # 一行一則訊息（方便追加）
        └── media/
            └── 2026/12/<message_id>_<filename>
```

**訊息物件（草案）**
```json
{
  "format_version": 1,
  "id": "msg_01J...",
  "chat_id": "chat_abc",
  "seq": 1024,
  "timestamp": "2026-12-14T17:34:00+08:00",
  "timestamp_precision": "minute",
  "sender": { "id": "u_xxx", "display_name": "王小明" },
  "type": "text | image | video | gif | sticker | file | audio | location | system | unknown",
  "text": "訊息內容",
  "media": { "path": "media/2026/12/msg_01J_photo.jpg", "mime": "image/jpeg", "size": 123456, "sha256": "..." },
  "reply_to": "msg_01H...",
  "unsent": false,
  "edited": false,
  "reactions": [],
  "source": "chrome-ext | line-pc | bot | txt-import | wine",
  "raw": "原始資料（除錯用）"
}
```

另提供匯出器：**HTML 靜態檢視器**、PDF（之後）。

## 12. TXT 匯出格式解析規則（Mac 版實測）

範例（已去識別化）：
```
2026.10.13 星期二
13:01 王小明 您好，請問還缺人嗎
我是第二行（續行）
13:34 陳大華 我確認一下
2026.12.14 星期一
17:34 王小明 圖片
17:35 王小明 Resume.pdf
```

| 項目 | 觀察 | 處理方式 |
|---|---|---|
| 編碼 | UTF-8，無檔頭（手機版有檔頭與儲存日期） | 自動偵測各平台格式 |
| 日期行 | `YYYY.MM.DD 星期X` | 正規表示式辨識；需支援其他語系 / 平台格式 |
| 訊息行 | `HH:MM<空格>發送者<空格>內容`（手機版為 tab 分隔） | 以**成員名單**比對發送者，避免名字含空格切錯 |
| 續行 | 無時間開頭的行屬於上一則訊息 | 若續行剛好像 `HH:MM 名字 …`，需發送者在名單內才視為新訊息 |
| 空行 | 訊息內可能有空行 | 保留於內容中 |
| 媒體 | `圖片` / `影片` / `貼圖` 等佔位；檔案顯示檔名 | 轉為對應 `type`，標記 `media: null`，等待媒體對應 |
| 時間精度 | 只到分鐘 | `timestamp_precision: "minute"` |
| 遺失資訊 | 回覆引用、收回、貼圖細節 | 接受限制 |

## 13. AI 的角色（選配）

- **異常處理**：遇到未預期的彈窗 / UI 改版時，由 VLM 判斷並嘗試恢復
- **加值功能**：語意搜尋、對話摘要、圖片內容辨識與標籤
- **隱私要求**：必須支援**本機模型**（如 Qwen2.5-VL、UI-TARS 等），使用者自行選擇是否使用雲端 AI
- 先於專業版提供（可接 GPU / Ollama），大眾版之後再評估

## 14. 風險與對策

| 風險 | 說明 | 對策 |
|---|---|---|
| 違反 LINE 使用條款 | 自動化操作客戶端可能導致帳號停權 | README 明確揭露；控制操作頻率、模擬人類節奏；提供合規的 Bot 採集器 |
| UI / DOM 改版 | 採集規則失效 | 規則包獨立發佈、線上更新；版本偵測；社群協作更新 |
| 工作階段失效 | 閒置登出、需重新驗證 | 健康檢查 + 通知 + 重新登入流程 |
| 登出期間資料缺口 | 端對端加密下，新登入裝置可能看不到登出期間的訊息 → 永久缺口 | PoC 優先驗證；缺口在介面上明確標示；建議搭配手機定期 TXT 匯出補文字 |
| 登入位置互斥 | Chrome 擴充功能 / PC 版 / Wine 版共用位置 | 設定精靈自動偵測；大眾版改用採集器 B |
| **安全性** | 採集器內有**已登入的 LINE 工作階段**；網頁介面或 noVNC 若暴露在網路上，等同交出整個 LINE 帳號 | 網頁介面預設強制驗證；noVNC 預設只綁 `127.0.0.1`；`VNC_PASSWORD` 必填；遠端存取文件推薦 Tailscale / 反向代理 + 驗證 |
| 隱私 | 備份含他人訊息與個資 | 全部自架、資料不外傳；可選加密儲存；AI 預設關閉 |
| 媒體過期 | 舊媒體無法下載 | 持續備份縮短間隔，盡早下載 |
| 大眾版支援負擔 | 一般使用者回報問題多、環境差異大 | 內建「匯出診斷包」（日誌 + 去識別化截圖）；規則包線上更新減少需發新版的次數 |
| 大眾版只在開機時備份 | 電腦關機期間無法備份 | 喚醒後立即補抓；文件說明需要 24h 的人改用專業版 |

## 15. 待驗證事項（PoC 前必須確認）

**共用（採集器 A）**
- [x] **登出後重新登入，能否看到登出期間的訊息？能看到多少歷史？** → **M0 初步確認**：擴充功能不將明文訊息寫入磁碟，而是以 `localStorage`（`lcs_secure_<mid>`）保存的 E2EE 金鑰鏈搭配 `getRecentMessagesV2` / `getPreviousMessagesV2WithRequest` 即時向伺服器抓取密文並在記憶體解密；只要金鑰鏈涵蓋該時段即可解密。另外 `lct` 認證 Cookie 為 Session Cookie，關閉整個瀏覽器程序會觸發登出，因此執行期須保持瀏覽器背景程序存活（閒置時可關閉 `index.html` 分頁省資源）。
- [ ] LINE 擴充功能能否在 jlesage base image 的 Chromium 中載入並以 QR Code 登入（macOS CfT 已驗證通過，Linux 容器待測）
- [ ] 擴充功能版的閒置登出時間與重新驗證頻率（長期觀察）
- [x] 擴充功能版 DOM / IndexedDB 能取得的欄位：發送者、時間精度、訊息 ID、回覆、媒體原檔 → **M0 已確認**：IndexedDB（`LINE_COMMON`）僅存 `e2ee_public_key`，不存訊息；UI 為 React + CSS Modules（`<Component>-module__<elem>__<hash>`），記憶體狀態（Redux / React Fiber props）含伺服器唯一 `id`、毫秒時間戳、穩定發送者 `mid`、`contentType`、`contentMetadata`（回覆、群組圖 `GID`、檔名）及 OBS 媒體解密邏輯。
- [x] Chrome for Testing 在 headed / 新版 headless 模式下載入擴充功能的穩定性（以 chromiumoxide 透過 CDP 控制）→ **M0 已驗證通過**（`--headless=new` 可完整運作，須於解包 CRX3 時將公鑰注入 `manifest.json` `"key"`）。
- [x] ARM（樹莓派 / ARM NAS / Apple Silicon）相容性 → Apple Silicon `arm64` 已驗證通過；Linux ARM64 待測。

**大眾版**
- [x] 採集器 A 在使用者桌面上以隱藏 / 最小化視窗執行的可行性 → **已驗證並超越**：`--headless=new` 完全零視窗背景執行（實測待機僅 ~40 MB RAM），搭配 `session_cookies.json` 跨重開免重登。
- [ ] LINE PC 版媒體列表能否批次下載、能否判斷新舊（採集器 B / M5）
- [ ] Windows UI Automation / macOS Accessibility 能否穩定操作 LINE PC 版（採集器 B / M5）
- [ ] 首次下載 Chromium 的流程與防毒誤報（待正式憑證簽章實測）

**專業版**
- [ ] Wine 版 LINE 能否安裝、登入（QR / 帳密）、匯出 txt、下載媒體
- [ ] Wine 版 LINE 強制更新的頻率與自動處理方式

## 16. 開發路線圖

```mermaid
flowchart LR
  P0["Phase 0<br/>PoC（共用）"] --> P1["Phase 1<br/>專業版 MVP"] --> P2["Phase 2<br/>大眾版 MVP"] --> P3["Phase 3<br/>完整化"] --> P4["Phase 4<br/>擴充"]
  P0 --> L["早期發佈<br/>TXT 匯入 + 檢視器"]
```

| 階段 | 內容 |
|---|---|
| **Phase 0 — PoC** | Rust + chromiumoxide 控制 Chrome for Testing + LINE 擴充功能；讀取單一聊天室訊息並輸出 JSONL；完成 §15 共用項目 |
| **早期發佈（可並行）** | TXT 匯入器 + HTML 檢視器：零帳號風險、大眾也能立即使用，用來累積使用者與回饋 |
| **Phase 1 — 專業版 MVP** | ✅ 已完成：`glb-store` + `glb-api` + `glb-server` + `web`；SQLite FTS5 索引；排程增量備份；對齊去重；Telegram / Webhook 告警；`GLB_AUTH_PASSWORD` 登入保護；`jlesage` Docker Compose |
| **Phase 2 — 大眾版 MVP** | ✅ 已完成：Tauri v2 桌面外殼（四色狀態匣、暫停選單、單一實例、開機自啟、視窗狀態記憶、GitHub Actions Release workflow）；首次啟動精靈；重用 Phase 1 全部共用套件 |
| **Phase 3 — 完整化** | ✅ 主體已完成：圖片 / 貼圖 / 影片封面 / 一般檔案自動下載；CJK 全文搜尋；HTTPS 規則包熱更新；動態切換備份資料夾與雲端同步偵測；登出中斷區間標記；採集器 C 官方帳號 Bot Webhook（`glb-collector-bot`）+ Prometheus `/metrics`（採集器 B 留待 M5） |
| **Phase 4 — 擴充** | 採集器 E Wine（實驗）；選配 AI（本機模型）；S3；PostgreSQL；多帳號；加密儲存 |

> 先做專業版：作者本身的目標環境、方便除錯，且 24h 運行能更快驗證長期穩定性；共用套件成熟後再包成大眾版，可避免大眾版過早承受大量支援負擔。

## 17. 技術選型（初步建議）

| 層 | 建議 |
|---|---|
| 主要語言 | **Rust**（核心、API、採集器，兩版共用）+ **TypeScript**（前端） |
| 瀏覽器自動化 | chromiumoxide（CDP）+ Chrome for Testing |
| 專業版容器 | `jlesage/docker-baseimage-gui`（Xvnc + Openbox + noVNC） |
| 核心服務 | axum + tokio |
| 排程 | tokio 自建排程（或 tokio-cron-scheduler） |
| 資料庫（索引） | SQLite（sqlx / rusqlite，FTS5 trigram 中文全文搜尋）、PostgreSQL（專業版選配） |
| 網頁介面 | React + Vite + TypeScript（兩版共用） |
| 大眾版外殼 | **Tauri v2** |
| 桌面自動化（採集器 B） | Windows UI Automation（windows-rs）、macOS Accessibility（AXUIElement） |
| Wine 採集器（實驗） | Wine + xdotool / 圖像比對 |
| 部署 | 專業版 Docker Compose；大眾版安裝檔 + 自動更新 |
| 授權 | MIT 或 AGPL-3.0（待決定） |
| CI / 發佈 | GitHub Actions（macOS + Windows 矩陣建置、簽章、公證、Release） |

## 18. 待決定事項

- 兩版的正式名稱（例：`GLB Desktop` / `GLB Server`）
- 開源授權（MIT vs AGPL-3.0）

### 已決定
- 專案名稱：**glacier-line-backuper**，代號 **GLB**
- 技術棧：Rust 核心 + Tauri v2 外殼 + React 網頁前端
- 大眾版平台：Windows / macOS 同時支援
- 大眾版採集器：A、B 皆做，由設定精靈自動選擇；MVP 先做 A
- 程式碼簽章：作者自行申請 Apple Developer 與 Windows 憑證
