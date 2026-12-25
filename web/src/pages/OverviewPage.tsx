import { RefreshCw } from 'lucide-react';
import { ReactNode } from 'react';
import { api, SystemStatus } from '../api';
import { useApp } from '../AppContext';
import { CollectorController } from '../hooks/useCollector';
import { formatBytes, formatTimestamp } from '../lib/format';

interface OverviewPageProps {
  status: SystemStatus | null;
  collectorCtl: CollectorController;
  onOpenAutoBackup: () => void;
  children: ReactNode;
}

export function OverviewPage({
  status,
  collectorCtl: { collector, runAction },
  onOpenAutoBackup,
  children,
}: OverviewPageProps) {
  const { t } = useApp();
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
          <div className="stat-label">{t.statStorage}</div>
          <div className="stat-path">{status?.backup_dir ?? '...'}</div>
          {status?.free_disk_bytes != null && (
            <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 6 }}>
              {t.freeSpaceLabel}
              {formatBytes(status.free_disk_bytes)}
            </div>
          )}
        </div>
      </div>

                  <div
        className="card"
        style={{
          marginBottom: 20,
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 12,
        }}
      >
        <div>
          <div style={{ fontWeight: 700, fontSize: 15, marginBottom: 4 }}>
            {t.autoTitle}
          </div>
          <div style={{ fontSize: 13, color: 'var(--text-muted)' }}>
            {collector?.phase === 'logged_in'
              ? `${t.connectedAs}：${collector.account_name ?? 'LINE'}${
                  collector.last_sync
                    ? ` · ${t.lastSyncLabel} ${formatTimestamp(
                        collector.last_sync.finished_at
                      )} (+${collector.last_sync.messages_appended})`
                    : ''
                }`
              : collector?.phase === 'syncing'
              ? `${t.syncingMsg} ${collector.current_sync_chat ?? '...'}`
              : collector?.phase === 'session_expired'
              ? t.sessionExpiredMsg
              : t.autoDesc}
          </div>
        </div>
        <div style={{ display: 'flex', gap: 8 }}>
          {collector?.phase === 'logged_in' && (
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

      {children}
    </div>
  );
}
