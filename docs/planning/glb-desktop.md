# GLB Desktop — 大眾版規劃

> Glacier LINE Backuper（GLB）大眾版的產品與技術規劃。
> 上層文件：[glacier-line-backuper.md](glacier-line-backuper.md)
> 狀態：原始規劃文件（v0.1），主要功能已實作；現況以 [README.md](../../README.md) 為準。與規劃不同之處：規則包採用 JSON（`rules/chrome-ext.json`），且尚未實作簽章驗證

---

## 1. 定位

**一句話**：裝好、掃碼，之後 LINE 聊天記錄就會自動備份到自己的電腦。

| 項目 | 內容 |
|---|---|
| 目標使用者 | 一般 LINE 使用者：不懂指令列、不想設定任何東西 |
| 平台 | macOS（Apple Silicon + Intel）、Windows 10/11，**同時支援** |
| 形式 | Tauri v2 桌面程式，常駐系統匣 / 選單列 |
| 運作方式 | 電腦開著就定期備份；睡眠喚醒後立即補抓 |
| 費用 | 免費、開源 |
| 不做的事 | 不需要帳號註冊、不連任何雲端服務、不收集使用資料 |

### 設計原則
1. **零設定**：預設值就是最佳值，進階選項收在「進階設定」裡。
2. **看得懂的狀態**：使用者隨時知道「有沒有在備份、最後一次是什麼時候、需不需要我做什麼」。
3. **出錯能自己恢復**：所有錯誤都附帶一個明確的動作按鈕（重新登入、重試、匯出診斷包）。
4. **不打擾**：備份時不跳出視窗、不搶焦點；只有需要使用者動作時才通知。
5. **資料看得見**：備份是放在使用者資料夾裡的普通檔案，即使不再使用 GLB 也能讀取。

## 2. 使用者旅程

```mermaid
flowchart LR
  I["下載安裝"] --> W["設定精靈"] --> L["掃碼登入"] --> S["選聊天室"] --> R["自動備份<br/>（常駐）"]
  R --> V["瀏覽 / 搜尋 / 匯出"]
  R --> X{"被登出？"}
  X -- 是 --> N["系統通知"] --> L
```

### 2.1 首次設定精靈
| 步驟 | 畫面內容 | 備註 |
|---|---|---|
| 1. 歡迎 | GLB 是什麼、資料只存在這台電腦 | |
| 2. 風險說明 | 自動化操作可能違反 LINE 條款的揭露，需勾選同意 | 必要步驟，不可略過 |
| 3. 偵測 LINE PC 版 | 自動偵測是否安裝 / 執行中，詢問「平常會用電腦版 LINE 嗎？」 | 會用 → 說明登入位置互斥，MVP 期間讓使用者選擇接受或先只用 TXT 匯入；採集器 B 完成後改為自動建議 B |
| 4. 選擇備份資料夾 | 預設 `文件/GLB` | 顯示可用空間 |
| 5. 準備瀏覽器元件 | 下載 Chrome for Testing + LINE 擴充功能，顯示進度 | 約 150 MB，失敗可重試 |
| 6. 登入 LINE | **在 GLB 自己的畫面中顯示 QR Code**，手機掃碼；若需要則顯示手機驗證碼 | 使用者不必看到 Chromium 視窗 |
| 7. 選擇聊天室 | 預設全選，可取消個別聊天室 | |
| 8. 完成 | 顯示「第一次備份進行中」，提示可關閉視窗、程式會在背景執行 | 預設開啟「開機自動啟動」 |

### 2.2 日常
- 系統匣 / 選單列圖示表示狀態：
  | 狀態 | 圖示 | 意義 |
  |---|---|---|
  | 正常 | 🟢 冰川 | 最近一次備份成功 |
  | 備份中 | 🔵 動畫 | 正在抓取 |
  | 需要處理 | 🟡 | 需要重新登入、空間不足等，點擊即顯示處理按鈕 |
  | 錯誤 | 🔴 | 連續失敗，提供重試與匯出診斷包 |
- 選單：立即備份、開啟 GLB、暫停備份（1 小時 / 直到明天 / 手動恢復）、結束。

### 2.3 被登出時
1. 偵測到登出 → 系統通知「LINE 已登出，點此重新登入」
2. 點擊 → 開啟 GLB 的重新登入畫面（QR Code）
3. 介面時間軸上**明確標示可能的缺口時段**（見主文件 §14「登出期間資料缺口」）

