# M0 技術驗證操作指南（macOS / Windows）

這份指南用於驗證 [glb-desktop.md](../glb-desktop.md) §9 中的核心假設。

> ⚠️ **注意登入位置互斥**：LINE 擴充功能與 LINE PC 版共用同一個登入位置。在執行第 2 步掃碼登入時，你電腦上正在使用的 LINE PC 版會被登出（手機上的 LINE 不受影響，聊天記錄也不會遺失）。若不想踢掉主力帳號，可先用測試帳號驗證，或選在不需用 PC 版的時段執行。

---

## 步驟 1：下載 Chrome for Testing 與 LINE 擴充功能

不啟動瀏覽器，先測試自動下載與 CRX3 解包是否正常：

```bash
cargo run -p glb-poc -- provision
```

完成後會看到：
- `.glb-poc-data/runtime/cft/`：官方 Chrome for Testing（獨立於你系統上的 Google Chrome）
- `.glb-poc-data/runtime/extensions/line/`：從 Chrome Web Store 下載並解壓的 LINE 官方擴充功能

---

## 步驟 2：啟動有畫面模式（Headed）並驗證 QR 登入

```bash
cargo run -p glb-poc -- run --mode headed
```

程式啟動後會自動打開 `chrome-extension://ophjlpahpchlmihnnnihgmmeilfjmjjc/index.html`，並拍一張初始截圖存到 `.glb-poc-data/out/01_initial.png`。

**請依序觀察與操作：**
1. 查看 `.glb-poc-data/out/01_initial.png`，確認透過 CDP 截圖是否能清楚拍到 **QR Code**（驗證：未來正式版可以把 QR Code 擷取到 GLB 自己的視窗內顯示）。
2. 用手機 LINE 掃碼登入：
   - 記錄：**首次登入是否需要在手機上輸入 4~6 位數驗證碼？**
3. 登入成功進入聊天列表後，在終端機的 `glb-poc>` 提示字元輸入：
   ```text
   probe
   ```
   查看輸出的 JSON（同時會存到 `.glb-poc-data/out/probe_02.json`），重點檢查 `indexed_db_databases`：
   - **有沒有存放訊息的 IndexedDB objectStore？**（如果 IndexedDB 直接有明文訊息、訊息 ID 與時間戳，採集穩定度會遠高於爬 DOM！）
4. 點開任意一個聊天室，再輸入：
   ```text
   probe
   dom
   shot
   ```
   - `dom` 會輸出一份**不含個人對話文字**的去識別化 DOM 結構樹（`sanitized_dom_*.json`），方便我們接著撰寫正式的選擇器規則包（`rules/`）。
   - 往上捲動聊天室，觀察**擴充功能能載入多早以前的歷史訊息**。
5. 輸入 `quit` 正常關閉瀏覽器（登入狀態會保存在 `.glb-poc-data/profile/`）。

---

## 步驟 3：驗證「關閉期間的離線訊息能否補回」（最關鍵！）

這一步決定大眾版預設能不能用「按需啟動」（省電、省記憶體）：

1. 確認步驟 2 已輸入 `quit` 關閉 Chromium（此時 LINE 擴充功能完全未執行）。
2. 用手機或請朋友傳 2～3 則測試訊息（含文字與一張圖片）到某個聊天室。
3. 等 1～2 分鐘後，重新啟動並直接測試新版無頭模式（`--headless=new`）：
   ```bash
   cargo run -p glb-poc -- run --mode headless-new
   ```
4. 在 `glb-poc>` 輸入 `shot` 與 `probe`：
   - **驗證 A（免重登）**：重開之後是否維持已登入狀態，不需重新掃碼？
   - **驗證 B（無頭模式）**：`--headless=new` 拍出來的截圖是否正常載入聊天介面？若白畫面或擴充功能沒跑起來，改測 `cargo run -p glb-poc -- run --mode offscreen`。
   - **驗證 C（離線補抓）**：剛剛關閉期間傳的那 2～3 則訊息與圖片，有沒有出現在聊天室裡？

---

## 回報結果後下一步

跑完上面三個步驟後，你可以把 `.glb-poc-data/out/probe_*.json` 和 `sanitized_dom_*.json`（皆不含對話隱私文字）讓我讀取，並告訴我步驟 2、3 的觀察結果，我們就可以直接定案：
1. 採集器要讀 **IndexedDB** 還是 **DOM**（或兩者搭配）
2. 大眾版預設採用 **按需啟動** 還是 **常駐背景**
3. 視窗隱藏策略採用 **`headless-new`** 還是 **`offscreen`**
