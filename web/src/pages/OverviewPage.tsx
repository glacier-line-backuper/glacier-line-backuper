import { CoverageCard } from "../components/CoverageCard";
import { ServiceEndNotice } from "../components/ServiceEndNotice";
import { RefreshCw } from "lucide-react";
import { ReactNode } from "react";
import { api, ChatSummary, EncryptionStatus, SystemStatus } from "../api";
import { useApp } from "../AppContext";
import { CollectorController } from "../hooks/useCollector";
import { LineAppController } from "../hooks/useLineApp";
import { PhoneController } from "../hooks/usePhone";
import { PhoneCard } from "../components/PhoneCard";
import { formatBytes, formatTimestamp } from "../lib/format";
import { sourcesOf } from "../lib/sources";

interface OverviewPageProps {
  status: SystemStatus | null;
  encryption: EncryptionStatus | null;
  collectorCtl: CollectorController;
  lineApp: LineAppController;
  phone: PhoneController | null;
  onOpenAutoBackup: () => void;
  chats: ChatSummary[];
  children: ReactNode;
}

export function OverviewPage({
  status,
  encryption,
  collectorCtl: { collector, runAction },
  lineApp,
  phone,
  onOpenAutoBackup,
  chats,
  children,
}: OverviewPageProps) {
  const { t, run } = useApp();
  const st = status?.storage;
  const kept = status?.kept;
  const sources = sourcesOf(collector?.config);
  const fromChrome = sources.includes("chrome_extension");
  const fromLineApp = sources.includes("line_app");
  const app = lineApp.status;
  const appRun = app?.run;
  const chromeReady = fromChrome && collector?.phase === "logged_in";
  const lineAppReady = fromLineApp && app?.available === true && !app.running;
  const ofLineApp = app?.running
    ? app.paused
      ? t.sourcePaused
      : t.sourceRunning
    : appRun?.error
      ? appRun.error
      : appRun?.finished_at
        ? t.sourceLastRun
            .replace("{time}", formatTimestamp(appRun.finished_at))
            .replace("{chats}", String(appRun.chats))
            .replace("{added}", String(appRun.messages_added))
        : app?.last_success
          ? `${t.lastSyncLabel} ${formatTimestamp(app.last_success)}`
          : t.autoDescLineApp;
  return (
    <div className="page-wrap">
      <h1 className="page-title">{t.navOverview}</h1>
      <div className="stats-grid">
        <div className="card">
          <div className="stat-label">{t.statChats}</div>
          <div className="stat-value">{status?.chat_count ?? 0}</div>
        </div>
        <div className="card">
          <div className="stat-label">{t.statMessages}</div>
          <div className="stat-value">
            {(status?.message_count ?? 0).toLocaleString()}
          </div>
        </div>
        {/* (A phone does not tell.) */}
        {(!phone || status?.process_memory_bytes) && (
          <div className="card">
            <div className="stat-label">{t.statMemory}</div>
            <div className="stat-value">
              {status?.process_memory_bytes
                ? formatBytes(status.process_memory_bytes)
                : "—"}
            </div>
          </div>
        )}
      </div>

      <div
        className="stats-grid"
        style={{ gridTemplateColumns: "repeat(auto-fit, minmax(280px, 1fr))" }}
      >
        <div className="card">
          <div className="stat-label">{t.statMediaCounts}</div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(2, 1fr)",
              gap: 10,
              marginTop: 10,
              fontSize: 13,
            }}
          >
            <div>
              <span style={{ color: "var(--text-muted)" }}>{t.catImage}：</span>
              <strong style={{ fontSize: 16 }}>
                {(status?.image_count ?? 0).toLocaleString()}
              </strong>
            </div>
            <div>
              <span style={{ color: "var(--text-muted)" }}>{t.catVideo}：</span>
              <strong style={{ fontSize: 16 }}>
                {(status?.video_count ?? 0).toLocaleString()}
              </strong>
            </div>
            <div>
              <span style={{ color: "var(--text-muted)" }}>{t.catFile}：</span>
              <strong style={{ fontSize: 16 }}>
                {(status?.file_count ?? 0).toLocaleString()}
              </strong>
            </div>
            <div>
              <span style={{ color: "var(--text-muted)" }}>
                {t.catSticker}：
              </span>
              <strong style={{ fontSize: 16 }}>
                {(status?.sticker_count ?? 0).toLocaleString()}
              </strong>
            </div>
            {kept && (
              <>
                <div>
                  <span style={{ color: "var(--text-muted)" }}>
                    {t.cabinetAlbumsTab}：
                  </span>
                  <strong style={{ fontSize: kept.albums ? 14 : 16 }}>
                    {kept.albums
                      ? t.albumsCount
                          .replace("{n}", kept.albums.toLocaleString())
                          .replace("{items}", kept.album_items.toLocaleString())
                      : 0}
                  </strong>
                </div>
                <div>
                  <span style={{ color: "var(--text-muted)" }}>
                    {t.cabinetNotesTab}：
                  </span>
                  <strong style={{ fontSize: 16 }}>
                    {kept.notes.toLocaleString()}
                  </strong>
                </div>
              </>
            )}
          </div>
        </div>

        <div className="card">
          <div className="stat-label">{t.statStorageTotal}</div>
          <div className="stat-value" style={{ marginBottom: 8 }}>
            {formatBytes(st?.total_bytes ?? 0)}
          </div>
          <div
            style={{
              fontSize: 12,
              color: "var(--text-muted)",
              lineHeight: 1.75,
            }}
          >
            <div>
              {t.storageJsonlLabel}
              <strong style={{ color: "var(--text-main)" }}>
                {formatBytes(st?.jsonl_bytes ?? 0)}
              </strong>
            </div>
            <div>
              {t.storageMediaLabel}
              <strong style={{ color: "var(--text-main)" }}>
                {formatBytes(st?.media_bytes ?? 0)}
              </strong>
            </div>
            <div>
              {t.storageStickersLabel}
              <strong style={{ color: "var(--text-main)" }}>
                {formatBytes(st?.sticker_bytes ?? 0)}
              </strong>
            </div>
            <div>
              {t.storageAvatarsLabel}
              <strong style={{ color: "var(--text-main)" }}>
                {formatBytes(st?.avatar_bytes ?? 0)}
              </strong>
            </div>
            <div>
              {t.storageIndexDbLabel}
              <strong style={{ color: "var(--text-main)" }}>
                {formatBytes(st?.index_db_bytes ?? 0)}
              </strong>
              {encryption?.encrypted && (
                <span>{t.storageEncryptedMemNote}</span>
              )}
            </div>
          </div>
          <div
            className="stat-path"
            style={{
              marginTop: 8,
              paddingTop: 8,
              borderTop: "1px solid var(--border)",
              fontSize: 12,
            }}
          >
            {status?.backup_dir ?? "..."}
          </div>
          {status?.free_disk_bytes != null && (
            <div
              style={{ fontSize: 12, color: "var(--text-muted)", marginTop: 4 }}
            >
              {t.freeSpaceLabel}
              {formatBytes(status.free_disk_bytes)}
            </div>
          )}
        </div>
      </div>

      {phone && <PhoneCard phone={phone} />}
      {!phone && <ServiceEndNotice config={collector?.config} />}

      {!phone && <div
        className="card"
        style={{
          marginBottom: 20,
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
        }}
      >
        <div style={{ flex: "1 1 260px", minWidth: 0 }}>
          <div style={{ fontWeight: 700, fontSize: 15, marginBottom: 4 }}>
            {t.autoTitle}
          </div>
          {fromLineApp && (
            <div style={{ fontSize: 13, color: "var(--text-muted)" }}>
              {fromChrome && <strong>{t.sourceLineApp}：</strong>}
              {ofLineApp}
            </div>
          )}
          {fromChrome && (
            <div style={{ fontSize: 13, color: "var(--text-muted)" }}>
              {fromLineApp && <strong>{t.readByChrome}：</strong>}
              {collector?.phase === "logged_in"
                ? `${t.connectedAs}：${collector.account_name ?? "LINE"}${
                    collector.last_sync
                      ? ` · ${t.lastSyncLabel} ${formatTimestamp(
                          collector.last_sync.finished_at,
                        )} (+${collector.last_sync.messages_appended})`
                      : ""
                  }`
                : collector?.phase === "syncing"
                  ? `${t.syncingMsg} ${collector.current_sync_chat ?? "..."}`
                  : collector?.phase === "session_expired"
                    ? t.sessionExpiredMsg
                    : t.autoDesc}
            </div>
          )}
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          {(chromeReady || lineAppReady) && (
            <button
              className="btn btn-primary"
              onClick={() => {
                if (chromeReady) void runAction(api.triggerCollectorSync);
                if (lineAppReady) void run(() => lineApp.sync());
              }}
            >
              <RefreshCw size={14} />
              {t.syncNowBtn}
            </button>
          )}
          <button className="btn" onClick={onOpenAutoBackup}>
            {t.navAutoBackup} →
          </button>
        </div>
      </div>}

      <CoverageCard chats={chats} />

      {children}
    </div>
  );
}
