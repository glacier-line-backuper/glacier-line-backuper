# Glacier Line Backuper — 專業版（Server / Docker）

適合有 Linux 主機、VPS、Synology / QNAP / Unraid NAS 的進階使用者，支援 **24 小時持續備份**。

> Synology 與 QNAP 的逐步教學與現成的 compose 範本見 [NAS 部署範本](../../docs/nas.md)。發布版的映像檔位於 `ghcr.io/glacier-line-backuper/glacier-line-backuper`（僅 x86-64）。

## 打包模式
- 基底映像檔：`jlesage/baseimage-gui:ubuntu-24.04-v4`（內建 Xvnc + Openbox + noVNC）
- 啟動時自動下載官方 Chrome for Testing 與 LINE 擴充功能至 `/config/collector/runtime/`，映像檔本身**不重新散布**第三方程式。
- 與大眾版 Desktop 共用 100% 相同的核心程式碼、網頁介面與備份正本格式。

> LINE 於 2027 年 1 月 26 日結束「Chrome 版 LINE」。下面的掃碼登入到那天為止，之後請改讀 Android 裝置上的 LINE，見[從 LINE 應用程式備份](../../docs/line-app.md#chrome-版結束後改用什麼)。

## 快速啟動

```bash
cd apps/server
cp .env.example .env
# 1. 編輯 .env，填入高強度 GLB_AUTH_PASSWORD（至少 8 碼）與 VNC_PASSWORD（未設定時拒絕啟動）
docker compose up -d --build
```

`docker-compose.yml` 預設將管理端（`:8080`）與 noVNC（`:5800`）皆僅綁定於 `127.0.0.1`。建議透過本機瀏覽器開啟 `http://127.0.0.1:8080`，或經由 SSH 通道、Tailscale（可於 `.env` 設定 `GLB_HOST_BIND=<Tailscale_IP>`）及啟用 TLS 的反向代理存取，輸入 `GLB_AUTH_PASSWORD` 即可登入並於「**自動備份**」頁面掃碼綁定 LINE。

## 安全性建議
> ⚠️ 容器內保存已登入的 LINE 工作階段，**切勿將 8080 或 5800 埠直接無保護暴露於公網**。

- `glb-server` 綁定非本機位址（如 `0.0.0.0:8080`）時**強制要求設定至少 8 碼之 `GLB_AUTH_PASSWORD`**，未設定或使用範例弱密碼時將直接拒絕啟動。
- `docker-compose.yml` 預設將 `:8080` 與 noVNC（`:5800`）皆僅綁定於 `127.0.0.1`。
- 建議透過 **Tailscale / WireGuard** 存取，或置於啟用 HTTPS（TLS）與雙重驗證的反向代理（Caddy / Nginx / Cloudflare Tunnel）後方。

## 跨裝置網頁介面與手機／平板 PWA 隨時查看
- `glb-server` 內建與桌面版 100% 同步的完整響應式網頁介面（RWD）與 **PWA（漸進式網頁應用）**。
- **手機 / 平板當成原生 App 使用**：
  1. 透過 **Tailscale**（於 `.env` 設定 `GLB_HOST_BIND=<主機的 Tailscale IP>`）或 **Cloudflare Tunnel / Caddy HTTPS 反向代理** 安全連線至您的伺服器網址。
  2. 在 iPhone Safari 點擊「分享 → **加入主畫面**」（或 Android Chrome 點選「**安裝應用程式**」），即可以獨立全螢幕圖示隨時搜尋多年對話、瀏覽原畫質照片／影片與已收回訊息，且完全不會觸發 LINE 已讀。

## AI 對話分析（本機 MCP Server）
- 可於網頁介面「設定 → AI 對話分析整合（本機 MCP Server）」一鍵開啟，或執行 `glb-server --mcp`（搭配 `GLB_MCP_ENABLED=1`）供 Claude Desktop、Cursor、Claude Code、Codex 等 AI 工具唯讀查詢聊天記錄。

## 與大眾版 Desktop 互相遷移
只要將大眾版的 `~/Documents/GLB/` 資料夾完整複製到伺服器的 `./backup/` 目錄，啟動容器時 `glb-server` 會自動從 `messages.jsonl` 重建 SQLite 全文搜尋索引；反之亦然。

## 官方帳號 Bot Webhook 採集器（採集器 C）
若您擁有 LINE Official Account 並想將機器人邀入群組進行 **100% 合規、即時、毫秒級** 的文字與原始媒體備份：
1. 在 `docker-compose.yml` 設定 `GLB_LINE_CHANNEL_SECRET` 與 `GLB_LINE_CHANNEL_ACCESS_TOKEN`。
2. 將 LINE Developers Console 的 Webhook URL 指向 `https://<您的網域>/api/webhook/line`（由 `X-Line-Signature` `HMAC-SHA256` 自動驗證）。

## Prometheus 監控指標
`GET /metrics` 提供標準 Prometheus Exposition 格式指標：

設定 `GLB_AUTH_PASSWORD` 後，`/metrics` 也需要認證：請另外設定 `GLB_METRICS_TOKEN`（一段夠長的隨機字串），並讓 Prometheus 以 `Authorization: Bearer <權杖>` 讀取。這個權杖只能讀取指標，無法存取其他 API。

- `glb_chats_total` / `glb_messages_total`
- `glb_collector_up`
- `glb_last_sync_timestamp_seconds`
- `glb_backup_gaps_total`
