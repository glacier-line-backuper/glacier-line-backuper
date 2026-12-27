# 從 LINE 應用程式備份

LINE 已公告「Chrome 版 LINE」將於 2027 年 1 月 26 日結束服務，原本的自動備份屆時無法再取得新訊息。這份文件說明另一個備份來源：**直接讀取已登入的 LINE 應用程式**（Windows、macOS 或 Android）。

兩個來源可以隨時在「自動備份 → 備份來源」切換；已備份的資料共用同一份，重複的訊息會自動略過。

> 這項功能仍在開發中，尚未隨安裝檔發布。目前需要自行從原始碼建置讀取程式（見[開發說明](development.md)）。各平台實測到什麼程度，見文末的「目前狀態」。

## 運作方式

讀取的工作由一支獨立的小程式 `glb-line-reader` 負責，Glacier Line Backuper 只負責接收、去除重複與保存。LINE 改版時只需要更新讀取程式。

把 `glb-line-reader`（Windows 為 `glb-line-reader.exe`）放在 Glacier Line Backuper 的執行檔旁邊，或用環境變數 `GLB_LINE_READER` 指定它的位置。「備份來源」卡片找不到它時會提示。

## 四種讀取方式

| 方式 | 做法 | 適用 | 特性 |
| --- | --- | --- | --- |
| 匯出文字檔（`export`） | 操作 LINE 自己的「儲存聊天／傳送聊天記錄」，取得 LINE 寫出的 .txt | Windows、macOS、Android（Android 需可讀取應用程式資料） | 內容由 LINE 自己產生，最穩定；沒有照片與檔案本體 |
| 讀取畫面內容（`screen`） | 透過作業系統的輔助功能（螢幕閱讀器用的介面）讀出聊天列表與訊息 | Windows、macOS、Android | 不需要特殊權限；Android 上較慢，長聊天室要一頁一頁捲 |
| 讀取資料檔（`files`） | 複製 LINE 自己的資料庫後讀取，不開啟任何聊天 | Android，且裝置允許讀取應用程式資料（模擬器、容器、已 root 的裝置） | 最快、最完整，不會把訊息標為已讀 |
| 畫面辨識（`ocr`） | 擷取畫面後用文字辨識（Tesseract）還原訊息 | Android | 最後手段：不依賴 LINE 提供任何資訊，但會有錯字，圖片多的聊天室效果差 |

選「自動」時：Android 先試資料檔，不行再讀畫面；電腦版先讓 LINE 匯出，沒有匯出選項的聊天（例如官方帳號）改讀畫面。實際用了哪一種會顯示在備份結果裡。

開啟聊天會讓 LINE 把訊息標為已讀。勾選「保留手機未讀紅點」時，讀取程式會略過有未讀訊息的聊天（讀取資料檔的方式不受影響）。

## 電腦版 LINE（Windows、macOS）

1. 開啟 LINE 並登入，讓主視窗保持開啟（可以被其他視窗蓋住，但不要關到通知區域）。
2. 在「備份來源」選「LINE 應用程式本身」→「這台電腦上的 LINE」。
3. 按「立即備份」，或開啟定期備份。

- **Windows**：讀取程式不會移動滑鼠或送出按鍵，備份時可以繼續使用電腦。存檔時 LINE 的「另存新檔」視窗會短暫出現。
- **macOS**：第一次使用時系統會要求「輔助使用」權限（系統設定 → 隱私權與安全性 → 輔助使用）。存檔時會短暫用到鍵盤輸入路徑，備份進行中請不要打字。

## Android

以 `adb` 連接 Android 裝置：實體手機或平板（開啟開發人員選項的 USB 偵錯）、模擬器，或下面的容器。

建議另外準備一台備份專用的裝置，以**追加裝置（副裝置）**登入 LINE：在主要手機的 LINE「設定 → 我的帳號」開啟「允許自其他裝置登入」，在備份裝置的 LINE 登入畫面選擇以行動條碼登入並用主要手機掃描。**不要**在備份裝置上選擇「主要裝置」登入，那會讓原本的手機被登出。

在「備份來源」選「Android 裝置上的 LINE」；同時接了多台裝置時填入序號（`adb devices` 列出的那一欄）。

### 沒有螢幕的 Linux 主機：在容器裡跑 Android

