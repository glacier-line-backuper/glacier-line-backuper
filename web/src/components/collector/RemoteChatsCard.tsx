import { Plus, RefreshCw } from 'lucide-react';
import { FormEvent, useState } from 'react';
import { CollectorStatus } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { sourcesOf } from '../../lib/sources';

interface RemoteChatsCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Selection of the chats included in automatic backups. */
export function RemoteChatsCard({ collector, collectorCtl }: RemoteChatsCardProps) {
  const { t } = useApp();
  const { remoteChats, loadingRemoteChats, updateConfig, toggleRemoteChat, refreshRemoteChats } =
    collectorCtl;
  const [name, setName] = useState('');
  const all = collector.config.select_all_chats;
  const sources = sourcesOf(collector.config);
  const fromLineApp = sources.includes('line_app');
  // Only the Chrome extension can be asked for its list.
  const connected =
    sources.includes('chrome_extension') &&
    (collector.phase === 'logged_in' || collector.phase === 'syncing');
  const addByName = (e: FormEvent) => {
    e.preventDefault();
    const title = name.trim();
    if (!title) return;
    setName('');
    // With all chats chosen, one is named to be left out.
    void toggleRemoteChat(title, !all);
  };
  return (
    <div className="card" style={{ padding: 0, overflow: 'hidden', marginBottom: 16 }}>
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
              checked={all}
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

        {connected && (
          <button
            className="btn"
            disabled={loadingRemoteChats || collector.phase === 'syncing'}
            onClick={() => void refreshRemoteChats()}
          >
            <RefreshCw size={14} />
            {t.refreshRemoteChats}
          </button>
        )}
      </div>

      {fromLineApp && (
        <div
          style={{
            padding: '12px 20px',
            borderBottom: '1px solid var(--border)',
            fontSize: 13,
            color: 'var(--text-muted)',
          }}
        >
          <div>{all ? t.chatsAllHint : t.chatsChosenHint}</div>
          {!connected && <div style={{ marginTop: 4 }}>{t.chatsKnownHint}</div>}
          <form
            onSubmit={addByName}
            style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 10 }}
          >
            <input
              className="input"
              style={{ flex: '1 1 240px', minWidth: 0 }}
              value={name}
              placeholder={t.chatNamePlaceholder}
              aria-label={t.chatNamePlaceholder}
              onChange={(e) => setName(e.target.value)}
            />
            <button type="submit" className="btn" disabled={!name.trim()}>
              <Plus size={14} />
              {all ? t.chatLeaveOutBtn : t.chatAddBtn}
            </button>
          </form>
        </div>
      )}

      <div>
        {fromLineApp && remoteChats.length === 0 && (
          <div style={{ padding: '16px 20px', fontSize: 13, color: 'var(--text-muted)' }}>
            {t.chatsNoneYet}
          </div>
        )}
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
