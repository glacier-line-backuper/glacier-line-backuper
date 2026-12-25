import { RefreshCw } from 'lucide-react';
import { api, CollectorStatus } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { formatTimestamp } from '../../lib/format';

interface SessionCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Connected account, progress and result of the last backup. */
export function SessionCard({ collector, collectorCtl: { runAction } }: SessionCardProps) {
  const { t } = useApp();
  const sync = collector.last_sync;
  return (
    <div
      className="card"
      style={{
        marginBottom: 16,
        display: 'flex',
        flexWrap: 'wrap',
        alignItems: 'center',
        justifyContent: 'space-between',
        gap: 12,
      }}
    >
      <div>
        <div style={{ fontSize: 13, color: 'var(--text-muted)' }}>
          {t.connectedAs}
        </div>
        <div style={{ fontSize: 18, fontWeight: 700 }}>
          🟢 {collector.account_name ?? 'LINE'}
        </div>
        {collector.phase === 'syncing' && (
          <div
            style={{
              fontSize: 13,
              color: 'var(--accent)',
              marginTop: 4,
              fontWeight: 600,
            }}
          >
            {t.syncingMsg} {collector.current_sync_chat ?? '...'}
          </div>
        )}
        {sync && collector.phase !== 'syncing' && (
          <div
            style={{
              fontSize: 12,
              color: 'var(--text-muted)',
              marginTop: 4,
            }}
          >
            {t.lastSyncLabel}：{formatTimestamp(sync.finished_at)}（
            {sync.chats_synced} chats · +
            {sync.messages_appended} msgs · +
            {sync.images_saved} media
            {(sync.chats_skipped_unchanged ?? 0) > 0 &&
              ` · ⚡ ${sync.chats_skipped_unchanged} ${t.syncSkippedLabel}`}
            {(sync.chats_deferred_unread ?? 0) > 0 &&
              ` · 🔴 ${sync.chats_deferred_unread} ${t.syncDeferredUnreadLabel}`}
            {(sync.unsent_detected ?? 0) > 0 &&
              ` · ⚠️ ${sync.unsent_detected} ${t.syncUnsentCaughtLabel}`}
            {(sync.history_gaps_detected ?? 0) > 0 &&
              ` · 🧩 ${sync.history_gaps_detected} ${t.syncHistoryGapsLabel}`}
            {(sync.chats_failed ?? 0) > 0 &&
              ` · ❌ ${sync.chats_failed} ${t.syncFailedLabel}`}
            ）
          </div>
        )}
      </div>

      <div style={{ display: 'flex', gap: 8 }}>
        <button
          className="btn btn-primary"
          disabled={collector.phase === 'syncing'}
          onClick={() =>
            void runAction(api.triggerCollectorSync)
          }
        >
          <RefreshCw size={15} />
          {t.syncNowBtn}
        </button>
        <button
          className="btn"
          disabled={collector.phase === 'syncing'}
          onClick={() =>
            void runAction(api.stopCollectorLogout)
          }
        >
          {t.logoutBtn}
        </button>
      </div>
    </div>


  );
}
