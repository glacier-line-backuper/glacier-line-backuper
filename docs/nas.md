# NAS 部署範本

在 NAS 上以 Docker 執行伺服器版，可以 24 小時持續備份，並用家中任何裝置的瀏覽器查看。伺服器版的完整說明（告警、PWA、官方帳號 Bot、監控指標）見 [apps/server/README.md](../apps/server/README.md)。

## 開始之前

- **只支援 Intel／AMD（x86-64）機種。** 背景瀏覽器 Chrome for Testing 沒有 ARM 版的 Linux 建置，ARM 機種（例如 Synology 的 j 系列、部分 QNAP 入門機）無法執行自動備份。
- 建議至少 2 GB 可用記憶體。背景瀏覽器在備份時約佔 300 MB，閒置時會自動關閉。
- 映像檔：`ghcr.io/glacier-line-backuper/glacier-line-backuper`，標籤為版本號或 `latest`。
- **不要把管理介面直接開放到網際網路。** 介面本身沒有 HTTPS；請只在家用網路或 VPN（Tailscale、NAS 內建的 VPN）內使用，或放在有憑證的反向代理之後。能登入的人可以讀取全部備份內容。
- 同一個 LINE 帳號請只在一處使用自動備份。NAS 上登入後，電腦上的桌面版若登入同一帳號會把它擠下線。

> **2027 年 1 月 26 日之後**：下面的掃碼登入用的是「Chrome 版 LINE」，到那天為止。之後伺服器版要改讀 Android 裝置上的 LINE（映像檔內含 `adb`），可以是實體裝置，也可以是[在容器裡跑的 Android](line-app.md#沒有螢幕的-linux-主機在容器裡跑-android)。本頁的範本沒有設定這一段，讀取程式必須連得到那台裝置。

## Synology（DSM 7.2 以上，Container Manager）

範本：[apps/server/examples/synology/docker-compose.yml](../apps/server/examples/synology/docker-compose.yml)

1. 在 File Station 建立 `docker/glb/backup` 與 `docker/glb/config` 兩個資料夾。
2. 開啟 **Container Manager → 專案 → 新增**，路徑選 `docker/glb`，來源選「建立 docker-compose.yml」，貼上範本內容。
3. 把範本裡的 `GLB_AUTH_PASSWORD` 與 `VNC_PASSWORD` 換成你自己的密碼（至少 8 碼）。
4. `USER_ID`／`GROUP_ID` 要是擁有上述資料夾的使用者。以 SSH 登入後執行 `id 你的帳號` 可以查到；多數 Synology 的第一個使用者是 `1026`／`100`。
5. 建立並啟動專案，瀏覽器開啟 `http://NAS位址:8080`，輸入密碼後到「自動備份」掃碼登入 LINE。

想用 HTTPS 的話：**控制台 → 登入入口 → 進階 → 反向代理伺服器**，新增一條規則把 `https://你的網域` 轉到 `http://localhost:8080`。

## QNAP（QTS 5／QuTS hero，Container Station 3）

範本：[apps/server/examples/qnap/docker-compose.yml](../apps/server/examples/qnap/docker-compose.yml)

1. 在 File Station 的 `Container` 共用資料夾下建立 `glb/backup` 與 `glb/config`。
2. 開啟 **Container Station → 應用程式 → 建立**，貼上範本內容。
3. 換掉兩個密碼；`USER_ID`／`GROUP_ID` 同樣以 `id 你的帳號` 查詢。
4. QTS 自己的管理介面預設使用 8080 埠，所以範本把本服務對應到 **8088**。建立後開啟 `http://NAS位址:8088`。

## 其他 Linux 主機

使用 [apps/server/docker-compose.yml](../apps/server/docker-compose.yml)。它預設只綁定 `127.0.0.1`，並從原始碼建置；想直接用現成映像檔的話，把 `build:` 區塊換成 `image: ghcr.io/glacier-line-backuper/glacier-line-backuper:latest`。

## 更新

Container Manager／Container Station 的專案頁面可以重新拉取映像檔並重建容器；指令列則是：

```bash
docker compose pull && docker compose up -d
```

備份與登入狀態都在掛載的兩個資料夾裡，更新容器不會遺失。

## 冷儲存的資料夾

容器只看得到掛載進去的資料夾。要使用「設定 → 冷儲存」，請先在 compose 範本中取消 `/archive` 那一行的註解（並建立對應的資料夾），再到設定頁把封存資料夾填成 `/archive`。把它掛到另一顆硬碟或雲端同步資料夾，才有異地保存的效果；也可以不掛資料夾，直接設定遠端空間上傳。

## 備份 NAS 上的備份

`backup` 資料夾就是完整的備份，可以用 NAS 內建的 Hyper Backup／HBS 3 定期複製到其他地方；也可以在介面的「設定 → 冷儲存」把每個月打包，並自動上傳到 WebDAV 或 S3 相容空間。

## 疑難排解

- **容器啟動後馬上停止**：通常是密碼沒設或太短，查看容器記錄。
- **資料夾權限錯誤**：`USER_ID`／`GROUP_ID` 與資料夾擁有者不一致。
- **一直無法產生 QR Code**：第一次啟動要下載 Chrome for Testing（約 150 MB），請稍候並確認 NAS 可以連上 Google 與 LINE。仍有問題時可暫時開啟 5800 埠，用瀏覽器看背景瀏覽器的畫面。
