import { RefreshCw } from 'lucide-react';
import { CollectorStatus } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';

interface RemoteChatsCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Selection of the chats included in automatic backups. */
export function RemoteChatsCard({ collector, collectorCtl }: RemoteChatsCardProps) {
  const { t } = useApp();
  const { remoteChats, loadingRemoteChats, updateConfig, toggleRemoteChat, refreshRemoteChats } =
    collectorCtl;
  return (
    <div className="card" style={{ padding: 0, overflow: 'hidden' }}>
      <div
        style={{
          padding: '16px 20px',
          borderBottom: '1px solid var(--border)',
          display: 'flex',
          flexWrap: 'wrap',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: 12,
        }}
      >
        <div>
          <h3 style={{ margin: 0 }}>{t.remoteChatsTitle}</h3>
          <label
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              gap: 7,
              fontSize: 13,
              color: 'var(--text-muted)',
              marginTop: 6,
              cursor: 'pointer',
            }}
          >
            <input
              type="checkbox"
              checked={collector.config.select_all_chats}
              onChange={(e) =>
                void updateConfig({
                  select_all_chats: e.target.checked,
                  excluded_chat_titles: [],
                  selected_chat_titles: e.target.checked
                    ? []
                    : remoteChats.map((c) => c.title),
                })
              }
            />
            <span>{t.selectAllChats}</span>
          </label>
        </div>

        <button
          className="btn"
          disabled={loadingRemoteChats || collector.phase === 'syncing'}
          onClick={() => void refreshRemoteChats()}
        >
          <RefreshCw size={14} />
          {t.refreshRemoteChats}
        </button>
      </div>

      <div>
        {remoteChats.map((rc) => (
          <label key={rc.title} className="remote-chat-row">
            <input
              type="checkbox"
              checked={rc.selected}
              onChange={(e) =>
                void toggleRemoteChat(rc.title, e.target.checked)
              }
            />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div
                style={{
                  fontWeight: 600,
                  fontSize: 14,
                  display: 'flex',
                  alignItems: 'center',
                  gap: 8,
                }}
              >
                <span>{rc.title}</span>
                {rc.unread_count > 0 && (
                  <span
                    style={{
                      fontSize: 11,
                      padding: '1px 7px',
                      borderRadius: 999,
                      background: 'var(--accent-line)',
                      color: '#ffffff',
                    }}
                  >
                    {rc.unread_count}
                  </span>
                )}
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: 'var(--text-muted)',
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {rc.preview}
              </div>
            </div>
            <span
              style={{
                fontSize: 12,
                color: 'var(--text-muted)',
                flexShrink: 0,
              }}
            >
              {rc.date_label}
            </span>
          </label>
        ))}
      </div>
    </div>
  );
}
