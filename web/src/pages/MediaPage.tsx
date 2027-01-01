import { useEffect, useMemo, useState } from 'react';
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

type TimeFilterMode = 'all' | 'month' | 'date';

export function MediaPage({ chats, refreshKey }: MediaPageProps) {
  const { t, load, download, openChat, openLightbox } = useApp();
  const [chatId, setChatId] = useStoredState('glb.mediaChatFilter', '', sessionStorage);
  const [showImages, setShowImages] = useStoredState('glb.mediaFilterImg', true);
  const [showVideos, setShowVideos] = useStoredState('glb.mediaFilterVid', true);
  const [showFiles, setShowFiles] = useStoredState('glb.mediaFilterFile', true);
  // Stickers default to UNCHECKED per user specification:
  const [showStickers, setShowStickers] = useStoredState('glb.mediaFilterSticker', false);
  const [timeMode, setTimeMode] = useState<TimeFilterMode>('all');
  const [selectedMonth, setSelectedMonth] = useState(() => new Date().toISOString().slice(0, 7));
  const [selectedDate, setSelectedDate] = useState(() => new Date().toISOString().slice(0, 10));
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

  const filtered = useMemo(() => {
    return items.filter((item) => {
      const isSticker = item.type === 'sticker';
      const isImage = item.type === 'image' || item.type === 'gif';
      const isVideo = item.type === 'video' || item.type === 'audio';
      const isFile = !isSticker && !isImage && !isVideo;

      if (isSticker && !showStickers) return false;
      if (isImage && !showImages) return false;
      if (isVideo && !showVideos) return false;
      if (isFile && !showFiles) return false;

      if (timeMode === 'month' && selectedMonth) {
        if (item.timestamp.slice(0, 7) !== selectedMonth) return false;
      } else if (timeMode === 'date' && selectedDate) {
        if (item.timestamp.slice(0, 10) !== selectedDate) return false;
      }
      return true;
    });
  }, [items, showImages, showVideos, showFiles, showStickers, timeMode, selectedMonth, selectedDate]);

  return (
    <div className="page-wrap">
      <div className="page-title-row" style={{ flexWrap: 'wrap', gap: 12 }}>
        <h1 className="page-title" style={{ margin: 0 }}>
          {t.navMedia} ({filtered.length})
        </h1>
        <ChatFilterSelect chats={chats} value={chatId} onChange={setChatId} />
      </div>

      <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: '0 0 12px' }}>
        {t.mediaAlbumsHint}
      </p>

      <div
        className="card"
        style={{
          padding: '12px 16px',
          marginBottom: 18,
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 14,
          fontSize: 13,
        }}
      >
        <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 16 }}>
          <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
            <input
              type="checkbox"
              checked={showImages}
              onChange={(e) => setShowImages(e.target.checked)}
            />
            <span>{t.catImage}</span>
          </label>
          <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
            <input
              type="checkbox"
              checked={showVideos}
              onChange={(e) => setShowVideos(e.target.checked)}
            />
            <span>{t.catVideo}</span>
          </label>
          <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
            <input
              type="checkbox"
              checked={showFiles}
              onChange={(e) => setShowFiles(e.target.checked)}
            />
            <span>{t.catFile}</span>
          </label>
          <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
            <input
              type="checkbox"
              checked={showStickers}
              onChange={(e) => setShowStickers(e.target.checked)}
            />
            <span>{t.catSticker}</span>
          </label>
        </div>

        <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 8 }}>
          <select
            className="select"
            value={timeMode}
            onChange={(e) => setTimeMode(e.target.value as TimeFilterMode)}
          >
            <option value="all">{t.timeFilterAll}</option>
            <option value="month">{t.timeFilterMonth}</option>
            <option value="date">{t.timeFilterDate}</option>
          </select>

          {timeMode === 'month' && (
            <input
              type="month"
              className="input"
              value={selectedMonth}
              onChange={(e) => setSelectedMonth(e.target.value)}
            />
          )}
          {timeMode === 'date' && (
            <input
              type="date"
              className="input"
              value={selectedDate}
              onChange={(e) => setSelectedDate(e.target.value)}
            />
          )}
        </div>
      </div>

      {filtered.length === 0 && (
        <div className="card" style={{ color: 'var(--text-muted)', fontSize: 14 }}>
          {t.mediaEmpty}
        </div>
      )}
      <div className="media-grid">
        {filtered.map((item) => {
          const ref = toMediaRef(item, item.media, item.chat_title);
          const canPreview = ref.kind === 'image' || ref.kind === 'video';
          const isBackedUpImage =
            item.type === 'image' || item.type === 'gif' || item.type === 'sticker';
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
                  {!isBackedUpImage && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void download(() => saveMedia(ref))}
                    >
                      {t.saveFileCopy}
                    </button>
                  )}
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