## 3. 功能範圍

| 功能 | MVP（早期版） | 1.0 | 之後 |
|---|:-:|:-:|:-:|
| TXT 匯入（拖放；手機 / Mac / Windows 格式） | ✅ | ✅ | |
| 聊天瀏覽（仿 LINE 介面）、全文搜尋 | ✅ | ✅ | |
| HTML 靜態匯出 | ✅ | ✅ | |
| 採集器 A：掃碼登入、選聊天室、手動備份 | | ✅ | |
| 排程增量備份、睡眠喚醒補抓 | | ✅ | |
| 文字 + 圖片 | | ✅ | |
| 影片 / GIF / 檔案 / 貼圖 | | ✅ | |
| 系統匣狀態、系統通知、重新登入流程 | | ✅ | |
| 設定精靈 | 簡化版（只有匯入） | ✅ | |
| 程式自動更新 | ✅ | ✅ | |
| 規則包線上更新 | | ✅ | |
| 匯出診斷包 | ✅ | ✅ | |
| 媒體相簿檢視 | | ✅ | |
| 採集器 B：操作 LINE PC 版 | | | ✅ |
| 加密儲存 | | | ✅ |
| 本機 AI（語意搜尋 / 摘要） | | | 評估 |
| PDF 匯出 | | | ✅ |

> MVP 是「GLB Viewer」：只做 TXT 匯入 + 瀏覽 + 匯出。**沒有帳號被停權的風險**，可以提早上架，同時把簽章、公證、自動更新、CI 這整條發佈流程先跑通。

## 4. 畫面結構

```mermaid
flowchart TD
  App["GLB 主視窗"] --> Home["總覽<br/>狀態 / 最後備份 / 下次備份 / 缺口警示"]
  App --> Chats["聊天室<br/>列表 + 仿 LINE 對話檢視"]
  App --> Search["搜尋<br/>全文 / 依聊天室 / 依日期 / 依類型"]
  App --> Media["媒體<br/>相簿檢視"]
  App --> Import["匯入<br/>拖放 TXT"]
  App --> Settings["設定"]
  Settings --> S1["備份：頻率 / 聊天室 / 資料夾"]
  Settings --> S2["帳號：LINE 登入狀態 / 登出"]
  Settings --> S3["一般：開機啟動 / 語言 / 更新頻道"]
  Settings --> S4["進階：診斷包 / 重建索引 / 規則包版本"]
```

- 對話檢視需支援**大量訊息**（數十萬則）：虛擬捲動、依日期跳轉。
- 語言：MVP 提供繁體中文、English；架構上從第一天就做 i18n（之後加日文、泰文——LINE 的主要市場）。
- 支援深色模式、跟隨系統。

## 5. 技術架構

### 5.1 程序模型

```mermaid
flowchart LR
  subgraph GLB["GLB.app（Tauri 主程序）"]
    UI["WebView<br/>React 前端"]
    API["glb-api（axum）<br/>127.0.0.1:隨機埠"]
    Core["核心<br/>scheduler / store / dedup"]
    Col["glb-collector-chrome"]
    UI -- "HTTP + token" --> API --> Core --> Col
  end
  Col -- "CDP" --> CfT["Chrome for Testing<br/>子程序（獨立 profile）<br/>+ LINE 擴充功能"]
  Core --> Backup[("文件/GLB<br/>JSONL + 媒體")]
  Core --> Index[("App 資料夾<br/>SQLite 索引")]
```

- **單一程序內嵌核心**：Rust 核心以 tokio task 的形式跑在 Tauri 主程序內，不需要額外的 sidecar 程序。
- **前端只走 HTTP**：與專業版共用同一套前端；Tauri command 只用在外殼功能（系統匣、檔案對話框、開機啟動）。
- **本機 API 安全性**：只綁 `127.0.0.1`、每次啟動產生隨機埠與 token（注入 WebView）、檢查 `Host` / `Origin` 標頭防止 DNS rebinding。
- **Chromium 是受管理的子程序**：使用專屬的 user-data-dir，不影響使用者自己的 Chrome。

### 5.2 Chromium 與 LINE 擴充功能

