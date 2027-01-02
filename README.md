# Glacier Line Backuper

**把 LINE 聊天記錄、照片、影片與檔案持續備份到你自己的電腦。** 免費、開源，資料不離開你的裝置。

[English](README.en.md) ・ [線上試用（模擬資料）](https://glacier-line-backuper.github.io/glacier-line-backuper/demo/) ・ [官方網站](https://glacier-line-backuper.github.io/glacier-line-backuper/) ・ [常見問題](docs/faq.md)

![聊天室畫面](docs/screenshots/chat-zh.png)

> **重要：透過 Chrome 版 LINE 的自動備份只能用到 2027 年 1 月 26 日。** LINE 已[公告](https://help.line.me/line/smartphone?contentId=200001456)「Chrome 版 LINE」於該日結束服務。請在那之前完成一次完整備份，再改用**直接讀取 LINE 應用程式**的來源（Windows、macOS 或 Android；0.2.0 還沒有，之後的版本才有）。不想改用的話，仍可用「匯入 TXT」補進新的文字記錄。已備份的資料不受影響。該換成哪一種見[從 LINE 應用程式備份](docs/line-app.md#chrome-版結束後改用什麼)。

> **非官方軟體**：本專案與 LY Corporation（LINE）沒有任何關係，也未獲其授權或背書。使用前請先閱讀[使用風險與責任](#使用風險與責任)。

## 可以做什麼

- **從 Chrome 版 LINE 自動備份**（到 2027 年 1 月 26 日）：登入一次，之後在背景定期備份新訊息與原始的照片、影片、檔案，貼圖圖片可另外勾選。
- **從 LINE 應用程式自動備份**（0.2.0 之後的版本）：讀取已登入的 Windows、macOS 或 Android 版 LINE。能存下多少照片與檔案依平台而不同，見[對照表](docs/line-app.md#照片影片檔案貼圖會存下什麼)。
- **在 Android 手機上備份，不需要電腦**（試用中，還沒有提供下載）：讀取同一支手機裡的 LINE，見[說明](docs/phone-app.md)。
- **匯入舊記錄**：手機 LINE 匯出的 `.txt` 聊天記錄可直接匯入，重複的訊息會自動略過。
- **瀏覽與搜尋**：像聊天軟體一樣翻看，全文搜尋中、英、日、泰文，依日期跳轉，集中檢視媒體與連結。
- **收回的訊息也留著**：對方收回前已備份的訊息會保留並標示。
- **刪除與垃圾桶**：可刪除聊天室或訊息，30 天內可還原。
- **冷儲存**：把每個月打包成一個檔案，放到外接硬碟、NAS，或直接上傳到 WebDAV／S3 相容空間，需要時再匯入。
- **加密**：可為整個備份設定密碼（AES-256-GCM）。
- **開放格式**：正本是一般的 JSONL 文字檔與原始媒體檔，隨時可匯出 HTML、ZIP、CSV、JSON，不被綁住。

| 總覽 | 搜尋 | 冷儲存 |
|---|---|---|
| ![總覽](docs/screenshots/overview-zh.png) | ![搜尋](docs/screenshots/search-zh.png) | ![冷儲存](docs/screenshots/cold-storage-zh.png) |

## 下載

到 [最新版本](https://github.com/glacier-line-backuper/glacier-line-backuper/releases/latest) 下載：

| 系統 | 檔案 |
|---|---|
| macOS（Apple Silicon 與 Intel） | `Glacier.Line.Backuper_<版本>_universal.dmg` |
| Windows 10 / 11（64 位元） | `Glacier.Line.Backuper_<版本>_x64-setup.exe` |
| Linux、NAS、VPS | Docker 版，見 [伺服器版說明](apps/server/README.md) 與 [NAS 部署範本](docs/nas.md) |

第一次開啟時系統可能會警告（安裝檔尚未經 Apple 公證與 Windows 程式碼簽章）：

- **macOS**：到「系統設定 → 隱私權與安全性」，在下方按「仍要打開」。
- **Windows**：在 SmartScreen 視窗按「其他資訊 → 仍要執行」。

之後的更新可在 App 內「設定 → 程式版本與自動更新」完成，更新檔有簽章驗證。

## 三步驟開始

1. 開啟 App，依設定精靈選擇備份資料夾。
2. 選擇從哪裡備份：已登入的 LINE 應用程式（Windows、macOS 或 Android，0.2.0 之後的版本），或用手機 LINE 掃描 QR Code 登入 Chrome 版 LINE。
3. 在「自動備份」頁面勾選要備份的聊天室。之後只要電腦開著就會自動備份。

Chrome 版 LINE 到 2027 年 1 月 26 日為止。之後請用 LINE 應用程式，設定方式見[從 LINE 應用程式備份](docs/line-app.md#開始使用)。

只想匯入手機匯出的 `.txt` 的話，不需要登入 LINE。更完整的操作說明見 [使用手冊](docs/user-guide.md)。

## 使用風險與責任

**與 LINE 的關係**　本軟體是獨立的開源專案，與 LY Corporation 無隸屬關係，也未獲其授權或背書。「LINE」是其所有人的商標。

**資料處理**　所有聊天記錄、聯絡人與媒體檔案都只在你的電腦或你自己的伺服器上處理與保存，不會上傳給我們，程式也不含遙測或分析。程式只會連線到 LINE 官方伺服器、Google（下載 Chrome for Testing 與 LINE 擴充功能）、GitHub（檢查程式與規則包更新），以及你自己設定的服務（封存上傳的遠端空間、手機通知、文字辨識程式）。

**自動備份的風險**　自動備份是以自動化方式操作官方 LINE 擴充功能或 LINE 應用程式，並未取得 LINE 的授權，可能不符合 LINE 的服務條款。依 LINE 對臺灣用戶的聊天服務特別條款，以未經授權的方式使用聊天服務可能被認定為嚴重濫用，LINE 得不經通知刪除帳號；這項風險由使用者自行承擔。擴充功能的登入與電腦版 LINE 是分開的，兩者可以同時使用，手機版也不受影響。從 LINE 應用程式備份時用的是那個 LINE 本身的登入，備份期間請不要操作它。只匯入手機匯出的 `.txt` 聊天記錄則不涉及自動化。

**收回的訊息與他人的資料**　已備份的訊息在對方收回後仍會保留並標示為已收回；能否保留取決於收回前是否已完成備份，不保證每則都能留下。備份內容包含其他人的訊息與個人資料，如何保管、分享與使用由你負責。

**免責與責任限制**　本軟體依「現況」提供，不提供任何明示或暗示的保證，也不保證不會中斷、無錯誤或不遺漏資料；重要資料請另外保留備份。在法律允許的最大範圍內，作者與貢獻者對使用本軟體所生的任何損害不負責任，詳見[授權條款](LICENSE)。

## 更多文件

| 文件 | 內容 |
|---|---|
| [使用手冊](docs/user-guide.md) | 各項功能的操作方式 |
| [從 LINE 應用程式備份](docs/line-app.md) | 直接讀取 Windows、macOS、Android 版 LINE：怎麼開始、能存下什麼、有哪些限制 |
| [在 Android 手機上備份](docs/phone-app.md) | 不需要電腦的 App（試用中，還沒有提供下載） |
| [常見問題](docs/faq.md) | 安裝、登入、備份、資料安全的常見疑問 |
| [伺服器版（Docker）](apps/server/README.md)、[NAS 部署範本](docs/nas.md) | 在 Linux、Synology、QNAP 上 24 小時運行 |
| [技術架構](docs/architecture.md) | 資料格式、採集方式、安全設計 |
| [開發與建置](docs/development.md) | 專案結構、從原始碼建置、測試、發布流程 |
| [安全政策](SECURITY.md)、[更新紀錄](CHANGELOG.md) | 漏洞回報方式、各版本變更 |

## 授權

雙授權，可任選其一：[MIT](LICENSE-MIT) 或 [GNU AGPL v3.0](LICENSE-AGPL)，詳見 [LICENSE](LICENSE)。第三方元件依其各自的授權。
