# 安全政策 / Security Policy

## 回報安全問題

請**不要**在公開的 Issue 中描述安全漏洞。請使用 GitHub 的私下回報功能：
本專案頁面 → **Security** → **Report a vulnerability**。

回報時請盡量附上：受影響的版本與版別（桌面版或伺服器版）、重現步驟、以及你認為可能造成的影響。
這是志願維護的開源專案，我們會盡快回覆，但無法保證回覆時限。

Please do **not** describe vulnerabilities in public issues. Use GitHub's private reporting:
**Security → Report a vulnerability** on this repository.

## 支援的版本

只有最新發布的版本會收到安全修正。桌面版內建自動更新，建議保持開啟。

## 這個專案保護什麼、不保護什麼

- 備份資料只存在你自己的電腦或伺服器上；本專案沒有任何雲端服務，也不收集使用資料。
- 更新檔以 Ed25519 簽章驗證；LINE 官方擴充功能以 Chrome Web Store 的套件簽章驗證，並在每次啟動時重新比對。
- Chrome for Testing 由 Google 的官方位址以 HTTPS 下載。Google 沒有為它提供檢查碼或簽章，因此它的完整性僅由 HTTPS 保證。
- 靜態加密（AES-256-GCM）保護的是**磁碟上的檔案**。備份解鎖期間，能以你的使用者身分執行程式的人仍可讀取內容。
- 已儲存的 LINE 登入資訊（cookie 與瀏覽器設定檔）**沒有加密**，僅以檔案權限限制為你的使用者帳號可讀；登出時會一併刪除。
- 背景瀏覽器透過僅綁定本機（127.0.0.1）的除錯連接埠控制，網頁無法連上它；但**同一台電腦上的其他程式可以**，並藉此操作已登入的 LINE。請不要在多人共用、或你不信任其上程式的電腦執行本軟體。
- 伺服器版**不提供 TLS**。對外開放時必須放在提供 HTTPS 的反向代理之後，並設定高強度的 `GLB_AUTH_PASSWORD`。
- 能登入管理介面的人等同擁有全部備份內容的存取權；請不要與他人共用密碼。