| 項目 | 做法 |
|---|---|
| 瀏覽器 | Chrome for Testing（官方提供的自動化用版本），首次啟動時從官方端點下載，**鎖定經過測試的版本** |
| 為何不用使用者的 Chrome | 品牌版 Chrome 已不支援 `--load-extension`；且不能動到使用者自己的瀏覽器 profile |
| 擴充功能取得 | 執行時從 Chrome Web Store 下載 CRX → 驗證擴充功能 ID → 解壓 → `--load-extension` 載入；**不在安裝檔內重新散布** |
| 擴充功能更新 | 定期檢查版本；新版先比對規則包相容性再切換 |
| 控制方式 | chromiumoxide（CDP），CDP 只綁 localhost |
| 視窗策略 | 優先嘗試新版 headless；不可行則用畫面外的 headed 視窗。加上 `--disable-background-timer-throttling` 等參數避免背景降速 |
| QR Code 登入 | 從擴充功能頁面 DOM 擷取 QR Code 圖片（或 CDP 截圖）並顯示在 GLB 自己的畫面中 |
| 執行模式 | **常駐輕量背景程序 + 按需開關分頁**（M0 實測確認：LINE 的 `lct` 認證 Cookie 為 Session Cookie，關閉整個 Chromium 主程序會導致登出；因此保持 `--headless=new` 主程序存活、閒置時關閉 `index.html` 分頁僅留 `about:blank`，兼顧免重登與低耗電 / 低記憶體） |

### 5.3 Crate 對應（大眾版用到的部分）

| Crate | 大眾版用途 |
|---|---|
| `glb-model` / `glb-store` / `glb-dedup` / `glb-scheduler` / `glb-api` | 共用核心，完全不改 |
| `glb-collector-chrome` / `glb-collector-txt` | 共用採集器 |
| `glb-collector-linepc` | 大眾版專屬（1.0 之後） |
| `glb-host` 的 desktop 實作 | 位於 `apps/desktop`：通知、Keychain、睡眠喚醒、開機啟動、更新 |

### 5.4 Tauri 外掛

| 外掛 | 用途 |
|---|---|
| `tray-icon`（核心內建） | 系統匣 / 選單列 |
| `plugin-autostart` | 開機自動啟動 |
| `plugin-updater` | 程式自動更新（ed25519 簽章） |
| `plugin-notification` | 系統通知 |
| `plugin-single-instance` | 避免重複開啟 |
| `plugin-dialog` | 選擇資料夾、匯入檔案 |
| `plugin-window-state` | 記住視窗大小位置 |
| `keyring`（crate） | 金鑰存入 macOS Keychain / Windows Credential Manager |

### 5.5 平台整合

| 項目 | macOS | Windows |
|---|---|---|
| 睡眠 / 喚醒偵測 | `NSWorkspace` 通知 | `WM_POWERBROADCAST` |
| 閒置偵測（採集器 B 用） | `CGEventSourceSecondsSinceLastEventType` | `GetLastInputInfo` |
| 備份時防止 App Nap / 降速 | `NSProcessInfo.beginActivity` | `SetThreadExecutionState`（僅備份期間） |
| 偵測 LINE PC 版 | `/Applications/LINE.app`、程序 `LINE` | 安裝路徑、程序 `LINE.exe` |
| 權限 | 採集器 B 需「輔助使用」權限（精靈中引導開啟） | 無特殊權限 |

### 5.6 資料位置

| 資料 | 位置 | 說明 |
|---|---|---|
| 備份正本 | `~/Documents/GLB/`（可更改，可放外接碟 / NAS 掛載路徑） | 使用者看得到、可用 Time Machine / 檔案歷程記錄備份 |
| 索引資料庫 | App 資料夾 | 可隨時重建 |
| Chromium + LINE 登入狀態 | App 資料夾（`chrome/`） | **含 LINE 工作階段，屬敏感資料** |
| 日誌 | App 資料夾（`logs/`，輪替） | 診斷包會去識別化 |

