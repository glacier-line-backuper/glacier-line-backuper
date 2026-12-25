import { useEffect, useState } from 'react';
import { api, ChatSummary, MediaItem } from '../api';
import { useApp } from '../AppContext';
import { ChatFilterSelect } from '../components/ChatFilterSelect';
import { MediaThumb } from '../components/MediaThumb';
import { useStoredState } from '../hooks/useStoredState';
import { saveMedia } from '../lib/download';
import { formatTimestamp } from '../lib/format';
import { toMediaRef } from '../lib/media';

interface MediaPageProps {
  chats: ChatSummary[];
  /** Changes when a backup has finished. */
  refreshKey: string | null;
}

export function MediaPage({ chats, refreshKey }: MediaPageProps) {
  const { t, load, download, openChat, openLightbox } = useApp();
  const [chatId, setChatId] = useStoredState('glb.mediaChatFilter', '', sessionStorage);
  const [items, setItems] = useState<MediaItem[]>([]);

  useEffect(() => {
    let stale = false;
    void load(async () => {
      const next = await api.listMedia(chatId || undefined);
      if (!stale) setItems(next);
    });
    return () => {
      stale = true;
    };
  }, [chatId, refreshKey, load]);

  return (
    <div className="page-wrap">
      <div className="page-title-row">
        <h1 className="page-title" style={{ margin: 0 }}>
          {t.navMedia} ({items.length})
        </h1>
        <ChatFilterSelect chats={chats} value={chatId} onChange={setChatId} />
      </div>

      {items.length === 0 && (
        <div className="card" style={{ color: 'var(--text-muted)', fontSize: 14 }}>
          {t.mediaEmpty}
        </div>
      )}
      <div className="media-grid">
        {items.map((item) => {
          const ref = toMediaRef(item, item.media, item.chat_title);
          const canPreview = ref.kind === 'image' || ref.kind === 'video';
          return (
            <div key={`${item.chat_id}-${item.seq}`} className="media-card">
              <div
                className="media-card-thumb"
                onClick={() =>
                  canPreview ? openLightbox(ref) : openChat(item.chat_id, item.seq)
                }
              >
                <MediaThumb item={ref} />
              </div>
              <div className="media-card-meta">
                <strong className="ellipsis">{item.chat_title}</strong>
                <span style={{ color: 'var(--text-muted)' }}>
                  {item.sender.display_name} · {formatTimestamp(item.timestamp)}
                </span>
                <div style={{ display: 'flex', gap: 6, marginTop: 4 }}>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => openChat(item.chat_id, item.seq)}
                  >
                    {t.jumpToChat}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void download(() => saveMedia(ref))}
                  >
                    {t.downloadOriginal}
                  </button>
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
