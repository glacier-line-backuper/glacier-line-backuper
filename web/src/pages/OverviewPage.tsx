import { CoverageCard } from "../components/CoverageCard";
import { ServiceEndNotice } from "../components/ServiceEndNotice";
import { RefreshCw } from "lucide-react";
import { ReactNode } from "react";
import { api, ChatSummary, EncryptionStatus, SystemStatus } from "../api";
import { useApp } from "../AppContext";
import { CollectorController } from "../hooks/useCollector";
import { formatBytes, formatTimestamp } from "../lib/format";

interface OverviewPageProps {
  status: SystemStatus | null;
  encryption: EncryptionStatus | null;
  collectorCtl: CollectorController;
  onOpenAutoBackup: () => void;
  chats: ChatSummary[];
  children: ReactNode;
}

export function OverviewPage({
  status,
  encryption,
  collectorCtl: { collector, runAction },
  onOpenAutoBackup,
  chats,
  children,
}: OverviewPageProps) {
  const { t } = useApp();
  const st = status?.storage;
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
        <div className="card">
          <div className="stat-label">{t.statMemory}</div>
          <div className="stat-value">
            {status?.process_memory_bytes
              ? formatBytes(status.process_memory_bytes)
              : "—"}
          </div>
        </div>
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

      <ServiceEndNotice />

      <div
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
        <div>
          <div style={{ fontWeight: 700, fontSize: 15, marginBottom: 4 }}>
            {t.autoTitle}
          </div>
          <div style={{ fontSize: 13, color: "var(--text-muted)" }}>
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
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          {collector?.phase === "logged_in" && (
            <button
              className="btn btn-primary"
              onClick={() => void runAction(api.triggerCollectorSync)}
            >
              <RefreshCw size={14} />
              {t.syncNowBtn}
            </button>
          )}
          <button className="btn" onClick={onOpenAutoBackup}>
            {t.navAutoBackup} →
          </button>
        </div>
      </div>

      <CoverageCard chats={chats} />

      {children}
    </div>
  );
}