App 資料夾：macOS `~/Library/Application Support/<bundle-id>/`；Windows `%LOCALAPPDATA%\<bundle-id>\`。

> [!WARNING]
> 若使用者把備份資料夾放在 iCloud / Dropbox / OneDrive 同步資料夾，資料就會離開本機。設定中選擇此類路徑時應顯示提示。

### 5.7 全文搜尋
SQLite FTS5 預設的分詞器不適合中文 → 使用 **FTS5 trigram tokenizer**（SQLite 3.34+），中日文都能做子字串搜尋，不需要額外的分詞字典。

## 6. 發佈

| 項目 | macOS | Windows |
|---|---|---|
| 安裝檔 | Universal `.dmg` | NSIS `.exe`（以使用者權限安裝，不需管理員） |
| 簽章 | Developer ID + **公證（notarization）** | 程式碼簽章憑證（可考慮 Azure Trusted Signing） |
| 通路 | GitHub Releases、官網、Homebrew Cask | GitHub Releases、官網、winget |
| 商店 | **不上 Mac App Store**（沙盒不允許下載並執行 Chromium、操作其他 App） | Microsoft Store 之後評估 |
| 自動更新 | Tauri updater，manifest 放 GitHub Releases | 同左 |
| 更新頻道 | stable / beta | 同左 |

- **規則包另外發佈**：簽章的 YAML 包，有 `min_app_version` 欄位；LINE 改版時只要發新規則包，不必發新版程式。
- **CI**：GitHub Actions 矩陣（`macos-latest` arm64 + x64、`windows-latest`）→ 建置 → 簽章 / 公證 → 產生 updater manifest → 上傳 Release。
- 需要先定好 **bundle identifier**（例如 `app.glacier.linebackuper`），之後很難改。

## 7. 隱私與遙測
- **預設不傳任何資料**：沒有使用統計、沒有自動當機回報。
- 只有兩種對外連線：檢查更新（程式 / 規則包 / Chromium / 擴充功能）、LINE 本身。設定中列出所有對外連線，並可關閉自動更新。
- 回報問題靠使用者手動匯出**診斷包**：日誌 + 版本資訊 + 去識別化的 DOM 快照，不含訊息內容。

## 8. 測試策略

| 層級 | 做法 |
|---|---|
| 核心單元測試 | 去重、TXT 解析：用各平台匯出的 TXT 樣本做 golden file 測試 |
| 採集器規則測試 | 保存去識別化的擴充功能 **DOM 快照**當測試資料，規則包修改後不需要真的登入 LINE 也能跑測試 |
| 前端 | 元件測試 + Playwright（測試用途，跑在 CI）對本機 API 做 E2E |
| 整合測試 | 測試用 LINE 帳號，手動檢查清單（登入、備份、登出恢復、睡眠喚醒） |
| 平台 | CI 在 macOS / Windows 都跑核心與前端測試 |

## 9. 待驗證事項（大眾版專屬）

- [x] **擴充功能關閉期間的訊息，下次啟動時能不能拿到？** → **已驗證（M0）**：LINE 的 `lct` 為 Session Cookie，關閉整個 Chromium 程序會清除 Cookie 導致登出；但只要保留 `--headless=new` 主程序存活、閒置時僅關閉 `index.html` 分頁，下次開啟分頁即可免重登，並透過 `getRecentMessagesV2` / `getPreviousMessagesV2WithRequest` + 本機 `lcs_secure` E2EE 金鑰抓回並解密期間的所有新訊息。
- [x] Chrome for Testing 新版 headless 能否載入並正常執行 LINE 擴充功能 → **已驗證（M0）**：`--headless=new` 完全可行，桌面無任何視窗；解壓 CRX3 時須將檔頭官方公鑰寫入 `manifest.json` `"key"` 以維持 `ophjlpahpchlmihnnnihgmmeilfjmjjc` origin（供 `ltsmSandbox.js` 驗證）。
- [x] 能否從 DOM 擷取 QR Code 顯示在 GLB 畫面中；首次登入是否需要在手機輸入驗證碼 → **已驗證（M0）**：登入頁 `<canvas>`（115×115）可直接轉成圖片顯示於 GLB；登入後 `localStorage` 會保存 `lcs_cert_qrCode` 憑證。
- [x] chromiumoxide 對擴充功能頁面（`chrome-extension://`）的控制能力 → **已驗證（M0）**：CDP 可完整讀寫 DOM、擷取畫面與執行腳本。
- [x] 從 Chrome Web Store 下載 CRX 的穩定性；LINE 擴充功能 ID 確認 → **已驗證（M0）**：ID 為 `ophjlpahpchlmihnnnihgmmeilfjmjjc`（目前為 v3.7.2 MV3），可直接下載 CRX3 並以 SHA-256 驗證公鑰。
- [x] 筆電上的耗電與記憶體表現（目標：閒置僅留 `about:blank` 時 < 100 MB、0% CPU）→ **已實測驗證**：實機連續待機 7 天僅佔用約 40 MB RAM、0% CPU；並以 CDP Cookie 持久化（`session_cookies.json`）實現重開免重新掃碼。
- [ ] Windows 防毒 / SmartScreen 對「下載並啟動 Chromium」行為的反應（待正式程式碼簽章後實測）
- [ ] 採集器 B：macOS 輔助使用 API / Windows UI Automation 能讀到 LINE PC 版的哪些元素（M5 項目）