`deploy/android/` 提供一個在 Docker 裡執行 Android 14 的映像檔，適合 NAS 或伺服器。主機需要支援硬體虛擬化（`/dev/kvm`）。

```bash
docker build --build-arg ACCEPT_ANDROID_SDK_LICENSE=yes -t glb-android deploy/android
```

```bash
docker run -d --name glb-android --restart unless-stopped --device /dev/kvm -v glb-android-data:/data -p 127.0.0.1:5556:5556 -p 127.0.0.1:6080:6080 glb-android
```

建置時會下載 Android SDK，請先閱讀並同意它的[授權條款](https://developer.android.com/studio/terms)。

- 裝置畫面：瀏覽器開啟 `http://127.0.0.1:6080/vnc.html`。
- 偵錯連線：`adb connect 127.0.0.1:5556`，備份來源的裝置序號填 `127.0.0.1:5556`。
- 這兩個連接埠只開在本機。能連上它們的人就能操作這台裝置與上面登入的 LINE，**不要對外開放**；從別台電腦操作請走 SSH 通道。

**安裝 LINE**：這個映像檔沒有 Play 商店，也不需要登入 Google 帳號。LINE 只提供 ARM 版本，映像檔內建轉譯可以執行 64 位元 ARM 的應用程式。從你自己已安裝 LINE 的 Android 手機取出安裝檔再裝進容器裡的裝置：

```bash
adb -s <手機序號> shell pm path jp.naver.line.android
```

把列出的每個 `.apk`（通常是 `base.apk` 加上幾個 `split_config.*.apk`）用 `adb pull` 取回，再一次裝進去：

```bash
adb -s 127.0.0.1:5556 install-multiple base.apk split_config.arm64_v8a.apk split_config.xxhdpi.apk
```

手機必須是 64 位元（`split_config.arm64_v8a.apk`）；32 位元 ARM 的安裝檔在這個映像檔上無法執行。裝好後在裝置畫面上以追加裝置登入 LINE。

## 畫面辨識的設定

畫面辨識需要在執行讀取程式的電腦上安裝 [Tesseract](https://github.com/tesseract-ocr/tesseract) 與聊天所用語言的語言包。

- `GLB_OCR`：執行 Tesseract 的指令，預設 `tesseract`。
- `GLB_OCR_LANGUAGES`：語言，預設 `chi_tra+eng`（日文為 `jpn`，簡體中文為 `chi_sim`）。

辨識出的聊天室名稱與人名可能有錯字，因此同一個聊天室用辨識讀到的內容，可能無法與其他方式讀到的內容對齊去重。只在其他方式都不能用時才建議使用。

## 限制

- **照片、影片、檔案**：目前四種方式都只備份文字，媒體以 `[照片]`、`[貼圖]`、`[檔案] 檔名` 之類的文字標示。媒體本體的備份尚未完成。
- **不同方式之間的去重**：同一則訊息在不同方式下的文字表示可能略有不同（例如貼圖的標示、自己的顯示名稱）。固定使用同一種方式可以避免重複。
- 從畫面讀取（`screen`、`ocr`）取得的時間只到分鐘。
- LINE 改版可能讓任何一種方式失效，屆時需要更新讀取程式。

## 目前狀態

各組合在開發時實際測試到的程度：

| 平台 | 匯出 | 讀畫面 | 讀資料檔 | 畫面辨識 |
| --- | --- | --- | --- | --- |
| Windows | 已實測（15 個聊天，約 4.5 分鐘） | 已實測（沒有匯出選項的聊天自動改用） | 不適用 | 未實作 |
| macOS | 已實測（16 個聊天） | 已實測；長聊天室的捲動仍不穩定 | 不適用 | 未實作 |
| Android（容器內的 Android 14） | 已實測（4 個聊天） | 已實測；訊息很多的聊天室偶有缺漏，會在結果中標示 | 已實測（26 個聊天、660 則訊息約 6 秒，經由介面完成備份與去重） | 可執行，準確度有限：圖片多的聊天室與日期標籤常辨識失敗 |

實體 Android 手機（未 root）預期只能使用「讀畫面」與「畫面辨識」，尚未在實機上測試。iOS 與 iPadOS 沒有可行的讀取方式，請用 LINE 的匯出功能搭配「匯入 TXT」。