### M0～M3 已落地完成摘要
- [x] **M1 GLB Viewer**：多平台 `.txt` 解析、Anchor Alignment + 容錯 LCS 去重、JSONL 正本 + 可重建 SQLite FTS5 `trigram` 索引、獨立離線 HTML 匯出、媒體相簿與 Lightbox。
- [x] **M2 採集器 A Alpha**：`--headless=new` 零視窗背景執行、畫面內 QR Code / PIN 認證、Cookie 持久化與跨重開自動續登、聊天室虛擬捲動探索與勾選、自動下載圖片與一般檔案附件、向上翻頁歷史回溯。
- [x] **M3 公開 Beta 功能**：首次啟動設定精靈（含雲端同步資料夾風險偵測）、動態切換備份正本資料夾、四色狀態列圖示（綠／藍／黃／紅）與快速暫停選單、視窗大小位置記憶、睡眠喚醒補同步、登出中斷區間（`BackupGap`）紀錄與警示、HTTPS 規則包熱更新、含脫敏日誌緩衝之診斷包匯出。

## 10. 里程碑

```mermaid
flowchart LR
  M0["M0<br/>技術驗證"] --> M1["M1<br/>GLB Viewer<br/>（早期上架）"] --> M2["M2<br/>採集器 A Alpha"] --> M3["M3<br/>公開 Beta"] --> M4["M4<br/>1.0"] --> M5["M5<br/>採集器 B"]
```

| 里程碑 | 交付內容 | 完成條件 |
|---|---|---|
| **M0 技術驗證** | 在 Mac 上：Rust + chromiumoxide 啟動 Chrome for Testing、載入 LINE 擴充功能、登入、讀出一個聊天室的訊息並寫成 JSONL；之後在 Windows 重跑一次 | §9 前四項有答案 |
| **M1 GLB Viewer** | Tauri 程式：TXT 匯入、瀏覽、搜尋、HTML 匯出；CI、簽章、公證、自動更新全部跑通 | 兩平台安裝時不出現安全警告；自動更新成功 |
| **M2 採集器 A Alpha** | 掃碼登入（畫面內 QR）、選聊天室、手動 / 排程備份文字 + 圖片、去重 | 作者自己連續使用兩週無資料遺失 |
| **M3 公開 Beta** | 設定精靈、系統匣狀態、通知、重新登入、睡眠喚醒、規則包更新、診斷包、所有媒體類型 | 小規模外部測試者回饋 |
| **M4 1.0** | 修正 Beta 問題、文件、官網 | |
| **M5 採集器 B** | 操作 LINE PC 版（閒置時執行），精靈自動推薦 | |

## 11. 風險（大眾版專屬）

| 風險 | 對策 |
|---|---|
| 筆電耗電 / 記憶體被使用者嫌棄 | 預設按需啟動 Chromium（若 PoC 允許）；備份頻率依電源狀態調整（使用電池時拉長間隔） |
| 使用者不懂「登入位置互斥」，以為 LINE PC 版壞了 | 精靈主動偵測並說明；PC 版被踢掉時 GLB 顯示說明頁 |
| 防毒誤判（下載執行檔、自動化瀏覽器） | 程式碼簽章；只從官方端點下載並驗證雜湊；向主要防毒廠商提交白名單 |
| LINE 改版造成大量使用者同時壞掉 | 規則包線上更新；DOM 快照測試；GitHub Issue 範本附診斷包 |
| 支援負擔 | 錯誤訊息都附動作按鈕；FAQ；診斷包讓回報可重現 |
| 帳號停權疑慮 | 精靈中明確揭露並要求同意；預設保守的操作頻率 |

## 12. 待決定

- 應用程式顯示名稱（`GLB`？`Glacier`？`Glacier for LINE`？——需注意 LINE 商標，名稱中避免讓人誤以為是官方產品）
- Bundle identifier 與官網網域
- 圖示 / 品牌視覺（冰川意象）
- 預設備份頻率（15 分鐘？30 分鐘？）
- 前端 UI 元件庫（例：shadcn/ui + Tailwind）
